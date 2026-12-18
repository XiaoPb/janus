//! Per-segment bounded writer. No filesystem operation runs in pump/start/stop.
use crate::{
    Direction, SessionKey,
    recording::{RecordingSink, terminal_file},
};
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
    mqtt_bytes: AtomicUsize,
    opened: AtomicBool,
    terminal_path: OnceLock<PathBuf>,
    error: OnceLock<String>,
    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
    fixture_finished: AtomicBool,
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

pub(crate) struct Recorder {
    since: Option<Instant>,
    until: Option<Instant>,
    queue: Option<SyncSender<Capture>>,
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
        let mut recorder = Self::spawn(CAPACITY, move |rx, progress| {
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
        let mut recorder = Self::spawn(CAPACITY, move |rx, progress| {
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
            self.interrupt("oversized capture packet".into());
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
        run: impl FnOnce(mpsc::Receiver<Capture>, &Progress) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (queue, rx) = mpsc::sync_channel(capacity);
        let progress = Arc::new(Progress::default());
        let target = progress.clone();
        let worker = thread::Builder::new()
            .name("janus-record".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(rx, &target)));
                if let Err(e) =
                    result.unwrap_or_else(|_| Err(io::Error::other("recording worker panicked")))
                {
                    let _ = target.error.set(e.to_string());
                }
            })?;
        Ok(Self {
            queue: Some(queue),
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

    pub fn terminal_path(&self) -> Option<&Path> {
        self.progress.terminal_path.get().map(PathBuf::as_path)
    }

    pub fn done(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn status(&self) -> RecordingStatus {
        let done = self.done();
        if let Some(e) = self.progress.error.get() {
            return RecordingStatus::Failed(e.clone());
        }
        if done {
            #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
            if self.fixture.is_some() && self.progress.fixture_finished.load(Ordering::Acquire) {
                return RecordingStatus::Finished;
            }
            if self.queue.is_some() {
                return RecordingStatus::Failed("recording worker exited unexpectedly".into());
            }
            return RecordingStatus::Finished;
        }
        if self.queue.is_none() {
            RecordingStatus::Draining
        } else if self.progress.opened.load(Ordering::Acquire) {
            RecordingStatus::Active
        } else {
            RecordingStatus::Starting
        }
    }
    pub(crate) fn mark_terminal_stop(&mut self, until: Instant) -> bool {
        if self.since.is_none() || self.queue.is_none() {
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
    }
    pub fn interrupt(&mut self, reason: String) {
        if self.queue.is_some() {
            self.stop();
            let _ = self.progress.error.set(reason);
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
                self.interrupt("recording exceeds MQTT message limit".into());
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
                self.interrupt("recording queue byte limit reached".into());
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
            self.interrupt("recording packet exceeds 64 KiB".into());
            return;
        }
        if let Err(e) = queue.try_send(capture) {
            let reason = match e {
                TrySendError::Full(_) => "recording queue full; capture interrupted",
                TrySendError::Disconnected(_) => {
                    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
                    if self.fixture.is_some() {
                        // Worker owns the outcome. It may be dropping its
                        // receiver immediately before publishing terminal state.
                        return;
                    }
                    "recording worker disconnected"
                }
            };
            self.interrupt(reason.into());
        }
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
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
        let mut recorder = Recorder::spawn(CAPACITY, move |rx, _| {
            gate.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert_eq!(rx.into_iter().count(), MQTT_BUDGET / MQTT_LIMIT);
            Ok(())
        })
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
        let mut recorder = Recorder::spawn(1, move |rx, _| {
            gate.recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            report
                .send(rx.into_iter().map(|p| p.packet.payload).collect::<Vec<_>>())
                .unwrap();
            Ok(())
        })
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
