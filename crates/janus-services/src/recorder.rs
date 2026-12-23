//! Per-segment bounded writer. No filesystem operation runs in pump/start/stop.
use crate::{
    Direction, SessionKey,
    recording::{RecordingSink, terminal_file},
};
use janus_core::diagnostic::{self, DiagnosticId, Domain, Incident, Operation, Reason, Severity};
use janus_protocols::PlainTextProtocol;
use janus_transports::DataPacket;
use std::{
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingStatus {
    Starting,
    Active,
    Draining,
    Finished,
    Failed(String),
}

const CAPACITY: usize = 256;
// MQTT remaining length includes a two-byte topic length plus topic and payload.
const MQTT_LIMIT: usize = 1024 * 1024;
const MQTT_BUDGET: usize = CAPACITY * MAX_PACKET;
const MAX_PACKET: usize = 64 * 1024;

#[derive(Default)]
struct Progress {
    key: Option<SessionKey>,
    diagnostic: OnceLock<DiagnosticId>,
    mqtt_bytes: AtomicUsize,
    opened: AtomicBool,
    terminal_path: OnceLock<PathBuf>,
    v2_final_path: OnceLock<PathBuf>,
    v2_abort: OnceLock<(Option<u64>, crate::capture_v2::AbortReason)>,
    error: OnceLock<String>,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    fixture_finished: AtomicBool,
}

impl Progress {
    fn for_session(key: SessionKey) -> Self {
        Self {
            key: Some(key),
            ..Default::default()
        }
    }
    fn fail(
        &self,
        detail: impl Into<String>,
        reason: Reason,
        io: Option<(io::ErrorKind, Option<i32>)>,
    ) {
        self.error.get_or_init(|| {
            let detail = detail.into();
            if reason == Reason::Cancelled {
                return detail;
            }
            let operation = if self.opened.load(Ordering::Acquire) {
                Operation::CaptureWrite
            } else {
                Operation::CaptureStart
            };
            let mut incident = Incident::new(Domain::Capture, operation, reason, Severity::Error);
            if let Some(key) = self.key {
                incident = incident.with_session(key);
            }
            if let Some((kind, code)) = io {
                incident = incident.with_io(kind, code);
            }
            let id = diagnostic::report(incident);
            let _ = self.diagnostic.set(id);
            format!("{detail} [{id}]")
        });
    }
    fn fail_io(&self, detail: impl Into<String>, error: &io::Error) {
        self.fail(
            detail,
            diagnostic::reason_from_io(error.kind()),
            Some((error.kind(), error.raw_os_error())),
        );
    }
}

#[test]
fn capture_error_first_winner_has_stable_visible_incident() {
    let p = Progress::for_session(SessionKey {
        session_id: 9,
        epoch: 3,
    });
    p.fail("first failure", Reason::QueueFull, None);
    let first = p.error.get().unwrap().clone();
    let id = *p.diagnostic.get().unwrap();
    p.fail("another failure", Reason::Io, None);
    assert_eq!(p.error.get(), Some(&first));
    assert_eq!(p.diagnostic.get(), Some(&id));
    assert!(first.contains(&id.to_string()));
}

struct Reservation(Arc<Progress>, usize);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.mqtt_bytes.fetch_sub(self.1, Ordering::Relaxed);
    }
}
struct Capture {
    reservation: Option<Reservation>,
    packet: DataPacket,
    message: Option<(String, bool)>,
    gatt: Option<(u128, u128)>,
}

// Keep each transport packet visible immediately, including unterminated
// payloads. Never mix UUID streams or lose bytes to a lossy UTF-8 replacement.
fn ascii_payload(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (b' '..=b'~').contains(&b) && b != b'\\' {
            out.push(char::from(b));
        } else {
            out.extend(std::ascii::escape_default(b).map(char::from));
        }
    }
    out
}

#[cfg(windows)]
fn create_terminal_reservation<T>(
    mut create: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(std::time::Duration),
) -> io::Result<T> {
    const ERROR_ACCESS_DENIED: i32 = 5;
    // On Windows the name can still be delete-pending just after the other
    // writer releases it. Retry only exclusive lock creation, not payload I/O.
    // A permanent denial is returned after the bounded backoff (31 ms total).
    for delay_ms in [1, 2, 4, 8, 16] {
        match create() {
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                pause(std::time::Duration::from_millis(delay_ms));
            }
            result => return result,
        }
    }
    create()
}

#[cfg(all(test, windows))]
mod terminal_reservation_tests {
    use super::create_terminal_reservation;
    use std::{io, time::Duration};

    #[test]
    fn retries_windows_delete_pending_then_acquires_the_same_lock() {
        let mut attempts = 0;
        let mut delays = Vec::new();
        let result = create_terminal_reservation(
            || {
                attempts += 1;
                if attempts <= 2 {
                    Err(io::Error::from_raw_os_error(5))
                } else {
                    Ok("new exclusive handle")
                }
            },
            |delay| delays.push(delay),
        )
        .unwrap();
        assert_eq!(result, "new exclusive handle");
        assert_eq!(attempts, 3);
        assert_eq!(delays, [Duration::from_millis(1), Duration::from_millis(2)]);
    }

    #[test]
    fn lock_retry_budget_keeps_persistent_access_denial_an_error() {
        let mut attempts = 0;
        let mut delays = Vec::new();
        let error = create_terminal_reservation(
            || {
                attempts += 1;
                Err::<(), _>(io::Error::from_raw_os_error(5))
            },
            |delay| delays.push(delay),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(attempts, 6);
        assert_eq!(delays.iter().sum::<Duration>(), Duration::from_millis(31));
    }

    #[test]
    fn occupied_lock_is_returned_to_the_suffix_search_without_waiting() {
        let mut attempts = 0;
        let error = create_terminal_reservation(
            || {
                attempts += 1;
                Err::<(), _>(io::ErrorKind::AlreadyExists.into())
            },
            |_| panic!("an occupied lock should not be retried"),
        )
        .unwrap_err();
        assert_eq!(attempts, 1);
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }
}

// Reserve the whole file family, including lazy sidecars, across Janus instances.
fn open_terminal(
    requested: &Path,
    key: SessionKey,
    binary: bool,
    text: bool,
) -> io::Result<(PathBuf, RecordingSink)> {
    let name = requested.file_name().expect("validated terminal prefix");
    for n in 1..=999 {
        let path = if n == 1 {
            requested.to_owned()
        } else {
            let mut candidate = name.to_owned();
            candidate.push(format!("-{n:02}"));
            requested.with_file_name(candidate)
        };
        let lock = terminal_file(&path, "recording-lock");
        #[cfg(windows)]
        let create =
            create_terminal_reservation(|| std::fs::File::create_new(&lock), thread::sleep);
        #[cfg(not(windows))]
        let create = std::fs::File::create_new(&lock);
        let reservation = match create {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let sink = RecordingSink::create_files(&path, key, binary, text, true);
        drop(reservation);
        std::fs::remove_file(&lock)?;
        match sink {
            Ok(sink) => return Ok((path, sink)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free log filename",
    ))
}

#[test]
fn terminal_filenames_reserve_the_entire_family() {
    let dir = std::env::temp_dir().join(format!(
        "janus-log-names-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    std::fs::create_dir(&dir).unwrap();
    let name = "broker.emqx.io_8883-20261215-134506-128";
    let path = dir.join(name);
    let legacy_sidecar = terminal_file(&path, "mqtt.tsv");
    std::fs::write(&legacy_sidecar, b"previous").unwrap();
    let key = SessionKey {
        session_id: 1,
        epoch: 1,
    };
    let opened = thread::scope(|s| {
        let a = s.spawn(|| open_terminal(&path, key, true, true).unwrap());
        let b = s.spawn(|| open_terminal(&path, key, false, true).unwrap());
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_ne!(opened[0].0, opened[1].0);
    for (prefix, sink) in opened {
        let filename = prefix.file_name().unwrap().to_str().unwrap();
        assert!(filename == format!("{name}-02") || filename == format!("{name}-03"));
        sink.finish().unwrap();
        assert!(terminal_file(&prefix, "log").is_file());
        assert!(!terminal_file(&prefix, "recording-lock").exists());
        for ext in ["log", "dat", "idx"] {
            let file = terminal_file(&prefix, ext);
            if file.exists() {
                std::fs::remove_file(file).unwrap();
            }
        }
    }
    assert_eq!(std::fs::read(&legacy_sidecar).unwrap(), b"previous");
    std::fs::remove_file(legacy_sidecar).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

struct V2Capture {
    _reservation: Reservation,
    record: crate::capture_v2::Record,
}

struct V2State {
    key: SessionKey,
    queue: Option<SyncSender<V2Capture>>,
    ordinal: u64,
    last_sequence: Option<u64>,
    last_elapsed_us: u64,
}

pub(crate) struct Recorder {
    since: Option<Instant>,
    until: Option<Instant>,
    queue: Option<SyncSender<Capture>>,
    v2: Option<V2State>,
    progress: Arc<Progress>,
    worker: Option<JoinHandle<()>>,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    fixture: Option<(u64, Arc<AtomicBool>)>,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    fixture_source: Option<(SessionKey, crate::StreamBinding)>,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    fixture_sequence: u64,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    live_bounded: bool,
}

impl Recorder {
    pub fn start(
        path: &Path,
        key: SessionKey,
        binary: bool,
        text: bool,
        flat: bool,
    ) -> io::Result<Self> {
        if !binary && !text {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no recording format selected",
            ));
        }
        let path = path.to_owned();
        let started = Instant::now();
        let mut recorder = Self::spawn(CAPACITY, key, move |rx, progress| {
            let _parent_guard = if let Some(parent) = path.parent() {
                if flat
                    || crate::SettingsStore::data_directory()
                        .is_some_and(|dir| parent.starts_with(dir))
                {
                    crate::protocol_csv::naming::create_recording_directory(parent)?
                } else {
                    std::fs::create_dir_all(parent)?;
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            let (path, mut sink) = if flat {
                let (path, sink) = open_terminal(&path, key, binary, text)?;
                let _ = progress.terminal_path.set(path.clone());
                (path, sink)
            } else {
                let sink = RecordingSink::create_files(&path, key, binary, text, false)?;
                (path, sink)
            };
            progress.opened.store(true, Ordering::Release);
            // Separate L1 state: no pre-recording partial line can leak into
            // the segment, and plot rebinding cannot reset our decoder.
            let mut decoder = PlainTextProtocol::default();
            let mut ms = 0;
            let mut routes = None;
            let mut ble_routes = None;
            for Capture {
                packet,
                message,
                gatt,
                reservation: _reservation,
            } in rx
            {
                ms = ms.max(
                    packet
                        .timestamp
                        .saturating_duration_since(started)
                        .as_millis() as u64,
                );
                let direction = packet.direction;
                if !packet.payload.is_empty() {
                    sink.chunk(key, ms, direction, &packet.payload)?;
                }
                if let Some((service, characteristic)) = gatt.filter(|_| flat) {
                    if ble_routes.is_none() {
                        let mut file = BufWriter::new(std::fs::File::create_new(terminal_file(
                            &path, "ble.tsv",
                        ))?);
                        writeln!(file, "ms\tdirection\tlength\tservice\tcharacteristic\tdata")?;
                        ble_routes = Some(file);
                    }
                    let sidecar = ble_routes.as_mut().unwrap();
                    write!(
                        sidecar,
                        "{ms}\t{direction:?}\t{}\t{service:032x}\t{characteristic:032x}\t",
                        packet.payload.len()
                    )?;
                    for byte in &packet.payload {
                        write!(sidecar, "{byte:02X}")?;
                    }
                    writeln!(sidecar)?;
                    sidecar.flush()?;
                    if text {
                        let payload = ascii_payload(&packet.payload);
                        sink.line(
                            key,
                            ms,
                            direction,
                            &format!("[{service:032x}/{characteristic:032x}] {payload}"),
                        )?;
                    }
                    continue;
                }
                if let Some((topic, retain)) = message {
                    // Sidecar includes empty messages. Escaped topic keeps TSV
                    // unambiguous without changing the v1 raw replay format.
                    if routes.is_none() {
                        let mut file = std::fs::File::create_new(if flat {
                            terminal_file(&path, "mqtt.tsv")
                        } else {
                            path.join("mqtt.tsv")
                        })?;
                        writeln!(file, "ms\tdirection\tlength\tretain\ttopic")?;
                        routes = Some(file);
                    }
                    writeln!(
                        routes.as_mut().unwrap(),
                        "{ms}\t{direction:?}\t{}\t{retain}\t{}",
                        packet.payload.len(),
                        topic.escape_default()
                    )?;
                    if flat && text {
                        sink.line(
                            key,
                            ms,
                            direction,
                            &format!(
                                "[{}] {}",
                                topic.escape_default(),
                                ascii_payload(&packet.payload)
                            ),
                        )?;
                    } else if text {
                        for line in String::from_utf8_lossy(&packet.payload).lines() {
                            sink.line(
                                key,
                                ms,
                                direction,
                                &format!(
                                    "[{}] {}",
                                    topic.escape_default(),
                                    line.replace('\r', "\\r")
                                ),
                            )?;
                        }
                    }
                    continue;
                }
                if flat && text {
                    sink.line(key, ms, direction, &ascii_payload(&packet.payload))?;
                } else if text {
                    let mut write =
                        |line: &str| sink.line(key, ms, direction, &line.replace('\r', "\\r"));
                    match direction {
                        Direction::Rx => {
                            for line in decoder.feed(&packet.payload) {
                                write(&line.text)?
                            }
                        }
                        // A send is a complete command even without a newline.
                        Direction::Tx => {
                            for line in String::from_utf8_lossy(&packet.payload).lines() {
                                write(line)?
                            }
                        }
                    }
                }
            }
            if let Some(line) = decoder.flush() {
                sink.line(key, ms, Direction::Rx, &line.text.replace('\r', "\\r"))?
            }
            sink.finish()?;
            if let Some(file) = routes {
                file.sync_all()?;
            }
            if let Some(mut file) = ble_routes {
                file.flush()?;
                file.get_ref().sync_all()?;
            }
            Ok(())
        })?;
        recorder.since = flat.then_some(started);
        Ok(recorder)
    }

    /// Opt-in bounded path through the existing raw sink. Requires a trusted
    /// host-owned root; no address, route strings, text or transport sidecars.
    /// Cooperative revocation is checked near I/O but cannot cancel a
    /// synchronous filesystem call already in progress.
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn start_bounded_raw(
        root: &Path,
        key: SessionKey,
        capture: u64,
        max_bytes: u64,
        deadline: Instant,
        witness: Arc<AtomicBool>,
        bound_generation: Option<(Arc<std::sync::atomic::AtomicU64>, u64)>,
    ) -> io::Result<Self> {
        let mut left = RecordingSink::raw_budget(key, max_bytes)?;
        let started = Instant::now();
        let root = root.to_owned();
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let live = bound_generation.is_some();
        let mut recorder = Self::spawn(CAPACITY, key, move |rx, progress| {
            let expired = || {
                !witness.load(Ordering::Acquire)
                    || bound_generation
                        .as_ref()
                        .is_some_and(|(generation, expected)| {
                            generation.load(Ordering::Acquire) != *expected
                        })
                    || stop.load(Ordering::Acquire)
                    || Instant::now() >= deadline
            };
            if !expired() {
                let _root = crate::protocol_csv::naming::checked_directory(&root)?;
                let dir = root.join("log").join("uart").join("mcp");
                let _held = crate::protocol_csv::naming::create_recording_directory(&dir)?;
                if !expired() {
                    let path = dir.join(format!("capture-{capture:016x}"));
                    let (_, mut sink) = open_terminal(&path, key, true, false)?;
                    if !expired() {
                        progress.opened.store(true, Ordering::Release);
                        let mut last = 0;
                        while !expired() {
                            let wait = std::time::Duration::from_millis(20)
                                .min(deadline.saturating_duration_since(Instant::now()));
                            match rx.recv_timeout(wait) {
                                Ok(capture) => {
                                    if expired() {
                                        break;
                                    }
                                    if capture.gatt.is_some() || capture.message.is_some() {
                                        return Err(io::ErrorKind::InvalidData.into());
                                    }
                                    let packet = capture.packet;
                                    if packet.timestamp >= deadline {
                                        break;
                                    }
                                    let ms = u64::try_from(
                                        packet
                                            .timestamp
                                            .saturating_duration_since(started)
                                            .as_millis(),
                                    )
                                    .map_err(|_| io::ErrorKind::InvalidData)?
                                    .max(last);
                                    if !sink.budgeted_raw_chunk(
                                        key,
                                        ms,
                                        packet.direction,
                                        &packet.payload,
                                        &mut left,
                                    )? {
                                        break;
                                    }
                                    last = ms;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                    }
                    sink.finish()?;
                }
            }
            // Ack state is visible only after sink/dir handles are gone and
            // the outer worker thread has actually returned.
            progress.fixture_finished.store(true, Ordering::Release);
            Ok(())
        })?;
        recorder.since = Some(started);
        recorder.fixture = Some((capture, shutdown));
        recorder.live_bounded = live;
        Ok(recorder)
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn fixture_owner(&self) -> Option<u64> {
        self.fixture.as_ref().map(|(owner, _)| *owner)
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn fixture_opened(&self) -> bool {
        self.fixture.is_some() && self.progress.opened.load(Ordering::Acquire)
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn bind_fixture_source(&mut self, key: SessionKey, binding: crate::StreamBinding) {
        self.fixture_source = Some((key, binding));
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn fixture_source(&self) -> Option<(SessionKey, crate::StreamBinding)> {
        self.fixture_source
    }

    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    pub(crate) fn offer_fixture_data(&mut self, sequence: u64, packet: &crate::Packet) {
        if sequence <= self.fixture_sequence
            || self.queue.is_none()
            || packet.payload.is_empty()
            || self.outside_segment(packet.timestamp)
        {
            return;
        }
        self.fixture_sequence = sequence;
        if packet.payload.len() > MAX_PACKET {
            self.interrupt_with_reason("oversized capture packet".into(), Reason::ResourceLimit);
            return;
        }
        self.enqueue(Capture {
            reservation: None,
            packet: DataPacket {
                payload: packet.payload.to_vec(),
                timestamp: packet.timestamp,
                direction: packet.direction,
            },
            message: None,
            gatt: None,
        });
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn live_bounded(&self) -> bool {
        self.live_bounded
    }

    fn spawn(
        capacity: usize,
        key: SessionKey,
        run: impl FnOnce(mpsc::Receiver<Capture>, &Progress) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (queue, rx) = mpsc::sync_channel(capacity);
        let progress = Arc::new(Progress::for_session(key));
        let target = progress.clone();
        let worker = thread::Builder::new()
            .name("janus-record".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(rx, &target)));
                if let Err(e) =
                    result.unwrap_or_else(|_| Err(io::Error::other("recording worker panicked")))
                {
                    target.fail_io(e.to_string(), &e);
                }
            })?;
        Ok(Self {
            queue: Some(queue),
            v2: None,
            since: None,
            until: None,
            worker: Some(worker),
            progress,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture: None,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture_source: None,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture_sequence: 0,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            live_bounded: false,
        })
    }

    pub(crate) fn start_v2(
        path: &Path,
        key: SessionKey,
        transport: crate::TransportType,
    ) -> io::Result<Self> {
        Self::start_v2_with_ready(path, key, transport, || {})
    }
    // The ready hook enables deterministic queue saturation testing without
    // sleeping or replacing the actual writer. Production has a no-op hook.
    fn start_v2_with_ready(
        path: &Path,
        key: SessionKey,
        transport: crate::TransportType,
        ready: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let started = Instant::now();
        let started_unix_ms = janus_core::time::unix_ms_at_capture(started)
            .ok_or_else(|| io::Error::other("invalid capture start time"))?;
        let path = path.to_owned();
        let (queue, rx) = mpsc::sync_channel::<V2Capture>(CAPACITY);
        let progress = Arc::new(Progress::for_session(key));
        let target = progress.clone();
        let worker = thread::Builder::new()
            .name("janus-record-v2".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> io::Result<()> {
                        let parent = path
                            .parent()
                            .ok_or_else(|| io::Error::other("invalid capture directory"))?;
                        let _guard =
                            crate::protocol_csv::naming::create_recording_directory(parent)?;
                        let mut writer = crate::capture_v2::Writer::create(
                            &path,
                            crate::capture_v2::Header {
                                transport,
                                session: key,
                                started_unix_ms,
                            },
                        )?;
                        let _ = target.terminal_path.set(terminal_file(&path, "partial"));
                        target.opened.store(true, Ordering::Release);
                        ready();
                        for item in rx {
                            if let Err(e) = writer.append(&item.record) {
                                target.fail_io(
                                    format!(
                                        "{e}; first missing source sequence {}",
                                        item.record.source_sequence
                                    ),
                                    &e,
                                );
                                writer.abort(
                                    Some(item.record.source_sequence),
                                    crate::capture_v2::AbortReason::IoFailure,
                                )?;
                                return Ok(());
                            }
                        }
                        if let Some(&(first_missing, reason)) = target.v2_abort.get() {
                            writer.abort(first_missing, reason)?;
                            return Ok(());
                        }
                        let final_path = writer.finish()?;
                        let _ = target.v2_final_path.set(final_path);
                        Ok(())
                    }));
                if let Err(error) =
                    result.unwrap_or_else(|_| Err(io::Error::other("capture worker panicked")))
                {
                    target.fail_io(error.to_string(), &error);
                }
            })?;
        Ok(Self {
            since: Some(started),
            until: None,
            queue: None,
            v2: Some(V2State {
                key,
                queue: Some(queue),
                ordinal: 0,
                last_sequence: None,
                last_elapsed_us: 0,
            }),
            worker: Some(worker),
            progress,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture: None,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture_source: None,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            fixture_sequence: 0,
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            live_bounded: false,
        })
    }
    fn has_queue(&self) -> bool {
        self.queue.is_some() || self.v2.as_ref().is_some_and(|v| v.queue.is_some())
    }
    pub(crate) fn offer_v2(&mut self, key: SessionKey, sequence: u64, packet: &crate::Packet) {
        if self.outside_segment(packet.timestamp) {
            return;
        }
        let Some(v2) = self.v2.as_mut() else {
            return;
        };
        let Some(queue) = v2.queue.as_ref() else {
            return;
        };
        if key != v2.key
            || v2
                .last_sequence
                .is_some_and(|previous| sequence <= previous)
        {
            return;
        }

        let topic_len = match &packet.route {
            crate::Route::Topic(topic) => topic.len(),
            _ => 0,
        };
        let size = packet
            .payload
            .len()
            .saturating_add(topic_len)
            .saturating_add(128);
        if packet.payload.len() > MQTT_LIMIT || topic_len > u16::MAX as usize {
            self.abort_v2(
                Some(sequence),
                crate::capture_v2::AbortReason::Limit,
                "capture packet or route exceeds limit",
            );
            return;
        }
        if self
            .progress
            .mqtt_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(size).filter(|sum| *sum <= MQTT_BUDGET)
            })
            .is_err()
        {
            self.abort_v2(
                Some(sequence),
                crate::capture_v2::AbortReason::QueueOverflow,
                "capture queue byte limit reached",
            );
            return;
        }
        let elapsed_us = packet
            .timestamp
            .saturating_duration_since(self.since.expect("capture start"))
            .as_micros()
            .min(u64::MAX as u128) as u64;
        let elapsed_us = elapsed_us.max(v2.last_elapsed_us);
        let record = crate::capture_v2::Record {
            ordinal: v2.ordinal,
            source_sequence: sequence,
            elapsed_us,
            direction: packet.direction,
            boundary: packet.boundary,
            route: packet.route.clone(),
            retain: packet.retain,
            mqtt_qos: packet.mqtt_qos,
            bytes: packet.payload.clone(),
        };
        match queue.try_send(V2Capture {
            _reservation: Reservation(self.progress.clone(), size),
            record,
        }) {
            Ok(()) => {
                v2.ordinal += 1;
                v2.last_sequence = Some(sequence);
                v2.last_elapsed_us = elapsed_us;
            }
            Err(TrySendError::Full(_)) => self.abort_v2(
                Some(sequence),
                crate::capture_v2::AbortReason::QueueOverflow,
                "capture queue full",
            ),
            Err(TrySendError::Disconnected(_)) => self.abort_v2(
                Some(sequence),
                crate::capture_v2::AbortReason::IoFailure,
                "capture worker disconnected",
            ),
        }
    }

    pub(crate) fn abort_v2(
        &mut self,
        first_missing: Option<u64>,
        reason: crate::capture_v2::AbortReason,
        detail: &str,
    ) {
        if self.v2.is_none() || !self.has_queue() {
            return;
        }
        let _ = self.progress.v2_abort.set((first_missing, reason));
        let detail = match first_missing {
            Some(seq) => format!("{detail}; first missing source sequence {seq}"),
            None => detail.to_owned(),
        };
        self.progress.fail(
            detail,
            match reason {
                crate::capture_v2::AbortReason::QueueOverflow => Reason::QueueFull,
                crate::capture_v2::AbortReason::SourceGap => Reason::Mismatch,
                crate::capture_v2::AbortReason::IoFailure => Reason::Io,
                crate::capture_v2::AbortReason::Limit => Reason::ResourceLimit,
                crate::capture_v2::AbortReason::Cancelled => Reason::Cancelled,
            },
            None,
        );
        self.stop();
    }
    pub fn terminal_path(&self) -> Option<&Path> {
        self.progress
            .v2_final_path
            .get()
            .or_else(|| self.progress.terminal_path.get())
            .map(PathBuf::as_path)
    }

    pub fn done(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn status(&self) -> RecordingStatus {
        let done = self.done();
        if let Some(e) = self.progress.error.get() {
            if self.v2.is_some() && !done {
                return RecordingStatus::Draining;
            }
            return RecordingStatus::Failed(e.clone());
        }
        if done {
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            if self.fixture.is_some() && self.progress.fixture_finished.load(Ordering::Acquire) {
                return RecordingStatus::Finished;
            }
            if self.has_queue() {
                return RecordingStatus::Failed("recording worker exited unexpectedly".into());
            }
            return RecordingStatus::Finished;
        }
        if !self.has_queue() {
            RecordingStatus::Draining
        } else if self.progress.opened.load(Ordering::Acquire) {
            RecordingStatus::Active
        } else {
            RecordingStatus::Starting
        }
    }
    pub(crate) fn mark_terminal_stop(&mut self, until: Instant) -> bool {
        if self.since.is_none() || !self.has_queue() {
            return false;
        }
        self.until.get_or_insert(until);
        true
    }
    fn outside_segment(&self, at: Instant) -> bool {
        self.since.is_some_and(|start| at < start) || self.until.is_some_and(|end| at > end)
    }
    pub fn stop(&mut self) {
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if let Some((_, halt)) = &self.fixture {
            halt.store(true, Ordering::Release);
        }
        self.queue.take();
        if let Some(v2) = &mut self.v2 {
            v2.queue.take();
        }
    }
    pub fn interrupt(&mut self, reason: String) {
        self.interrupt_with_reason(reason, Reason::Mismatch);
    }
    fn interrupt_with_reason(&mut self, reason: String, diagnostic_reason: Reason) {
        if self.v2.is_some() {
            self.abort_v2(None, crate::capture_v2::AbortReason::SourceGap, &reason);
            return;
        }
        if self.has_queue() {
            // Publish the failure before dropping the sender: the writer must
            // never observe EOF as a successful stop after an interruption.
            self.progress.fail(reason, diagnostic_reason, None);
            self.stop();
        }
    }
    pub fn offer(&mut self, packet: &DataPacket) {
        self.offer_route(packet, None);
    }
    #[cfg(feature = "ble-native")]
    pub fn offer_gatt(&mut self, packet: &DataPacket, service: u128, characteristic: u128) {
        self.offer_route(packet, Some((service, characteristic)));
    }
    fn offer_route(&mut self, packet: &DataPacket, gatt: Option<(u128, u128)>) {
        if self.queue.is_none()
            || (packet.payload.is_empty() && !(self.since.is_some() && gatt.is_some()))
        {
            return;
        }
        self.enqueue(Capture {
            reservation: None,
            packet: packet.clone(),
            message: None,
            gatt,
        });
    }
    pub fn offer_message(&mut self, packet: &crate::Packet) {
        let crate::Route::Topic(topic) = &packet.route else {
            return;
        };
        if self.queue.is_none() || self.outside_segment(packet.timestamp) {
            return;
        }
        let reservation = if self.since.is_some() {
            let size = packet
                .payload
                .len()
                .saturating_add(topic.len())
                .saturating_add(2);
            if size > MQTT_LIMIT {
                self.interrupt_with_reason(
                    "recording exceeds MQTT message limit".into(),
                    Reason::ResourceLimit,
                );
                return;
            }
            if self
                .progress
                .mqtt_bytes
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                    (used + size <= MQTT_BUDGET).then_some(used + size)
                })
                .is_err()
            {
                self.interrupt_with_reason(
                    "recording queue byte limit reached".into(),
                    Reason::QueueFull,
                );
                return;
            }
            Some(Reservation(self.progress.clone(), size))
        } else {
            None
        };
        self.enqueue(Capture {
            reservation,
            packet: DataPacket {
                timestamp: packet.timestamp,
                direction: packet.direction,
                payload: packet.payload.to_vec(),
            },
            message: Some((topic.clone(), packet.retain)),
            gatt: None,
        });
    }
    fn enqueue(&mut self, capture: Capture) {
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if self.fixture.is_some() && self.done() {
            return;
        }
        let Some(queue) = &self.queue else { return };
        if self.outside_segment(capture.packet.timestamp) {
            return;
        }
        if capture.reservation.is_none() && capture.packet.payload.len() > MAX_PACKET {
            self.interrupt_with_reason(
                "recording packet exceeds 64 KiB".into(),
                Reason::ResourceLimit,
            );
            return;
        }
        if let Err(e) = queue.try_send(capture) {
            let (reason, diagnostic_reason) = match e {
                TrySendError::Full(_) => (
                    "recording queue full; capture interrupted",
                    Reason::QueueFull,
                ),
                TrySendError::Disconnected(_) => {
                    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
                    if self.fixture.is_some() {
                        // Worker owns the outcome. It may be dropping its
                        // receiver immediately before publishing terminal state.
                        return;
                    }
                    ("recording worker disconnected", Reason::Unavailable)
                }
            };
            self.interrupt_with_reason(reason.into(), diagnostic_reason);
        }
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        if self.v2.is_some() {
            self.abort_v2(
                None,
                crate::capture_v2::AbortReason::Cancelled,
                "capture service shut down",
            );
            // On unexpected service shutdown let the worker finish the recoverable prefix.
            // Do not block the UI on synchronous filesystem I/O.
            self.worker.take();
            return;
        }
        self.stop();
        if let Some(worker) = self.worker.take() {
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            if self.fixture.is_some() && !worker.is_finished() {
                // Dropping the service must not indefinitely join a bounded
                // recorder in synchronous OS I/O. Its own handles remain
                // exclusive to that worker until it exits.
                return;
            }
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v2_temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "janus-v2-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn wait_v2(recorder: &Recorder) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !recorder.done() {
            assert!(Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    #[test]
    fn v2_typed_route_empty_messages_legacy_exclusion_and_stop() {
        use crate::{
            Boundary, Packet, Route, TransportType,
            capture_v2::{Reader, Status},
            mqtt::MqttQos,
        };
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        for (kind, route, boundary, qos) in [
            (
                TransportType::BleNative,
                Route::Gatt {
                    service: 13,
                    characteristic: 21,
                },
                Boundary::Notification,
                None,
            ),
            (
                TransportType::Mqtt,
                Route::Topic("a/中文".into()),
                Boundary::Message,
                Some(MqttQos::ExactlyOnce),
            ),
            (TransportType::Rtt, Route::RttUp(3), Boundary::Stream, None),
        ] {
            let root = v2_temp("route");
            let path = root.join("capture.jcap");
            let mut rec = Recorder::start_v2(&path, key, kind).unwrap();
            let packet = Packet {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                route: route.clone(),
                boundary,
                payload: Arc::from([]),
                retain: qos.is_some(),
                mqtt_qos: qos,
            };
            let mut packet = packet;
            if kind == TransportType::Rtt {
                packet.payload = Arc::from([0, 255]);
            }
            rec.offer(&DataPacket {
                payload: vec![9],
                timestamp: packet.timestamp,
                direction: Direction::Rx,
            });
            rec.offer_message(&packet);
            rec.offer_v2(
                SessionKey {
                    session_id: 1,
                    epoch: 3,
                },
                4,
                &packet,
            );
            rec.offer_v2(key, 5, &packet);
            rec.offer_v2(key, 5, &packet);
            rec.mark_terminal_stop(Instant::now());
            rec.stop();
            wait_v2(&rec);
            assert_eq!(rec.status(), RecordingStatus::Finished);
            assert_eq!(rec.terminal_path(), Some(path.as_path()));
            let mut reader = Reader::open(&path, &AtomicBool::new(false)).unwrap();
            assert_eq!(reader.status(), Status::Complete);
            assert_eq!(reader.count(), 1);
            let row = reader.next_record().unwrap().unwrap();
            assert_eq!(row.source_sequence, 5);
            assert_eq!(row.ordinal, 0);
            assert_eq!(row.route, route);
            assert_eq!(row.boundary, boundary);
            assert_eq!(row.bytes, packet.payload);
            assert_eq!(row.mqtt_qos, qos);
            assert_eq!(row.retain, packet.retain);
            assert!(reader.next_record().unwrap().is_none());
            drop(reader);
            drop(rec);
            std::fs::remove_file(path).unwrap();
            std::fs::remove_dir(root).unwrap();
        }
    }
    #[test]
    fn v2_start_stop_cutoff_includes_only_exact_session_at_or_between_bounds() {
        use crate::{
            Boundary, Packet, Route, TransportType,
            capture_v2::{Reader, Status},
        };
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let root = v2_temp("cutoff");
        let path = root.join("capture.jcap");
        let mut rec = Recorder::start_v2(&path, key, TransportType::Tcp).unwrap();
        let start = rec.since.unwrap();
        let stop = start + std::time::Duration::from_millis(10);
        let tick = std::time::Duration::from_micros(1);
        let mut packet = Packet {
            timestamp: start - tick,
            direction: Direction::Rx,
            route: Route::Default,
            boundary: Boundary::Stream,
            payload: Arc::from([0]),
            retain: false,
            mqtt_qos: None,
        };
        rec.offer_v2(key, 1, &packet);
        packet.timestamp = start;
        rec.offer_v2(key, 2, &packet);
        // Stop drains source events already pending at a bounded snapshot. The
        // original cutoff is sticky, and queued packets after it must be excluded.
        assert!(rec.mark_terminal_stop(stop));
        assert!(rec.mark_terminal_stop(stop + tick));
        packet.timestamp = stop;
        rec.offer_v2(key, 3, &packet);
        packet.timestamp = stop + tick;
        rec.offer_v2(key, 4, &packet);
        packet.timestamp = stop;
        rec.offer_v2(
            SessionKey {
                session_id: 1,
                epoch: 3,
            },
            5,
            &packet,
        );
        rec.stop();
        rec.offer_v2(key, 6, &packet);
        wait_v2(&rec);
        assert_eq!(rec.status(), RecordingStatus::Finished);
        let mut reader = Reader::open(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(reader.status(), Status::Complete);
        assert_eq!(reader.count(), 2);
        let first = reader.next_record().unwrap().unwrap();
        let second = reader.next_record().unwrap().unwrap();
        assert_eq!(
            (first.ordinal, first.source_sequence, first.elapsed_us),
            (0, 2, 0)
        );
        assert_eq!(
            (second.ordinal, second.source_sequence, second.elapsed_us),
            (1, 3, 10_000)
        );
        assert!(reader.next_record().unwrap().is_none());
        drop(reader);
        drop(rec);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn v2_queue_limits_abort_at_exact_source_sequence_and_preserve_admitted_prefix() {
        use crate::{
            Boundary, Packet, Route, TransportType,
            capture_v2::{AbortReason, Reader, RecoveryReason, Status},
        };
        let key = SessionKey {
            session_id: 5,
            epoch: 9,
        };
        for (name, size, admitted) in [
            ("entries", 8usize, CAPACITY),
            ("bytes", MQTT_LIMIT, MQTT_BUDGET / (MQTT_LIMIT + 128)),
        ] {
            let root = v2_temp(name);
            let path = root.join("capture.jcap");
            let (ready_tx, ready_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let mut rec =
                Recorder::start_v2_with_ready(&path, key, TransportType::Tcp, move || {
                    let _ = ready_tx.send(());
                    // Sender drops on unwind; never leave an abandoned test worker blocked.
                    let _ = release_rx.recv();
                })
                .unwrap();
            ready_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let mut packet = Packet {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                route: Route::Default,
                boundary: Boundary::Stream,
                payload: Arc::from(vec![0; size]),
                retain: false,
                mqtt_qos: None,
            };
            // Different content and nonconsecutive source sequences demonstrate
            // captured ordinals are not substituted for source event identity.
            for i in 0..admitted {
                packet.payload = Arc::from(vec![(i % 251) as u8; size]);
                rec.offer_v2(key, 100 + 3 * i as u64, &packet);
            }
            assert_eq!(rec.v2.as_ref().unwrap().ordinal, admitted as u64);
            assert_eq!(
                rec.progress.mqtt_bytes.load(Ordering::Relaxed),
                admitted * (size + 128)
            );
            let missing = 100 + 3 * admitted as u64;
            rec.offer_v2(key, missing, &packet);
            rec.offer_v2(key, missing + 4, &packet);
            assert_eq!(rec.status(), RecordingStatus::Draining);
            assert!(
                rec.progress
                    .error
                    .get()
                    .unwrap()
                    .contains(&format!("first missing source sequence {missing}"))
            );
            release_tx.send(()).unwrap();
            wait_v2(&rec);
            assert!(matches!(rec.status(), RecordingStatus::Failed(_)));
            assert_eq!(rec.progress.mqtt_bytes.load(Ordering::Relaxed), 0);
            let partial = terminal_file(&path, "partial");
            assert!(!path.exists());
            let mut reader = Reader::open(&partial, &AtomicBool::new(false)).unwrap();
            assert_eq!(reader.count(), admitted as u64);
            assert_eq!(
                reader.status(),
                Status::RecoveredPrefix(RecoveryReason::Aborted {
                    reason: AbortReason::QueueOverflow,
                    first_missing: Some(missing)
                })
            );
            for i in 0..admitted {
                let record = reader.next_record().unwrap().unwrap();
                assert_eq!(record.ordinal, i as u64);
                assert_eq!(record.source_sequence, 100 + 3 * i as u64);
                assert_eq!(record.bytes.len(), size);
                assert!(record.bytes.iter().all(|&b| b == (i % 251) as u8));
            }
            assert!(reader.next_record().unwrap().is_none());
            drop(reader);
            drop(rec);
            std::fs::remove_file(partial).unwrap();
            std::fs::remove_dir(root).unwrap();
        }
    }
    #[test]
    fn v2_limit_keeps_verified_partial_with_first_missing_source_sequence() {
        use crate::{
            Boundary, Packet, Route, TransportType,
            capture_v2::{AbortReason, Reader, RecoveryReason, Status},
        };
        let root = v2_temp("limit");
        let path = root.join("capture.jcap");
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let mut rec = Recorder::start_v2(&path, key, TransportType::Tcp).unwrap();
        let mut packet = Packet {
            timestamp: Instant::now(),
            direction: Direction::Tx,
            route: Route::Default,
            boundary: Boundary::Stream,
            payload: Arc::from([3, 4]),
            retain: false,
            mqtt_qos: None,
        };
        rec.offer_v2(key, 1, &packet);
        packet.payload = Arc::from(vec![0; MQTT_LIMIT + 1]);
        rec.offer_v2(key, 9, &packet);
        wait_v2(&rec);
        assert!(
            matches!(rec.status(),RecordingStatus::Failed(reason) if reason.contains("first missing source sequence 9"))
        );
        let partial = terminal_file(&path, "partial");
        assert_eq!(rec.terminal_path(), Some(partial.as_path()));
        assert!(!path.exists());
        let reader = Reader::open(&partial, &AtomicBool::new(false)).unwrap();
        assert_eq!(reader.count(), 1);
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Aborted {
                reason: AbortReason::Limit,
                first_missing: Some(9)
            })
        );
        drop(reader);
        drop(rec);
        std::fs::remove_file(partial).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[cfg(feature = "ble-native")]
    #[test]
    fn flat_ble_sidecar_preserves_six_fields_for_rx_tx_and_empty_payload() {
        let dir = std::env::temp_dir().join(format!(
            "janus-ble-sidecar-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let prefix = dir.join("ble-fixture");
        let key = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        let mut recorder = Recorder::start(&prefix, key, true, false, true).unwrap();
        for (direction, bytes, characteristic) in [
            (Direction::Rx, vec![0, 0x8f], 2),
            (Direction::Tx, vec![0xff, 0x0a], 3),
            (Direction::Rx, vec![], 2),
        ] {
            recorder.offer_gatt(
                &DataPacket {
                    timestamp: Instant::now(),
                    direction,
                    payload: bytes,
                },
                1,
                characteristic,
            );
        }
        drop(recorder);
        let text = std::fs::read_to_string(terminal_file(&prefix, "ble.tsv")).unwrap();
        let mut rows = text.lines();
        assert_eq!(
            rows.next(),
            Some("ms\tdirection\tlength\tservice\tcharacteristic\tdata")
        );
        for (row, (dir, len, characteristic, data)) in rows.by_ref().zip([
            ("Rx", "2", 2, "008F"),
            ("Tx", "2", 3, "FF0A"),
            ("Rx", "0", 2, ""),
        ]) {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 6);
            assert!(fields[0].parse::<u64>().is_ok());
            assert_eq!(
                &fields[1..],
                &[
                    dir,
                    len,
                    &format!("{:032x}", 1),
                    &format!("{characteristic:032x}"),
                    data
                ]
            );
        }
        assert_eq!(text.lines().count(), 4);
        assert_eq!(
            std::fs::read(terminal_file(&prefix, "dat")).unwrap(),
            [0, 0x8f, 0xff, 0x0a]
        );
        assert!(!terminal_file(&prefix, "log").exists());
        for ext in ["dat", "idx", "ble.tsv"] {
            std::fs::remove_file(terminal_file(&prefix, ext)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn flat_mqtt_accepts_transport_limit_and_bounds_queued_bytes() {
        let (release, gate) = mpsc::channel();
        let mut recorder = Recorder::spawn(
            CAPACITY,
            SessionKey {
                session_id: 1,
                epoch: 1,
            },
            move |rx, _| {
                gate.recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                assert_eq!(rx.into_iter().count(), MQTT_BUDGET / MQTT_LIMIT);
                Ok(())
            },
        )
        .unwrap();
        recorder.since = Some(Instant::now());
        let msg = crate::Packet {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            route: crate::Route::Topic("a".into()),
            boundary: crate::Boundary::Message,
            payload: vec![42; MQTT_LIMIT - 3].into(),
            retain: false,
            mqtt_qos: None,
        };
        for _ in 0..MQTT_BUDGET / MQTT_LIMIT {
            recorder.offer_message(&msg);
        }
        let progress = recorder.progress.clone();
        assert_eq!(progress.mqtt_bytes.load(Ordering::Relaxed), MQTT_BUDGET);
        assert!(progress.error.get().is_none());
        recorder.offer_message(&msg);
        assert!(
            matches!(recorder.status(),RecordingStatus::Failed(reason) if reason.contains("byte limit"))
        );
        release.send(()).unwrap();
        drop(recorder);
        assert_eq!(progress.mqtt_bytes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn flat_capture_excludes_queued_packets_before_start_and_never_reuses_a_prefix() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!(
            "janus-terminal-gate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("uart-a");
        let key = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        let mut rec = Recorder::start(&path, key, true, true, true).unwrap();
        let start = rec.since.unwrap();
        let mut packet = DataPacket {
            timestamp: start - std::time::Duration::from_millis(1),
            direction: Direction::Rx,
            payload: b"before".to_vec(),
        };
        rec.offer(&packet);
        packet.timestamp = start;
        packet.payload = b"ok\r\n\0\xff".to_vec();
        rec.offer(&packet);
        assert!(rec.mark_terminal_stop(start));
        assert!(rec.mark_terminal_stop(start + std::time::Duration::from_secs(1)));
        packet.timestamp = start + std::time::Duration::from_millis(1);
        rec.offer(&packet);
        rec.stop();
        assert!(!rec.mark_terminal_stop(start));
        drop(rec);
        assert_eq!(
            fs::read(path.with_extension("dat")).unwrap(),
            packet.payload
        );
        assert_eq!(
            fs::read_to_string(path.with_extension("log")).unwrap(),
            "0\tRX\tok\\r\\n\\x00\\xff\n"
        );
        assert!(RecordingSink::create_files(&path, key, true, true, true).is_err());
        assert_eq!(
            fs::read(path.with_extension("dat")).unwrap(),
            packet.payload
        );
        for ext in ["dat", "idx", "log"] {
            fs::remove_file(path.with_extension(ext)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn saturating_the_queue_closes_only_the_producer_and_drains_accepted_packets() {
        let (release, gate) = mpsc::channel();
        let (report, accepted) = mpsc::channel();
        let mut recorder = Recorder::spawn(
            1,
            SessionKey {
                session_id: 1,
                epoch: 1,
            },
            move |rx, _| {
                gate.recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap();
                report
                    .send(rx.into_iter().map(|p| p.packet.payload).collect::<Vec<_>>())
                    .unwrap();
                Ok(())
            },
        )
        .unwrap();
        for n in 1..=3 {
            recorder.offer(&DataPacket {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                payload: vec![n],
            });
        }
        assert!(
            matches!(recorder.status(),RecordingStatus::Failed(message) if message.contains("queue full"))
        );
        release.send(()).unwrap();
        drop(recorder);
        assert_eq!(accepted.recv().unwrap(), vec![vec![1]]);
    }
}
