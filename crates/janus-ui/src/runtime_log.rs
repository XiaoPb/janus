//! Application diagnostics. Only typed, low-rate events enter this sink.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

const QUEUE_SIZE: usize = 256;
const MAX_BYTES: u64 = 1024 * 1024;
const SEGMENTS: usize = 4;
const IO_RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    Off,
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl Level {
    pub(crate) const ALL: [Self; 6] = [
        Self::Off,
        Self::Error,
        Self::Warn,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Error => "Error",
            Self::Warn => "Warn",
            Self::Info => "Info",
            Self::Debug => "Debug",
            Self::Trace => "Trace",
        }
    }

    fn allows(self, message: Self) -> bool {
        message != Self::Off && message <= self
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Event {
    Started,
    Stopped,
    PreferencesApplied,
    PreferencesFailed,
    CaptureFailed,
    ProtocolCaptureFailed,
    WindowReady,
    BleScanStarted,
    BleScanFailed,
    TransportOpened(Transport),
    TransportClosed(Transport),
    TransportError(Transport),
    Navigate(crate::Route),
}

#[derive(Clone, Copy)]
pub(crate) enum Transport {
    Uart,
    Ble,
    Tcp,
    Udp,
    Rtt,
    Mqtt,
    CsvReplay,
    Other,
}

impl Transport {
    pub(crate) fn network(kind: &str) -> Self {
        match kind {
            "ble" => Self::Ble,
            "tcp" => Self::Tcp,
            "udp" => Self::Udp,
            "rtt" => Self::Rtt,
            "mqtt" => Self::Mqtt,
            _ => Self::Other,
        }
    }

    fn from_type(kind: janus_core::TransportType) -> Self {
        use janus_core::TransportType;
        match kind {
            TransportType::Serial => Self::Uart,
            TransportType::BleNative | TransportType::BleAt => Self::Ble,
            TransportType::Tcp => Self::Tcp,
            TransportType::Udp => Self::Udp,
            TransportType::Rtt => Self::Rtt,
            TransportType::Mqtt => Self::Mqtt,
            TransportType::CsvReplay => Self::CsvReplay,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Uart => "uart",
            Self::Ble => "ble",
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Rtt => "rtt",
            Self::Mqtt => "mqtt",
            Self::CsvReplay => "csv_replay",
            Self::Other => "other",
        }
    }
}

/// Low-rate connection lifecycle events from the ordered application event bus.
#[derive(Default)]
pub(crate) struct SessionEvents {
    // An error/close event carries only a device ID. The Connected event
    // precedes them on this bus. Retire IDs on close, never guess a category.
    active: std::collections::HashMap<janus_core::DeviceId, Transport>,
}

impl SessionEvents {
    pub(crate) fn event(&mut self, event: &janus_services::AppEvent) -> Option<Event> {
        use janus_services::AppEvent;

        match event {
            AppEvent::Connected {
                device_id,
                transport,
            } => {
                let kind = Transport::from_type(*transport);
                self.active.insert(*device_id, kind);
                Some(Event::TransportOpened(kind))
            }
            AppEvent::Disconnected { device_id, .. } => Some(Event::TransportClosed(
                self.active.remove(device_id).unwrap_or(Transport::Other),
            )),
            AppEvent::Error { device_id, .. } => Some(Event::TransportError(
                self.active
                    .get(device_id)
                    .copied()
                    .unwrap_or(Transport::Other),
            )),
            _ => None,
        }
    }
}

impl Event {
    fn fields(self) -> (Level, &'static str, &'static str) {
        match self {
            Self::Started => (Level::Info, "application_started", "-"),
            Self::Stopped => (Level::Info, "application_stopped", "-"),
            Self::PreferencesApplied => (Level::Info, "storage_preferences_applied", "-"),
            Self::PreferencesFailed => (Level::Warn, "preferences_apply_failed", "-"),
            Self::CaptureFailed => (Level::Error, "device_capture_failed", "-"),
            Self::ProtocolCaptureFailed => (Level::Error, "protocol_csv_start_failed", "-"),
            Self::WindowReady => (Level::Trace, "window_ready", "-"),
            Self::BleScanStarted => (Level::Debug, "ble_scan_started", "-"),
            Self::BleScanFailed => (Level::Warn, "ble_scan_failed", "-"),
            Self::TransportOpened(kind) => (Level::Info, "session_opened", kind.label()),
            Self::TransportClosed(kind) => (Level::Info, "session_closed", kind.label()),
            Self::TransportError(kind) => (Level::Warn, "transport_error", kind.label()),
            Self::Navigate(route) => (Level::Debug, "navigate", route.key()),
        }
    }
}

#[derive(Clone, Default)]
struct Config {
    path: Option<PathBuf>,
    level: Level,
    generation: u64,
}

enum Detail {
    Static(&'static str),
    Folder {
        stage: &'static str,
        platform: &'static str,
        kind: io::ErrorKind,
        code: Option<i32>,
    },
}

impl std::fmt::Display for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static(value) => f.write_str(value),
            Self::Folder {
                stage,
                platform,
                kind,
                code,
            } => {
                write!(f, "platform={platform} stage={stage} kind={kind:?}")?;
                if let Some(code) = code {
                    write!(f, " os_code={code} os_hex=0x{:08X}", *code as u32)?;
                }
                Ok(())
            }
        }
    }
}

struct Entry {
    generation: u64,
    time: jiff::Timestamp,
    level: Level,
    code: &'static str,
    detail: Detail,
}

struct Runtime {
    tx: SyncSender<Option<Entry>>,
    config: Mutex<Config>,
    failed: AtomicBool,
    closing: AtomicBool,
    dropped: AtomicU64,
    recent: Mutex<Recent>,
}

// Only retain successfully written event codes. Never read arbitrary files or include Detail.
#[derive(Clone, Default)]
pub(crate) struct Recent {
    generation: u64,
    pub(crate) filename: String,
    pub(crate) lines: std::collections::VecDeque<String>,
}
impl Recent {
    fn record(&mut self, generation: u64, filename: String, line: String) {
        if self.generation != generation {
            self.lines.clear();
        }
        self.generation = generation;
        self.filename = filename;
        if self.lines.len() >= 64 {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

pub(crate) fn recent() -> Recent {
    let Some(log) = LOGGER.get() else {
        return Recent::default();
    };
    let Ok(config) = log.config.lock() else {
        return Recent::default();
    };
    log.recent
        .lock()
        .ok()
        .filter(|r| r.generation == config.generation && config.level != Level::Off)
        .map(|r| r.clone())
        .unwrap_or_default()
}

static LOGGER: OnceLock<Arc<Runtime>> = OnceLock::new();
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

pub(crate) struct RunGuard(mpsc::Receiver<()>);

/// The fixture and test processes never install the production writer.
pub(crate) fn start() -> Option<RunGuard> {
    let (tx, rx) = mpsc::sync_channel(QUEUE_SIZE);
    let (done, finished) = mpsc::sync_channel(1);
    let log = Arc::new(Runtime {
        tx,
        config: Mutex::new(Config {
            level: Level::Off,
            ..Config::default()
        }),
        failed: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        dropped: AtomicU64::new(0),
        recent: Mutex::default(),
    });
    let background = Arc::clone(&log);
    if std::thread::Builder::new()
        .name("janus-runtime-log".into())
        .spawn(move || {
            worker(&background, &rx);
            let _ = done.send(());
        })
        .is_err()
    {
        UNAVAILABLE.store(true, Relaxed);
        return None;
    }
    // start is called once, from run, before constructing the app.
    assert!(LOGGER.set(log).is_ok());
    Some(RunGuard(finished))
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        emit(Event::Stopped);
        if let Some(log) = LOGGER.get() {
            log.closing.store(true, Relaxed);
            let _ = log.tx.try_send(None);
        }
        // Don't hold the process open indefinitely on a disconnected drive.
        let _ = self.0.recv_timeout(Duration::from_millis(350));
    }
}

pub(crate) fn configure(path: Option<PathBuf>, level: Level) {
    if let Some(log) = LOGGER.get() {
        set_config(log, path, level);
    }
}

fn set_config(log: &Runtime, path: Option<PathBuf>, level: Level) {
    let mut config = log.config.lock().expect("runtime log config");
    if config.path != path || config.level != level {
        if config.path != path || level == Level::Off {
            config.generation = config.generation.wrapping_add(1);
            log.dropped.store(0, Relaxed);
            log.failed
                .store(path.is_none() && level != Level::Off, Relaxed);
        }
        config.path = path;
        config.level = level;
    }
    drop(config);
    let _ = log.tx.try_send(None);
}

pub(crate) fn directory(root: PathBuf) -> PathBuf {
    root.join("log").join("app")
}

pub(crate) fn failed() -> bool {
    UNAVAILABLE.load(Relaxed) || LOGGER.get().is_some_and(|log| log.failed.load(Relaxed))
}

pub(crate) fn emit(event: Event) {
    let (level, code, detail) = event.fields();
    emit_fields(level, code, Detail::Static(detail));
}

#[cfg(windows)]
pub(crate) fn folder_opened_via(route: &'static str) {
    let route = match route {
        "registered_manager" | "registered_manager_tab" | "system_folder" => route,
        _ => "unknown",
    };
    if cfg!(debug_assertions) && std::env::var_os("JANUS_DEBUG_FOLDERS").is_some() {
        eprintln!("JANUS_FOLDER open_folder_accepted route={route}");
    }
    emit_fields(Level::Debug, "open_folder_accepted", Detail::Static(route));
}

pub(crate) fn folder_open_failed(
    stage: &'static str,
    platform: &'static str,
    kind: io::ErrorKind,
    code: Option<i32>,
) {
    let detail = folder_failure(stage, platform, kind, code);
    if cfg!(debug_assertions) && std::env::var_os("JANUS_DEBUG_FOLDERS").is_some() {
        eprintln!("JANUS_FOLDER open_folder_failed {detail}");
    }
    emit_fields(Level::Warn, "open_folder_failed", detail);
}

fn folder_failure(
    stage: &'static str,
    platform: &'static str,
    kind: io::ErrorKind,
    code: Option<i32>,
) -> Detail {
    let stage = match stage {
        "validate"
        | "create_directory"
        | "initialize_com"
        | "parse_pidl"
        | "open_pidl"
        | "reveal_pidl"
        | "system_folder_class"
        | "system_folder_open"
        | "pick_folder"
        | "registered_handler"
        | "arke_tab_target"
        | "arke_tab_timeout"
        | "registered_launch"
        | "registered_exit"
        | "shell_execute"
        | "desktop_explore"
        | "launch"
        | "exit" => stage,
        _ => "unknown",
    };
    let platform = match platform {
        "windows" | "macos" | "linux" | "other" => platform,
        _ => "other",
    };
    Detail::Folder {
        stage,
        platform,
        kind,
        code,
    }
}

pub(crate) fn panic_marker() {
    // Never record the panic message (it may contain input or filesystem paths).
    if let Some(log) = LOGGER.get()
        && let Ok(config) = log.config.try_lock()
    {
        push(
            log,
            &config,
            Level::Error,
            "application_panic",
            Detail::Static("-"),
        );
    }
}

fn emit_fields(level: Level, code: &'static str, detail: Detail) {
    if let Some(log) = LOGGER.get() {
        enqueue(log, level, code, detail);
    }
}

fn enqueue(log: &Runtime, level: Level, code: &'static str, detail: Detail) {
    if let Ok(config) = log.config.lock() {
        push(log, &config, level, code, detail);
    }
}

fn push(log: &Runtime, config: &Config, level: Level, code: &'static str, detail: Detail) {
    if config.path.is_none() || !config.level.allows(level) {
        return;
    }
    let entry = Entry {
        generation: config.generation,
        time: janus_core::time::wall_now(),
        level,
        code,
        detail,
    };
    if matches!(log.tx.try_send(Some(entry)), Err(TrySendError::Full(_))) {
        log.dropped.fetch_add(1, Relaxed);
    }
}

fn worker(log: &Runtime, rx: &mpsc::Receiver<Option<Entry>>) {
    let mut active = None::<u64>;
    let mut sink = None::<Segmented>;
    let mut retry = None::<Instant>;
    loop {
        let received = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(message) => message,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if log.closing.load(Relaxed) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        let config = log.config.lock().expect("runtime log config").clone();
        if active != Some(config.generation) {
            active = Some(config.generation);
            sink = None;
            retry = None;
        }
        let Some(path) = config
            .path
            .as_deref()
            .filter(|_| config.level != Level::Off)
        else {
            continue;
        };
        if sink.is_none() && retry.is_none_or(|retry| Instant::now() >= retry) {
            let attempt = Segmented::open(path);
            set_status(log, config.generation, attempt.is_err());
            sink = attempt.ok();
            retry = sink.is_none().then(|| Instant::now() + IO_RETRY);
        }
        if let Some(entry) = received
            && entry.generation == config.generation
            && config.level.allows(entry.level)
            && let Some(file) = &mut sink
        {
            let dropped = log.dropped.swap(0, Relaxed);
            let local_time = local_timestamp(entry.time, janus_core::time::system_zone());
            let result = (|| {
                if dropped > 0 && config.level.allows(Level::Warn) {
                    file.write(&format!(
                        "{}\tWarn\tqueue_dropped\t{}\n",
                        local_time, dropped
                    ))?;
                }
                file.write(&format!(
                    "{}\t{}\t{}\t{}\n",
                    local_time,
                    entry.level.label(),
                    entry.code,
                    entry.detail
                ))
            })();
            if result.is_ok()
                && let Ok(mut recent) = log.recent.lock()
            {
                recent.record(
                    config.generation,
                    format!("{}-{:02}.log", file.prefix, file.index + 1),
                    format!("{} {} {}", local_time, entry.level.label(), entry.code),
                );
            }
            if result.is_err() {
                set_status(log, config.generation, true);
                sink = None;
                retry = Some(Instant::now() + IO_RETRY);
            }
        }
        if log.closing.load(Relaxed) && sink.is_none() {
            break;
        }
    }
}

fn local_timestamp(time: jiff::Timestamp, zone: jiff::tz::TimeZone) -> String {
    time.to_zoned(zone)
        .strftime("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string()
}

fn set_status(log: &Runtime, generation: u64, failed: bool) {
    if log.config.lock().expect("runtime log config").generation == generation {
        log.failed.store(failed, Relaxed);
    }
}

struct Segmented {
    root: PathBuf,
    prefix: String,
    files: Vec<File>,
    index: usize,
    bytes: u64,
    limit: u64,
}

impl Segmented {
    fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let now = janus_core::time::wall_now();
        let nonce = now.as_nanosecond().max(0);
        let local = now
            .to_zoned(janus_core::time::system_zone())
            .strftime("%Y%m%d-%H%M%S-%3f%z")
            .to_string();
        let prefix = format!("janus-{local}-{}-{nonce}", std::process::id());
        let file = Self::create(root, &prefix, 0)?;
        Ok(Self {
            root: root.to_owned(),
            prefix,
            files: vec![file],
            index: 0,
            bytes: 0,
            limit: MAX_BYTES,
        })
    }

    fn create(root: &Path, prefix: &str, index: usize) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("{prefix}-{:02}.log", index + 1)))
    }

    fn write(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64;
        if self.bytes.saturating_add(len) > self.limit {
            self.index = (self.index + 1) % SEGMENTS;
            if self.index == self.files.len() {
                self.files
                    .push(Self::create(&self.root, &self.prefix, self.index)?);
            } else {
                // Only truncate the handle that this invocation created; never
                // reopen a filename that the user or another process may own.
                self.files[self.index].set_len(0)?;
                self.files[self.index].rewind()?;
            }
            self.bytes = 0;
        }
        self.files[self.index].write_all(line.as_bytes())?;
        self.bytes += len;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_events_preserve_transport_categories_and_retire_disconnected_ids() {
        use janus_core::{Error, TransportType};
        use janus_services::AppEvent;

        let mut sessions = SessionEvents::default();
        let transports = [
            (TransportType::Serial, "uart"),
            (TransportType::BleNative, "ble"),
            (TransportType::BleAt, "ble"),
            (TransportType::Tcp, "tcp"),
            (TransportType::Udp, "udp"),
            (TransportType::Rtt, "rtt"),
            (TransportType::Mqtt, "mqtt"),
            (TransportType::CsvReplay, "csv_replay"),
        ];
        let fields = |sessions: &mut SessionEvents, event| sessions.event(&event).unwrap().fields();
        let error = |device_id| AppEvent::Error {
            device_id,
            error: Error::Operation("test-only error".into()),
        };
        let disconnected = |device_id| AppEvent::Disconnected {
            device_id,
            reason: "test-only reason".into(),
        };

        // Interleave live devices: another device's connection must not affect
        // the category of an existing device's errors or close.
        for (index, &(transport, label)) in transports.iter().enumerate() {
            let event = AppEvent::Connected {
                device_id: index as u64 + 1,
                transport,
            };
            assert_eq!(
                fields(&mut sessions, event),
                (Level::Info, "session_opened", label)
            );
        }
        for (index, &(_, label)) in transports.iter().enumerate().rev() {
            let id = index as u64 + 1;
            assert_eq!(
                fields(&mut sessions, error(id)),
                (Level::Warn, "transport_error", label)
            );
            assert_eq!(
                fields(&mut sessions, disconnected(id)),
                (Level::Info, "session_closed", label)
            );
            assert_eq!(
                fields(&mut sessions, error(id)),
                (Level::Warn, "transport_error", "other")
            );
        }
        assert_eq!(
            fields(&mut sessions, disconnected(99)),
            (Level::Info, "session_closed", "other")
        );

        // Unknown or already-disconnected IDs cannot inherit a stale category.
        assert_eq!(
            fields(
                &mut sessions,
                AppEvent::Connected {
                    device_id: 1,
                    transport: TransportType::Mqtt,
                }
            ),
            (Level::Info, "session_opened", "mqtt")
        );
        assert_eq!(
            fields(&mut sessions, error(1)),
            (Level::Warn, "transport_error", "mqtt")
        );
        assert!(
            sessions
                .event(&AppEvent::Status {
                    device_id: 1,
                    status: janus_core::DeviceStatus::Connected,
                })
                .is_none()
        );
    }
    #[test]
    fn session_events_follow_real_tcp_loopback_service_lifecycle() {
        use janus_services::{AppService, EventFilter};
        use std::net::{Ipv4Addr, Shutdown, TcpListener};

        // A private ephemeral loopback listener, never a physical device or remote host.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let events = app.subscribe(EventFilter::all());
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();

        let mut sessions = SessionEvents::default();
        let first = sessions
            .event(&events.try_recv().unwrap())
            .unwrap()
            .fields();
        assert_eq!(first, (Level::Info, "session_opened", "tcp"));
        peer.shutdown(Shutdown::Write).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.is_connected(id) {
            assert!(Instant::now() < deadline, "TCP service did not process EOF");
            app.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        let remaining: Vec<_> = events
            .try_iter()
            .filter_map(|event| sessions.event(&event).map(Event::fields))
            .collect();
        assert!(remaining.contains(&(Level::Info, "session_closed", "tcp")));
        assert!(remaining.iter().all(|(_, _, category)| *category == "tcp"));
    }

    #[test]
    fn feedback_recent_is_bounded_and_isolates_storage_generations() {
        let mut r = Recent::default();
        for i in 0..70 {
            r.record(1, "janus-01.log".into(), i.to_string());
        }
        assert_eq!(r.lines.len(), 64);
        assert_eq!(r.lines.front().unwrap(), "6");
        r.record(2, "janus-02.log".into(), "Info application_started".into());
        assert_eq!(r.lines.len(), 1);
        assert_eq!(r.filename, "janus-02.log");
    }

    #[test]
    fn runtime_timestamp_applies_the_local_offset_to_each_event() {
        let event: jiff::Timestamp = "2026-12-15T20:01:02.345Z".parse().unwrap();
        assert_eq!(
            local_timestamp(event, jiff::tz::offset(8).to_time_zone()),
            "2026-12-16T04:01:02.345+08:00"
        );
        assert_eq!(
            local_timestamp(event, jiff::tz::offset(-5).to_time_zone()),
            "2026-12-15T15:01:02.345-05:00"
        );
    }

    #[test]
    fn default_level_filters_verbose_events_and_off_filters_all() {
        assert!(Level::default().allows(Level::Info));
        assert!(!Level::default().allows(Level::Debug));
        assert!(Level::Trace.allows(Level::Error));
        assert!(Level::ALL.iter().all(|&level| !Level::Off.allows(level)));
        assert_eq!(serde_json::to_string(&Level::Warn).unwrap(), "\"warn\"");
    }

    #[test]
    fn worker_routes_new_events_and_recovers_from_an_unwritable_path() {
        fn wait_until(mut check: impl FnMut() -> bool) {
            let until = Instant::now() + Duration::from_secs(2);
            while !check() {
                assert!(Instant::now() < until, "timed out waiting for log worker");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        fn text(folder: &Path) -> String {
            fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| fs::read_to_string(entry.path()).ok())
                .collect()
        }

        let root = std::env::temp_dir().join(format!(
            "janus-log-worker-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        let obstruction = root.join("blocked");
        fs::write(&obstruction, "leave this untouched").unwrap();
        let first = root.join("first");
        let second = root.join("second");

        let (tx, rx) = mpsc::sync_channel(QUEUE_SIZE);
        let runtime = Arc::new(Runtime {
            tx,
            config: Mutex::new(Config::default()),
            failed: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            recent: Mutex::default(),
        });
        let background = Arc::clone(&runtime);
        let handle = std::thread::spawn(move || worker(&background, &rx));

        set_config(&runtime, Some(obstruction.join("log")), Level::Info);
        wait_until(|| runtime.failed.load(Relaxed));
        set_config(&runtime, Some(first.clone()), Level::Info);
        wait_until(|| first.is_dir());
        enqueue(&runtime, Level::Info, "visible_first", Detail::Static("-"));
        enqueue(
            &runtime,
            Level::Debug,
            "filtered_first",
            Detail::Static("-"),
        );
        enqueue(
            &runtime,
            Level::Warn,
            "open_folder_failed",
            folder_failure(
                "shell_execute",
                "windows",
                io::ErrorKind::PermissionDenied,
                Some(5),
            ),
        );
        wait_until(|| {
            text(&first).contains("open_folder_failed\tplatform=windows stage=shell_execute kind=PermissionDenied os_code=5 os_hex=0x00000005")
        });
        wait_until(|| text(&first).contains("visible_first"));
        assert!(!runtime.failed.load(Relaxed));

        set_config(&runtime, Some(second.clone()), Level::Debug);
        enqueue(
            &runtime,
            Level::Debug,
            "visible_second",
            Detail::Static("-"),
        );
        wait_until(|| text(&second).contains("visible_second"));
        assert!(!text(&first).contains("visible_second"));
        assert!(!text(&first).contains("filtered_first"));

        let disabled = root.join("disabled");
        set_config(&runtime, Some(disabled.clone()), Level::Off);
        enqueue(
            &runtime,
            Level::Error,
            "disabled_event",
            Detail::Static("-"),
        );
        runtime.closing.store(true, Relaxed);
        let _ = runtime.tx.try_send(None);
        handle.join().unwrap();
        assert!(!disabled.exists());
        assert_eq!(
            fs::read_to_string(&obstruction).unwrap(),
            "leave this untouched"
        );

        for folder in [first, second] {
            for file in fs::read_dir(&folder).unwrap() {
                fs::remove_file(file.unwrap().path()).unwrap();
            }
            fs::remove_dir(folder).unwrap();
        }
        fs::remove_file(obstruction).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn segmented_files_rotate_only_this_writers_slots() {
        let root = std::env::temp_dir().join(format!(
            "janus-runlog-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        {
            let mut output = Segmented::open(&root).unwrap();
            let unrelated = root.join("older.log");
            fs::write(&unrelated, "leave this untouched").unwrap();
            output.limit = 8;
            for i in 0..9 {
                output.write(&format!("line-{i}\n")).unwrap();
            }
            assert_eq!(output.files.len(), SEGMENTS);
            drop(output);
            assert_eq!(
                fs::read_to_string(unrelated).unwrap(),
                "leave this untouched"
            );
            assert!(fs::read_dir(&root).unwrap().flatten().any(|entry| {
                fs::read_to_string(entry.path()).is_ok_and(|text| text == "line-8\n")
            }));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
