//! Streaming export of explicitly selected offline captures only. No writes to source.
use crate::{
    Boundary, Direction, Route,
    capture_v2::{Reader, Status},
    raw_replay::{LegacyStatus, RawReplay},
};
use janus_transports::mqtt::MqttQos;
use serde_json::{Value, json};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    JsonLines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportStatus {
    Complete,
    LegacyUnverified,
    RecoveredPrefix,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSummary {
    pub frames: u64,
    pub status: ExportStatus,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "capture export cancelled",
        ))
    } else {
        Ok(())
    }
}

fn status_label(status: ExportStatus) -> &'static str {
    match status {
        ExportStatus::Complete => "complete",
        ExportStatus::LegacyUnverified => "legacy_unverified",
        ExportStatus::RecoveredPrefix => "recovered_prefix",
    }
}

fn direction(direction: Direction) -> &'static str {
    match direction {
        Direction::Rx => "RX",
        Direction::Tx => "TX",
    }
}

fn route(route: &Route) -> (&'static str, Value) {
    match route {
        Route::Default => ("default", json!({})),
        Route::RttUp(channel) => ("rtt_up", json!({"channel":channel})),
        Route::Gatt {
            service,
            characteristic,
        } => (
            "gatt",
            json!({"service":format!("{service:032x}"),"characteristic":format!("{characteristic:032x}")}),
        ),
        Route::Topic(topic) => ("topic", json!({"topic":topic})),
        Route::UdpPeer(peer) => (
            "udp_peer",
            match peer {
                std::net::SocketAddr::V4(addr) => {
                    json!({"ip":addr.ip().to_string(),"port":addr.port()})
                }
                std::net::SocketAddr::V6(addr) => {
                    json!({"ip":addr.ip().to_string(),"port":addr.port(),
                    "flowinfo":addr.flowinfo(),"scope_id":addr.scope_id()})
                }
            },
        ),
    }
}

const COLUMNS: &[&str] = &[
    "kind",
    "version",
    "status",
    "frame_count",
    "recovery_reason",
    "session_id",
    "epoch",
    "transport",
    "started_unix_ms",
    "ordinal",
    "source_sequence",
    "elapsed_us",
    "elapsed_ms",
    "direction",
    "boundary",
    "route_kind",
    "route_json",
    "qos",
    "retain",
    "byte_offset",
    "payload_hex",
];

// Encode in fixed-size chunks, including legacy payloads up to 16 MiB. Never
// allocate a second payload-sized hex String or accumulate whole export.
fn hex(out: &mut impl Write, raw: &[u8], cancel: &AtomicBool) -> io::Result<()> {
    const DIGITS: &[u8] = b"0123456789ABCDEF";
    let mut encoded = [0u8; 8192];
    for chunk in raw.chunks(encoded.len() / 2) {
        check_cancel(cancel)?;
        for (pair, byte) in encoded.chunks_exact_mut(2).zip(chunk) {
            pair[0] = DIGITS[(byte >> 4) as usize];
            pair[1] = DIGITS[(byte & 15) as usize];
        }
        out.write_all(&encoded[..chunk.len() * 2])?;
    }
    Ok(())
}

fn csv_field(out: &mut impl Write, value: &Value) -> io::Result<()> {
    if value.is_null() {
        return Ok(());
    }
    let text = match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    };
    out.write_all(b"\"")?;
    for part in text.split_inclusive('"') {
        out.write_all(part.as_bytes())?;
        if part.ends_with('"') {
            out.write_all(b"\"")?;
        }
    }
    out.write_all(b"\"")
}

fn row(
    out: &mut impl Write,
    format: ExportFormat,
    mut fields: Value,
    raw: Option<&[u8]>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    check_cancel(cancel)?;
    match format {
        ExportFormat::Csv => {
            for field in &COLUMNS[..COLUMNS.len() - 1] {
                csv_field(out, &fields[*field])?;
                out.write_all(b",")?;
            }
            if let Some(raw) = raw {
                hex(out, raw, cancel)?;
            }
            out.write_all(b"\r\n")
        }
        ExportFormat::JsonLines => {
            if raw.is_none() {
                fields["payload_hex"] = Value::Null;
                serde_json::to_writer(&mut *out, &fields)?;
                return out.write_all(b"\n");
            }
            let prefix = serde_json::to_vec(&fields)?;
            // fields is an object, and never contains payload_hex for frames.
            out.write_all(
                prefix
                    .strip_suffix(b"}")
                    .ok_or_else(|| invalid("invalid export row"))?,
            )?;
            out.write_all(b",\"payload_hex\":\"")?;
            hex(out, raw.unwrap(), cancel)?;
            out.write_all(b"\"}\n")
        }
    }
}

// Destination publication matches existing terminal export policy: same local
// directory, exclusive temp reservation, sync, hard link (never replace).
// Refuse cleanup of a substituted temp file.
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    if !a.is_file() || !b.is_file() || b.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        b.file_attributes() & 0x400 == 0
            && a.creation_time() == b.creation_time()
            && a.len() == b.len()
        // Last-write metadata can be finalized when the writer closes.
    }
    #[cfg(not(any(unix, windows)))]
    {
        a.created().ok() == b.created().ok() && a.len() == b.len()
    }
}

pub(crate) fn destination(path: &Path, format: ExportFormat) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| invalid("invalid export filename"))?;
    let expected = match format {
        ExportFormat::Csv => "csv",
        ExportFormat::JsonLines => "jsonl",
    };
    if name.contains(':')
        || name.chars().any(char::is_control)
        || name.ends_with([' ', '.'])
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid export filename or extension",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| invalid("missing export directory"))?;
    // Reject nonlocal and linked directories before any destination file work.
    crate::protocol_csv::naming::checked_directory(parent)?;
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    Ok(parent.to_owned())
}

/// Hard cap includes the expanded hex payload, all headers and metadata.
pub const MAX_EXPORT_BYTES: u64 = 40 * 1024 * 1024 * 1024;

pub(crate) struct Limited<'a, W> {
    out: &'a mut W,
    remaining: u64,
    overflow_message: &'static str,
}
impl<W> Limited<'_, W> {
    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }
}
impl<W: Write> Write for Limited<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(invalid(self.overflow_message));
        }
        let count = self.out.write(bytes)?;
        self.remaining -= count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn publish(
    path: &Path,
    parent: &Path,
    cancel: &AtomicBool,
    write: impl FnOnce(&mut Limited<'_, BufWriter<File>>) -> io::Result<ExportSummary>,
) -> io::Result<ExportSummary> {
    publish_limited(
        path,
        parent,
        cancel,
        MAX_EXPORT_BYTES,
        "capture export exceeds 40 GiB output limit",
        write,
        || Ok(()),
    )
}

/// Shared bounded sibling-temporary publisher. The validator checks a retained
/// source after writing and syncing, immediately before no-replace publication.
/// Directory guards, temporary ownership checks and cleanup are identical to
/// capture exports; callers cannot weaken them.
pub(crate) fn publish_limited<T>(
    path: &Path,
    parent: &Path,
    cancel: &AtomicBool,
    max_bytes: u64,
    overflow_message: &'static str,
    write: impl FnOnce(&mut Limited<'_, BufWriter<File>>) -> io::Result<T>,
    validate: impl FnOnce() -> io::Result<()>,
) -> io::Result<T> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let _guard = crate::protocol_csv::naming::checked_directory(parent)?;
    let (tmp, file) = (0..64)
        .find_map(|_| {
            let path = parent.join(format!(
                ".janus-capture-export-{}-{}.partial",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match File::create_new(&path) {
                Ok(file) => Some(Ok((path, file))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .ok_or_else(|| io::Error::other("cannot reserve export temporary"))??;
    let mut output = BufWriter::new(file);
    let written = write(&mut Limited {
        out: &mut output,
        remaining: max_bytes,
        overflow_message,
    })
    .and_then(|summary| {
        output.flush()?;
        output.get_ref().sync_all()?;
        check_cancel(cancel)?;
        Ok(summary)
    });
    let (file, _) = output.into_parts();
    let identity = file.metadata();
    drop(file);
    let owned = identity.as_ref().is_ok_and(|meta| {
        fs::symlink_metadata(&tmp).is_ok_and(|current| same_file(meta, &current))
    });
    if !owned {
        return Err(io::Error::other(
            "export temporary changed; not publishing or removing it",
        ));
    }
    let published = written.and_then(|summary| {
        check_cancel(cancel)?;
        let _guard = crate::protocol_csv::naming::checked_directory(parent)?;
        check_cancel(cancel)?;
        validate()?;
        check_cancel(cancel)?;
        // Validation may wait for a source lock. Recheck the reserved name
        // after that wait, not only before it. A substituted name must never
        // be published or cleaned up as though it were our own output.
        let meta = identity
            .as_ref()
            .map_err(|e| io::Error::other(e.to_string()))?;
        if !fs::symlink_metadata(&tmp).is_ok_and(|current| same_file(meta, &current)) {
            return Err(io::Error::other(
                "export temporary changed; not publishing or removing it",
            ));
        }
        // Path-based hard linking cannot completely eliminate the narrow
        // same-user filesystem race between the identity check and the link.
        // Detect a different linked identity before claiming success and do
        // not remove a final name that may now belong to another process.
        fs::hard_link(&tmp, path)?;
        if !fs::symlink_metadata(path).is_ok_and(|current| same_file(meta, &current)) {
            return Err(io::Error::other(
                "export destination identity changed; not removing it",
            ));
        }
        Ok(summary)
    });
    // Recheck ownership before cleanup too; another process must not be
    // able to cause removal of a replaced path.
    let cleanup = match identity.as_ref() {
        Ok(meta) if fs::symlink_metadata(&tmp).is_ok_and(|current| same_file(meta, &current)) => {
            fs::remove_file(&tmp)
        }
        _ => Err(io::Error::other(
            "export temporary changed; not removing it",
        )),
    };
    match published {
        Err(e) => Err(e),
        Ok(summary) => cleanup.map(|()| summary).map_err(|e| {
            io::Error::other(format!(
                "export was published but temporary cleanup failed: {e}"
            ))
        }),
    }
}

/// Export one explicitly selected capture. Recovered prefixes require opt-in;
/// legacy v1 can never prove checksum integrity or successful completion.
pub fn export_capture(
    source: &Path,
    destination_path: &Path,
    format: ExportFormat,
    allow_recovered: bool,
    cancel: &AtomicBool,
) -> io::Result<ExportSummary> {
    check_cancel(cancel)?;
    let is_v2 = source
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.to_ascii_lowercase().ends_with(".jcap")
                || name.to_ascii_lowercase().ends_with(".jcap.partial")
        });
    if is_v2 {
        export_v2(
            &mut Reader::open(source, cancel)?,
            destination_path,
            format,
            allow_recovered,
            cancel,
        )
    } else {
        export_v1(
            &mut RawReplay::open(source)?,
            destination_path,
            format,
            allow_recovered,
            cancel,
        )
    }
}

/// Export from the same opened and validated reader retained by the replay UI.
/// The reader's cursor is advanced; callers seeking again should use an explicit
/// ordinal/time. Source identity is verified by the retained reader.
pub fn export_v2(
    reader: &mut Reader,
    destination_path: &Path,
    format: ExportFormat,
    allow_recovered: bool,
    cancel: &AtomicBool,
) -> io::Result<ExportSummary> {
    check_cancel(cancel)?;
    let parent = destination(destination_path, format)?;
    reader.seek_record(0)?;
    let (status, reason) = match reader.status() {
        Status::Complete => (ExportStatus::Complete, None),
        Status::RecoveredPrefix(reason) => {
            (ExportStatus::RecoveredPrefix, Some(format!("{reason:?}")))
        }
    };
    if status == ExportStatus::RecoveredPrefix && !allow_recovered {
        return Err(invalid("explicit recovery export approval required"));
    }
    let count = reader.count();
    let header = reader.header().clone();
    publish(destination_path, &parent, cancel, |out| {
        if format == ExportFormat::Csv {
            writeln!(out, "{}", COLUMNS.join(","))?;
        }
        row(
            out,
            format,
            json!({"kind":"metadata","version":2,"status":status_label(status),
                "frame_count":count,"recovery_reason":reason,"session_id":header.session.session_id,
                "epoch":header.session.epoch,"transport":format!("{:?}",header.transport),
                "started_unix_ms":header.started_unix_ms}),
            None,
            cancel,
        )?;
        for ordinal in 0..count {
            check_cancel(cancel)?;
            let record = reader
                .next_record()?
                .ok_or_else(|| invalid("capture record missing"))?;
            if record.ordinal != ordinal {
                return Err(invalid("capture ordinal changed"));
            }
            let (route_kind, route_json) = route(&record.route);
            let boundary = match record.boundary {
                Boundary::Stream => "stream",
                Boundary::Notification => "notification",
                Boundary::Message => "message",
                Boundary::Datagram => "datagram",
            };
            let qos = record.mqtt_qos.map(|q| match q {
                MqttQos::AtMostOnce => 0,
                MqttQos::AtLeastOnce => 1,
                MqttQos::ExactlyOnce => 2,
            });
            row(
                out,
                format,
                json!({"kind":"frame","version":2,"status":status_label(status),
                    "ordinal":ordinal,"source_sequence":record.source_sequence,"elapsed_us":record.elapsed_us,
                    "direction":direction(record.direction),"boundary":boundary,"route_kind":route_kind,
                    "route_json":route_json,"qos":qos,"retain":record.retain}),
                Some(&record.bytes),
                cancel,
            )?;
        }
        if reader.next_record()?.is_some() {
            return Err(invalid("capture count changed"));
        }
        Ok(ExportSummary {
            frames: count,
            status,
        })
    })
}

/// Export from a retained legacy reader; no re-open by pathname and no implied
/// integrity for v1. A changed source invalidates the retained reader.
pub fn export_v1(
    reader: &mut RawReplay,
    destination_path: &Path,
    format: ExportFormat,
    allow_recovered: bool,
    cancel: &AtomicBool,
) -> io::Result<ExportSummary> {
    check_cancel(cancel)?;
    let parent = destination(destination_path, format)?;
    reader.seek_frame(0)?;
    let summary = reader.validate_prefix(cancel)?;
    let (status, reason) = match &summary.status {
        LegacyStatus::LegacyUnverified => (ExportStatus::LegacyUnverified, None),
        LegacyStatus::RecoveredPrefix { reason } => {
            (ExportStatus::RecoveredPrefix, Some(reason.clone()))
        }
        LegacyStatus::SourceChanged => return Err(invalid("legacy capture source changed")),
    };
    if status == ExportStatus::RecoveredPrefix && !allow_recovered {
        return Err(invalid("explicit recovery export approval required"));
    }
    let session = reader.session();
    let count = summary.frames;
    publish(destination_path, &parent, cancel, |out| {
        if format == ExportFormat::Csv {
            writeln!(out, "{}", COLUMNS.join(","))?;
        }
        row(
            out,
            format,
            json!({"kind":"metadata","version":1,"status":status_label(status),
                "frame_count":count,"recovery_reason":reason,"session_id":session.session_id,
                "epoch":session.epoch}),
            None,
            cancel,
        )?;
        for ordinal in 0..count {
            check_cancel(cancel)?;
            let record = reader
                .next_frame()?
                .ok_or_else(|| invalid("legacy capture record missing"))?;
            // Preserve the original millisecond value even when conversion
            // to microseconds exceeds u64.
            let elapsed = record.elapsed_ms.checked_mul(1000);
            row(
                out,
                format,
                json!({"kind":"frame","version":1,"status":status_label(status),
                    "ordinal":ordinal,"elapsed_us":elapsed,"elapsed_ms":record.elapsed_ms,"direction":direction(record.direction),
                    "byte_offset":record.offset}),
                Some(&record.bytes),
                cancel,
            )?;
        }
        if reader.validate_prefix(cancel)? != summary {
            return Err(invalid("legacy capture source changed"));
        }
        Ok(ExportSummary {
            frames: count,
            status,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SessionKey, TransportType,
        capture_v2::{AbortReason, Header, Record, Writer},
    };
    use std::sync::Arc;

    fn directory() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "janus-export-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn capture(path: &Path, complete: bool) -> PathBuf {
        let mut writer = Writer::create(
            path,
            Header {
                session: SessionKey {
                    session_id: 7,
                    epoch: 1,
                },
                transport: TransportType::Mqtt,
                started_unix_ms: 42,
            },
        )
        .unwrap();
        for n in 0..2 {
            writer
                .append(&Record {
                    ordinal: n,
                    source_sequence: 10 + n,
                    elapsed_us: n * 31,
                    direction: Direction::Rx,
                    boundary: Boundary::Message,
                    route: Route::Topic("=\u{6d4b}\u{8bd5},\"quote\"".into()),
                    retain: n == 1,
                    mqtt_qos: Some(MqttQos::ExactlyOnce),
                    bytes: if n == 0 {
                        Arc::from([0, 255, 10, 13])
                    } else {
                        Arc::from([])
                    },
                })
                .unwrap();
        }
        if complete {
            writer.finish().unwrap()
        } else {
            writer.abort(Some(12), AbortReason::QueueOverflow).unwrap()
        }
    }

    #[test]
    fn udp_export_retains_numeric_peer_scope_and_empty_datagram() {
        let dir = directory();
        let source = dir.join("udp.jcap");
        let j = dir.join("udp.jsonl");
        let c = dir.join("udp.csv");
        let mut w = Writer::create(
            &source,
            Header {
                transport: TransportType::Udp,
                session: SessionKey {
                    session_id: 3,
                    epoch: 4,
                },
                started_unix_ms: 123,
            },
        )
        .unwrap();
        let peers = [
            "127.0.0.1:6543".parse().unwrap(),
            std::net::SocketAddrV6::new("fe80::abcd".parse().unwrap(), 4567, 42, 19).into(),
        ];
        for (n, peer) in peers.into_iter().enumerate() {
            w.append(&Record {
                ordinal: n as u64,
                source_sequence: 10 + n as u64,
                elapsed_us: n as u64,
                direction: Direction::Rx,
                boundary: Boundary::Datagram,
                route: Route::UdpPeer(peer),
                retain: false,
                mqtt_qos: None,
                bytes: if n == 0 {
                    Arc::from([0, 255])
                } else {
                    Arc::from([])
                },
            })
            .unwrap();
        }
        w.finish().unwrap();
        let before = fs::read(&source).unwrap();
        let stop = AtomicBool::new(false);
        for (dest, fmt) in [(&j, ExportFormat::JsonLines), (&c, ExportFormat::Csv)] {
            assert_eq!(
                export_capture(&source, dest, fmt, false, &stop)
                    .unwrap()
                    .frames,
                2
            );
        }
        let output = fs::read_to_string(&j).unwrap();
        let rows: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows[0]["transport"], "Udp");
        assert_eq!(rows[1]["boundary"], "datagram");
        assert_eq!(rows[1]["route_kind"], "udp_peer");
        assert_eq!(rows[1]["route_json"], json!({"ip":"127.0.0.1","port":6543}));
        assert_eq!(rows[1]["payload_hex"], "00FF");
        assert_eq!(
            rows[2]["route_json"],
            json!({"ip":"fe80::abcd","port":4567,"flowinfo":42,"scope_id":19})
        );
        assert_eq!(rows[2]["payload_hex"], "");
        assert!(rows[2]["qos"].is_null());
        assert_eq!(rows[2]["retain"], false);
        let csv = fs::read_to_string(&c).unwrap();
        assert_eq!(csv.lines().count(), 4);
        assert!(csv.contains("datagram"));
        assert!(csv.contains("udp_peer"));
        assert!(csv.contains("fe80::abcd"));
        assert!(csv.contains("scope_id"));
        assert!(csv.contains("00FF"));
        assert!(csv.lines().last().unwrap().ends_with(','));
        assert_eq!(fs::read(&source).unwrap(), before);
        for p in [&source, &j, &c] {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn exact_v2_frames_and_zero_message_export_both_formats() {
        let dir = directory();
        let source = capture(&dir.join("wire.jcap"), true);
        let before = fs::read(&source).unwrap();
        let j = dir.join("wire.jsonl");
        let c = dir.join("wire.csv");
        let stop = AtomicBool::new(false);
        for (path, format) in [(&j, ExportFormat::JsonLines), (&c, ExportFormat::Csv)] {
            assert_eq!(
                export_capture(&source, path, format, false, &stop).unwrap(),
                ExportSummary {
                    frames: 2,
                    status: ExportStatus::Complete
                }
            );
        }
        let json_text = fs::read_to_string(&j).unwrap();
        let rows: Vec<Value> = json_text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["frame_count"], 2);
        assert_eq!(rows[1]["payload_hex"], "00FF0A0D");
        assert_eq!(rows[2]["payload_hex"], "");
        assert_eq!(rows[2]["source_sequence"], 11);
        assert_eq!(rows[2]["elapsed_us"], 31);
        assert_eq!(rows[2]["qos"], 2);
        assert_eq!(rows[2]["retain"], true);
        assert_eq!(
            rows[1]["route_json"]["topic"],
            "=\u{6d4b}\u{8bd5},\"quote\""
        );
        let csv = fs::read_to_string(&c).unwrap();
        assert!(csv.contains("route_json"));
        assert!(csv.contains("00FF0A0D"));
        assert_eq!(csv.lines().count(), 4);
        // JSON object wrapper avoids a spreadsheet formula-like initial topic.
        assert!(csv.contains("\"{\"\"topic\"\":\"\"="));
        assert_eq!(fs::read(&source).unwrap(), before);
        for path in [&source, &j, &c] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn recovery_requires_consent_and_destination_is_new_only() {
        let dir = directory();
        let source = capture(&dir.join("aborted.jcap"), false);
        let before = fs::read(&source).unwrap();
        let dest = dir.join("out.jsonl");
        let stop = AtomicBool::new(false);
        assert!(export_capture(&source, &dest, ExportFormat::JsonLines, false, &stop).is_err());
        assert!(!dest.exists());
        fs::write(&dest, b"sentinel").unwrap();
        assert_eq!(
            export_capture(&source, &dest, ExportFormat::JsonLines, true, &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&dest).unwrap(), b"sentinel");
        fs::remove_file(&dest).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            export_capture(&source, &dest, ExportFormat::JsonLines, true, &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert!(!dest.exists());
        stop.store(false, Ordering::Relaxed);
        assert_eq!(
            export_capture(&source, &dest, ExportFormat::JsonLines, true, &stop)
                .unwrap()
                .status,
            ExportStatus::RecoveredPrefix
        );
        assert_eq!(fs::read(&source).unwrap(), before);
        fs::remove_file(source).unwrap();
        fs::remove_file(dest).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn legacy_metadata_is_not_fabricated() {
        let dir = directory();
        let dat = dir.join("v1.dat");
        let idx = dir.join("v1.idx");
        let dest = dir.join("legacy.jsonl");
        fs::write(&dat, [0, 255]).unwrap();
        fs::write(&idx, b"JANUS-IDX\t1\t10\t2\n123\tTX\t0\t2\n").unwrap();
        let stop = AtomicBool::new(false);
        assert_eq!(
            export_capture(&idx, &dest, ExportFormat::JsonLines, false, &stop)
                .unwrap()
                .status,
            ExportStatus::LegacyUnverified
        );
        let text = fs::read_to_string(&dest).unwrap();
        let rows: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows[1]["payload_hex"], "00FF");
        assert_eq!(rows[1]["elapsed_us"], 123000);
        assert_eq!(rows[1]["elapsed_ms"], 123);
        assert!(rows[1]["qos"].is_null());
        assert!(rows[1]["route_json"].is_null());
        assert!(rows[1]["source_sequence"].is_null());
        fs::remove_file(&idx).unwrap();
        fs::remove_file(&dat).unwrap();
        fs::remove_file(dest).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn malformed_capture_and_unindexed_legacy_tail_never_hide_status() {
        let dir = directory();
        let malformed = dir.join("malformed.jcap");
        let dest = dir.join("out.csv");
        fs::write(&malformed, b"not a capture").unwrap();
        let stop = AtomicBool::new(false);
        assert!(export_capture(&malformed, &dest, ExportFormat::Csv, true, &stop).is_err());
        assert!(!dest.exists());
        let dat = dir.join("legacy.dat");
        let idx = dir.join("legacy.idx");
        fs::write(&dat, [0, 255, 42]).unwrap();
        fs::write(&idx, b"JANUS-IDX\t1\t10\t2\n123\tRX\t0\t2\n").unwrap();
        assert!(export_capture(&dat, &dest, ExportFormat::Csv, false, &stop).is_err());
        assert!(!dest.exists());
        assert_eq!(
            export_capture(&dat, &dest, ExportFormat::Csv, true, &stop).unwrap(),
            ExportSummary {
                frames: 1,
                status: ExportStatus::RecoveredPrefix
            }
        );
        let csv = fs::read_to_string(&dest).unwrap();
        assert!(csv.contains("recovered_prefix"));
        assert!(csv.contains("00FF"));
        assert_eq!(csv.lines().count(), 3);
        assert_eq!(fs::read(&dat).unwrap(), [0, 255, 42]);
        for path in [&malformed, &dat, &idx, &dest] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn retained_readers_restart_from_zero_and_reject_replaced_source() {
        let dir = directory();
        let source = capture(&dir.join("wire.jcap"), true);
        let dest = dir.join("out.jsonl");
        let old = dir.join("old.jcap");
        let stop = AtomicBool::new(false);
        let mut reader = Reader::open(&source, &stop).unwrap();
        reader.seek_record(1).unwrap();
        assert_eq!(
            export_v2(&mut reader, &dest, ExportFormat::JsonLines, false, &stop)
                .unwrap()
                .frames,
            2
        );
        fs::remove_file(&dest).unwrap();
        // Windows reader intentionally holds handles denying replacement.
        // Unix allows rename, so the retained reader must detect path identity.
        match fs::rename(&source, &old) {
            Ok(()) => {
                capture(&source, true);
                assert!(
                    export_v2(&mut reader, &dest, ExportFormat::JsonLines, false, &stop).is_err()
                );
                assert!(!dest.exists());
                fs::remove_file(&old).unwrap();
            }
            Err(_) => {
                assert_eq!(
                    export_v2(&mut reader, &dest, ExportFormat::JsonLines, false, &stop)
                        .unwrap()
                        .frames,
                    2
                );
                fs::remove_file(&dest).unwrap();
            }
        }
        drop(reader);
        fs::remove_file(&source).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn output_limit_counts_every_byte_and_refuses_overflow() {
        let mut bytes = Vec::new();
        {
            let mut limited = Limited {
                out: &mut bytes,
                remaining: 4,
                overflow_message: "capture export exceeds 40 GiB output limit",
            };
            limited.write_all(b"abc").unwrap();
            assert!(limited.write_all(b"de").is_err());
            limited.write_all(b"d").unwrap();
            assert!(limited.write_all(b"e").is_err());
        }
        assert_eq!(bytes, b"abcd");
    }

    #[test]
    fn replacement_during_source_validation_is_never_published_or_removed() {
        let dir = directory();
        let path = dir.join("out.csv");
        let moved = dir.join("original.tmp");
        let stop = AtomicBool::new(false);
        let result = publish_limited(
            &path,
            &dir,
            &stop,
            1024,
            "test limit",
            |out| out.write_all(b"original"),
            || {
                // Deterministically substitute the temp after its first
                // ownership check, while source validation is in progress.
                // Keep the original alive so inode reuse cannot mask the race.
                let tmp = fs::read_dir(&dir)?.next().unwrap()?.path();
                assert_eq!(tmp.extension().unwrap(), "partial");
                fs::rename(&tmp, &moved)?;
                fs::write(&tmp, b"replacement of different length")?;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&moved).unwrap(), b"original");
        let replacement = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|p| p.extension().is_some_and(|x| x == "partial"))
            .unwrap();
        assert_eq!(
            fs::read(&replacement).unwrap(),
            b"replacement of different length"
        );
        fs::remove_file(replacement).unwrap();
        fs::remove_file(moved).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cancellation_after_partial_output_never_publishes() {
        let dir = directory();
        let path = dir.join("out.csv");
        let stop = AtomicBool::new(false);
        let error = publish(&path, &dir, &stop, |out| {
            out.write_all(b"partial buffered row")?;
            stop.store(true, Ordering::Relaxed);
            check_cancel(&stop)?;
            unreachable!()
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(!path.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir(dir).unwrap();
    }
}
