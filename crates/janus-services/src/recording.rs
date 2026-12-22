//! Synchronous L2 sink for a single recording segment. Run on a writer worker,
//! not the GPUI thread. Feed original transport chunks once and separately
//! feed complete decoded L1 lines (not lossy UTF-8 per serial read).
//! A segment directory must be new, including after reconnect or restart.
//! An I/O failure is terminal: retain the prefix for inspection; never retry
//! the same chunk into the same files. There is no cross-file atomicity.
use crate::{Direction, SessionKey};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

pub fn terminal_directory(transport: &str) -> Option<PathBuf> {
    if !matches!(transport, "uart" | "ble" | "tcp" | "rtt" | "mqtt") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("log").join(transport)).filter(|p| p.is_absolute())
}

// A flat prefix may itself contain dots (IPv4, DNS names). Append the suffix.
pub(crate) fn terminal_file(prefix: &Path, suffix: &str) -> PathBuf {
    let mut name = prefix.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    name.into()
}

pub fn valid_terminal_prefix(prefix: &Path) -> bool {
    prefix.is_absolute()
        && prefix
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|name| {
                // Device names can contain Unicode letters. Reject path separators,
                // NTFS streams, trailing dots and reserved Windows device names.
                let first = name
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                !name.starts_with('.')
                    && !name.ends_with('.')
                    && name.encode_utf16().count() <= 180
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    && !matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    && !["COM", "LPT"].into_iter().any(|p| {
                        first.strip_prefix(p).is_some_and(|n| {
                            matches!(
                                n,
                                "1" | "2"
                                    | "3"
                                    | "4"
                                    | "5"
                                    | "6"
                                    | "7"
                                    | "8"
                                    | "9"
                                    | "¹"
                                    | "²"
                                    | "³"
                            )
                        })
                    })
            })
}

/// One-shot view exports never share a recorder, create directories or replace files.
pub const MAX_TERMINAL_EXPORT: usize = 32 * 1024 * 1024;

pub fn write_terminal_export(path: &Path, text: &str) -> io::Result<()> {
    if text.is_empty()
        || text.len() > MAX_TERMINAL_EXPORT
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        || !path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| !v.contains(':') && !v.chars().any(char::is_control))
    {
        return Err(invalid("invalid terminal export"));
    }
    publish_export(path, |out| out.write_all(text.as_bytes()))
}

fn publish_export(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().ok_or_else(|| invalid("no local directory"))?;
    let _guard = crate::protocol_csv::naming::checked_directory(parent)?;
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".janus-export-{pid}-{seq}.tmp"));
        let mut out = match File::create_new(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        };
        let written = write(&mut out).and_then(|()| out.sync_all());
        drop(out);
        // A hard link creates the final name only for complete exports, without
        // the check/rename race that could overwrite a concurrently saved file.
        let result = written.and_then(|()| fs::hard_link(&tmp, path));
        let cleanup = fs::remove_file(&tmp);
        return result.and(cleanup);
    }
    Err(io::Error::other("cannot reserve export temporary"))
}

struct Raw {
    data: BufWriter<File>,
    index: BufWriter<File>,
    offset: u64,
    last_ms: u64,
}

fn write_index_header(mut writer: impl Write, session: SessionKey) -> io::Result<()> {
    writeln!(
        writer,
        "JANUS-IDX\t1\t{}\t{}",
        session.session_id, session.epoch
    )
}

fn write_index_row(
    mut writer: impl Write,
    ms: u64,
    direction: Direction,
    offset: u64,
    len: usize,
) -> io::Result<()> {
    writeln!(writer, "{ms}\t{}\t{offset}\t{len}", tag(direction))
}

#[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
#[derive(Default)]
struct CountIndex(u64);

#[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
impl Write for CountIndex {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len() as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct RecordingSink {
    session: SessionKey,
    raw: Option<Raw>,
    text: Option<BufWriter<File>>,
    failed: bool,
}

fn tag(direction: Direction) -> &'static str {
    match direction {
        Direction::Rx => "RX",
        Direction::Tx => "TX",
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

impl RecordingSink {
    /// Creates a fresh child of an existing, caller-approved directory.
    /// On setup failure a partial directory may remain; never truncate or reuse it.
    pub fn create(
        segment: &Path,
        session: SessionKey,
        binary: bool,
        text: bool,
    ) -> io::Result<Self> {
        if !binary && !text {
            return Err(invalid("no recording format selected"));
        }
        Self::create_files(segment, session, binary, text, false)
    }

    pub(crate) fn create_files(
        segment: &Path,
        session: SessionKey,
        binary: bool,
        text: bool,
        flat: bool,
    ) -> io::Result<Self> {
        if flat {
            for ext in ["dat", "idx", "log", "mqtt.tsv", "ble.tsv"] {
                match fs::symlink_metadata(terminal_file(segment, ext)) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                    Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                }
            }
        } else {
            fs::create_dir(segment)?;
        }
        let open = |name: &str, ext: &str| {
            File::create_new(if flat {
                terminal_file(segment, ext)
            } else {
                segment.join(name)
            })
            .map(BufWriter::new)
        };
        let raw = if binary {
            let data = open("capture.bin", "dat")?;
            let mut index = open("capture.idx", "idx")?;
            write_index_header(&mut index, session)?;
            index.flush()?;
            Some(Raw {
                data,
                index,
                offset: 0,
                last_ms: 0,
            })
        } else {
            None
        };
        let text = if text {
            Some(open("capture.txt", "log")?)
        } else {
            None
        };
        Ok(Self {
            session,
            raw,
            text,
            failed: false,
        })
    }

    fn ready(&self, session: SessionKey) -> io::Result<()> {
        if session != self.session {
            return Err(invalid("wrong session or stale epoch"));
        }
        if self.failed {
            return Err(io::Error::other("recording interrupted"));
        }
        Ok(())
    }

    /// Stores exact bytes, then appends a v1 TSV row: elapsed ms, RX/TX,
    /// byte offset, length. Replay must reject incomplete rows, time reversal,
    /// gaps or ranges outside the data file. Unindexed trailing bytes are not frames.
    pub fn chunk(
        &mut self,
        session: SessionKey,
        ms: u64,
        direction: Direction,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.ready(session)?;
        let Some(raw) = &mut self.raw else {
            return Ok(());
        };
        if bytes.is_empty() || ms < raw.last_ms {
            return Err(invalid("empty chunk or decreasing timestamp"));
        }
        let end = raw
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("recording offset overflow"))?;
        self.failed = true;
        raw.data.write_all(bytes)?;
        raw.data.flush()?;
        write_index_row(&mut raw.index, ms, direction, raw.offset, bytes.len())?;
        raw.index.flush()?;
        raw.offset = end;
        raw.last_ms = ms;
        self.failed = false;
        Ok(())
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn raw_budget(session: SessionKey, max: u64) -> io::Result<u64> {
        let mut header = CountIndex::default();
        write_index_header(&mut header, session)?;
        max.checked_sub(header.0)
            .ok_or_else(|| invalid("capture budget smaller than index header"))
    }

    /// A false result is a normal limit, with neither file modified.
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn budgeted_raw_chunk(
        &mut self,
        session: SessionKey,
        ms: u64,
        direction: Direction,
        bytes: &[u8],
        remaining: &mut u64,
    ) -> io::Result<bool> {
        self.ready(session)?;
        let raw = self
            .raw
            .as_ref()
            .ok_or_else(|| invalid("raw capture missing"))?;
        if self.text.is_some() {
            return Err(invalid("raw capture cannot have a text sink"));
        }
        let mut row = CountIndex::default();
        write_index_row(&mut row, ms, direction, raw.offset, bytes.len())?;
        let cost = row
            .0
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("capture budget overflow"))?;
        let Some(left) = remaining.checked_sub(cost) else {
            return Ok(false);
        };
        self.chunk(session, ms, direction, bytes)?;
        *remaining = left;
        Ok(true)
    }

    /// One complete decoded line without terminators. UTF-8 TSV with the
    /// payload as the final column (split only the first two tabs).
    pub fn line(
        &mut self,
        session: SessionKey,
        ms: u64,
        direction: Direction,
        line: &str,
    ) -> io::Result<()> {
        self.ready(session)?;
        let Some(text) = &mut self.text else {
            return Ok(());
        };
        if line.contains(['\r', '\n']) {
            return Err(invalid("expected one decoded line"));
        }
        self.failed = true;
        writeln!(text, "{ms}\t{}\t{line}", tag(direction))?;
        text.flush()?;
        self.failed = false;
        Ok(())
    }

    /// Each accepted record is already flushed to the OS. Finish requests
    /// a disk sync in data-before-index order and propagates any error.
    pub fn finish(self) -> io::Result<()> {
        self.ready(self.session)?;
        if let Some(raw) = self.raw {
            raw.data.get_ref().sync_all()?;
            raw.index.get_ref().sync_all()?;
        }
        if let Some(text) = self.text {
            text.get_ref().sync_all()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Rx, Tx};
    const KEY: SessionKey = SessionKey {
        session_id: 9,
        epoch: 1,
    };

    #[test]
    fn terminal_export_is_local_and_never_overwrites() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "janus-visible-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let file = dir.join("snapshot.txt");
        let failure = publish_export(&file, |out| {
            out.write_all(b"prefix")?;
            assert!(!file.exists());
            Err(io::Error::other("injected write failure"))
        });
        assert!(failure.is_err());
        assert_eq!(fs::read_dir(&dir)?.count(), 0);
        assert!(write_terminal_export(Path::new("relative.txt"), "test").is_err());
        assert!(write_terminal_export(&file.with_extension("dat"), "test").is_err());
        assert!(write_terminal_export(&file, "").is_err());
        write_terminal_export(&file, "RX  00 FF")?;
        assert_eq!(
            write_terminal_export(&file, "other").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&file)?, "RX  00 FF");
        fs::remove_file(file)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn dual_files_stream_without_corrupting_split_utf8_or_raw_bytes() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("janus-dual-{}", std::process::id()));
        let mut sink = RecordingSink::create(&dir, KEY, true, true)?;
        sink.chunk(KEY, 0, Rx, &[0xe4, 0xb8])?;
        sink.chunk(KEY, 10, Tx, b"A")?;
        sink.line(KEY, 10, Tx, "A")?;
        sink.chunk(KEY, 20, Rx, &[0xad, 0xff, 0])?;
        sink.line(KEY, 20, Rx, "中")?;
        assert_eq!(
            fs::read(dir.join("capture.bin"))?,
            [0xe4, 0xb8, 65, 0xad, 0xff, 0]
        );
        assert_eq!(
            fs::read_to_string(dir.join("capture.idx"))?,
            "JANUS-IDX\t1\t9\t1\n0\tRX\t0\t2\n10\tTX\t2\t1\n20\tRX\t3\t3\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("capture.txt"))?,
            "10\tTX\tA\n20\tRX\t中\n"
        );
        sink.finish()?;
        assert!(RecordingSink::create(&dir, KEY, true, false).is_err());
        fs::remove_dir_all(dir)
    }

    #[test]
    fn filters_and_reconnect_do_not_mutate_other_files() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("janus-filter-{}", std::process::id()));
        assert!(RecordingSink::create(&dir, KEY, false, false).is_err());
        assert!(!dir.exists());
        let mut sink = RecordingSink::create(&dir, KEY, false, true)?;
        sink.chunk(KEY, 0, Rx, b"a")?;
        assert!(
            sink.line(SessionKey { epoch: 2, ..KEY }, 0, Rx, "stale")
                .is_err()
        );
        assert!(sink.line(KEY, 0, Rx, "bad\nline").is_err());
        sink.line(KEY, 1, Rx, "ok")?;
        sink.finish()?;
        assert!(!dir.join("capture.idx").exists());
        assert!(!dir.join("capture.bin").exists());
        assert_eq!(fs::read_to_string(dir.join("capture.txt"))?, "1\tRX\tok\n");
        let sub = dir.join("raw");
        let mut sink = RecordingSink::create(&sub, KEY, true, false)?;
        sink.line(KEY, 0, Rx, "skip")?;
        sink.chunk(KEY, 2, Rx, b"abc")?;
        assert!(sink.chunk(KEY, 1, Tx, b"old").is_err());
        assert!(sink.chunk(KEY, 2, Tx, b"").is_err());
        sink.finish()?;
        assert!(!sub.join("capture.txt").exists());
        assert_eq!(fs::read(sub.join("capture.bin"))?, b"abc");
        fs::remove_dir_all(dir)
    }

    #[test]
    fn flush_error_stops_the_segment() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("janus-interrupt-{}", std::process::id()));
        let mut sink = RecordingSink::create(&dir, KEY, true, true)?;
        sink.text = Some(BufWriter::new(File::open(dir.join("capture.txt"))?));
        assert!(sink.line(KEY, 0, Rx, "read-only").is_err());
        assert!(sink.chunk(KEY, 1, Rx, b"ignored").is_err());
        assert!(sink.finish().is_err());
        assert!(fs::read(dir.join("capture.bin"))?.is_empty());
        fs::remove_dir_all(dir)
    }
}
