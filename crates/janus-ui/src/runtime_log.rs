//! Application diagnostics. Only typed, low-rate events enter this sink.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

const HIGH_QUEUE_SIZE: usize = 64;
const LOW_QUEUE_SIZE: usize = 192;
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
    WindowReady,
    BleScanStarted,
    TransportOpened(Transport),
    TransportClosed(Transport),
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
            // Typed terminal owner reports the diagnostic; this legacy event
            // is used only for UI state and must not create another incident.
            AppEvent::Error { .. } => None,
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
            Self::WindowReady => (Level::Trace, "window_ready", "-"),
            Self::BleScanStarted => (Level::Debug, "ble_scan_started", "-"),
            Self::TransportOpened(kind) => (Level::Info, "session_opened", kind.label()),
            Self::TransportClosed(kind) => (Level::Info, "session_closed", kind.label()),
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

#[derive(Clone, Copy)]
pub(crate) enum ModbusApproval {
    Rejected,
    NotSubmitted,
    Submitted(u64),
}

enum Detail {
    ModbusApproval {
        ticket: u64,
        key: janus_services::SessionKey,
        result: ModbusApproval,
    },
    RttVendor(janus_services::rtt::VendorReport),
    Diagnostic(janus_core::diagnostic::Incident),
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
            Self::ModbusApproval {
                ticket,
                key,
                result,
            } => {
                write!(
                    f,
                    "ticket={ticket} session={} epoch={} ",
                    key.session_id, key.epoch
                )?;
                match result {
                    ModbusApproval::Rejected => f.write_str("phase=rejected"),
                    ModbusApproval::NotSubmitted => f.write_str("phase=not_submitted"),
                    ModbusApproval::Submitted(request) => {
                        write!(f, "phase=submitted request={request}")
                    }
                }
            }
            Self::Diagnostic(incident) => write!(f, "{incident}"),
            Self::RttVendor(report) => write!(f, "{report}"),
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Loss {
    queue: [u64; 6],
    io: [u64; 6],
}
impl Loss {
    fn lost(&self) -> bool {
        self.queue.iter().chain(self.io.iter()).any(|n| *n != 0)
    }
    fn severity(self) -> Level {
        if self.queue[Level::Error as usize] != 0 || self.io[Level::Error as usize] != 0 {
            Level::Error
        } else {
            Level::Warn
        }
    }
    fn merge(&mut self, other: Self) {
        for i in 0..6 {
            self.queue[i] = self.queue[i].saturating_add(other.queue[i]);
            self.io[i] = self.io[i].saturating_add(other.io[i]);
        }
    }
}

#[derive(Default)]
struct Queues {
    generation: u64,
    high: std::collections::VecDeque<Entry>,
    low: std::collections::VecDeque<Entry>,
    loss: Loss,
    high_burst: u8,
}
impl Queues {
    fn push(&mut self, entry: Entry) {
        let (queue, max) = if entry.level <= Level::Warn {
            (&mut self.high, HIGH_QUEUE_SIZE)
        } else {
            (&mut self.low, LOW_QUEUE_SIZE)
        };
        if queue.len() >= max {
            let n = &mut self.loss.queue[entry.level as usize];
            *n = n.saturating_add(1);
        } else {
            queue.push_back(entry);
        }
    }
    fn pop(&mut self) -> Option<Entry> {
        // Critical traffic is reserved and prioritized, but cannot starve
        // lower-priority messages indefinitely.
        if !self.high.is_empty() && (self.high_burst < 8 || self.low.is_empty()) {
            self.high_burst = self.high_burst.saturating_add(1);
            self.high.pop_front()
        } else {
            self.high_burst = 0;
            self.low.pop_front().or_else(|| self.high.pop_front())
        }
    }
    fn empty(&self) -> bool {
        self.high.is_empty() && self.low.is_empty()
    }
}

struct Runtime {
    queues: Mutex<Queues>,
    wake: Condvar,
    config: Mutex<Config>,
    failed: AtomicBool,
    closing: AtomicBool,
    recent: Mutex<Recent>,
}
impl Runtime {
    fn new() -> Self {
        Self {
            queues: Mutex::default(),
            wake: Condvar::new(),
            config: Mutex::new(Config {
                level: Level::Off,
                ..Config::default()
            }),
            failed: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            recent: Mutex::default(),
        }
    }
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
    let (done, finished) = mpsc::sync_channel(1);
    let log = Arc::new(Runtime::new());
    let background = Arc::clone(&log);
    if std::thread::Builder::new()
        .name("janus-runtime-log".into())
        .spawn(move || {
            worker(&background);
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
            log.wake.notify_all();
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
            *log.queues.lock().expect("runtime log queues") = Queues {
                generation: config.generation,
                ..Queues::default()
            };
            log.failed
                .store(path.is_none() && level != Level::Off, Relaxed);
        }
        config.path = path;
        config.level = level;
    }
    // Missing configured storage is an actual disabled sink, even when
    // the initial None path has not changed.
    if config.level == Level::Off || config.path.is_none() {
        log.failed.store(config.level != Level::Off, Relaxed);
    }
    drop(config);
    log.wake.notify_all();
}

pub(crate) fn directory(root: PathBuf) -> PathBuf {
    root.join("log").join("app")
}

pub(crate) fn failed() -> bool {
    UNAVAILABLE.load(Relaxed) || LOGGER.get().is_some_and(|log| log.failed.load(Relaxed))
}

pub(crate) fn rtt_vendor(report: janus_services::rtt::VendorReport) {
    emit_fields(
        if report.success {
            Level::Info
        } else {
            Level::Warn
        },
        "rtt_vendor",
        Detail::RttVendor(report),
    );
}
pub(crate) fn diagnostic(event: janus_core::diagnostic::Incident) {
    use janus_core::diagnostic::Severity;
    emit_fields(
        match event.severity {
            Severity::Warn => Level::Warn,
            Severity::Error => Level::Error,
        },
        "diagnostic",
        Detail::Diagnostic(event),
    );
}

/// Local operator decision only. Never include raw values, host/port or credentials.
pub(crate) fn modbus_approval(
    ticket: u64,
    key: janus_services::SessionKey,
    result: ModbusApproval,
) {
    emit_fields(
        if matches!(result, ModbusApproval::NotSubmitted) {
            Level::Warn
        } else {
            Level::Info
        },
        "modbus_local_approval",
        Detail::ModbusApproval {
            ticket,
            key,
            result,
        },
    );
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
    if let Some(log) = LOGGER.get() {
        panic_enqueue(log);
    }
}

fn panic_enqueue(log: &Runtime) {
    // Panic hooks may run while this same thread holds either lock. Never
    // block, and never record panic text or input. Best effort only.
    if let Ok(config) = log.config.try_lock()
        && !log.closing.load(Relaxed)
        && config.path.is_some()
        && config.level.allows(Level::Error)
        && let Ok(mut queues) = log.queues.try_lock()
        && queues.generation == config.generation
    {
        queues.push(Entry {
            generation: config.generation,
            time: janus_core::time::wall_now(),
            level: Level::Error,
            code: "application_panic",
            detail: Detail::Static("-"),
        });
        log.wake.notify_one();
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
    if log.closing.load(Relaxed) || config.path.is_none() || !config.level.allows(level) {
        return;
    }
    let entry = Entry {
        generation: config.generation,
        time: janus_core::time::wall_now(),
        level,
        code,
        detail,
    };
    if let Ok(mut queues) = log.queues.lock() {
        if queues.generation == config.generation {
            queues.push(entry);
        }
    }
    log.wake.notify_one();
}

fn worker(log: &Runtime) {
    worker_with_retry(log, IO_RETRY);
}

fn worker_with_retry(log: &Runtime, retry_delay: Duration) {
    let mut active = None::<u64>;
    let mut sink = None::<Segmented>;
    let mut retry = None::<Instant>;
    loop {
        let (entry, empty) = {
            let mut q = log.queues.lock().expect("runtime log queues");
            if q.empty() && !log.closing.load(Relaxed) {
                q = log
                    .wake
                    .wait_timeout(q, Duration::from_millis(100))
                    .expect("runtime log queue wake")
                    .0;
            }
            let entry = q.pop();
            (entry, q.empty())
        };
        let config = log.config.lock().expect("runtime log config").clone();
        if active != Some(config.generation) {
            active = Some(config.generation);
            sink = None;
            retry = None;
        }
        let closing = log.closing.load(Relaxed) && empty;
        let Some(path) = config
            .path
            .as_deref()
            .filter(|_| config.level != Level::Off)
        else {
            if closing {
                break;
            }
            continue;
        };
        if sink.is_none() && retry.is_none_or(|deadline| Instant::now() >= deadline) {
            let attempt = Segmented::open(path);
            set_status(log, config.generation, attempt.is_err());
            sink = attempt.ok();
            retry = sink.is_none().then(|| Instant::now() + retry_delay);
        }
        if let Some(entry) =
            entry.filter(|e| e.generation == config.generation && config.level.allows(e.level))
        {
            let local_time = local_timestamp(entry.time, janus_core::time::system_zone());
            let result = sink
                .as_mut()
                .ok_or_else(|| io::Error::other("sink unavailable"))
                .and_then(|file| {
                    file.write(&format!(
                        "{}\t{}\t{}\t{}\n",
                        local_time,
                        entry.level.label(),
                        entry.code,
                        entry.detail
                    ))
                });
            if result.is_ok() {
                if let (Some(file), Ok(mut recent)) = (&sink, log.recent.lock()) {
                    let id = match entry.detail {
                        Detail::Diagnostic(incident) => format!(" {}", incident.id),
                        _ => String::new(),
                    };
                    recent.record(
                        config.generation,
                        file.filename(),
                        format!(
                            "{} {} {}{}",
                            local_time,
                            entry.level.label(),
                            entry.code,
                            id
                        ),
                    );
                }
            } else {
                if let Ok(mut q) = log.queues.lock()
                    && q.generation == config.generation
                {
                    let n = &mut q.loss.io[entry.level as usize];
                    *n = n.saturating_add(1);
                }
                if sink.take().is_some() {
                    set_status(log, config.generation, true);
                    retry = Some(Instant::now() + retry_delay);
                }
            }
        }
        // Flush aggregate losses on idle/recovery/close too. Failed writes
        // restore this generation's counters; never carry old-root events.
        if let Some(file) = &mut sink {
            let loss = {
                let mut q = log.queues.lock().expect("runtime log queues");
                if q.generation == config.generation && config.level.allows(q.loss.severity()) {
                    std::mem::take(&mut q.loss)
                } else {
                    Loss::default()
                }
            };
            if loss.lost() {
                let now = local_timestamp(
                    janus_core::time::wall_now(),
                    janus_core::time::system_zone(),
                );
                let mut detail = String::new();
                use std::fmt::Write as _;
                for level in [
                    Level::Error,
                    Level::Warn,
                    Level::Info,
                    Level::Debug,
                    Level::Trace,
                ] {
                    write!(
                        detail,
                        " queue_{}={} io_{}={}",
                        level.label().to_ascii_lowercase(),
                        loss.queue[level as usize],
                        level.label().to_ascii_lowercase(),
                        loss.io[level as usize]
                    )
                    .expect("string");
                }
                if file
                    .write(&format!(
                        "{}\t{}\tlog_dropped\t{}\n",
                        now,
                        loss.severity().label(),
                        detail.trim_start()
                    ))
                    .is_err()
                {
                    if let Ok(mut q) = log.queues.lock()
                        && q.generation == config.generation
                    {
                        q.loss.merge(loss);
                    }
                    set_status(log, config.generation, true);
                    sink = None;
                    retry = Some(Instant::now() + retry_delay);
                }
            }
        }
        if closing {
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

const CATALOG: &str = "diagnostics-v1";
const RUN_SLOTS: usize = 8;
const OWNER: &str = "owner";

// Marker identity and all log segment headers are bounded and exact. A lock
// distinguishes an active Janus process from a closed run. Foreign/linked
// content invalidates the entire slot and is never truncated or deleted.
fn slot_error() -> io::Error {
    io::Error::other("diagnostics catalog ownership or capacity unavailable")
}

fn open_plain(path: &Path, create: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x20000 | 0x800); // O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x100 | 0x4); // O_NOFOLLOW | O_NONBLOCK
    }
    if !create {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(slot_error());
        }
    }
    let file = options.open(path)?;
    verify_plain(&file)?;
    Ok(file)
}

fn verify_plain(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(slot_error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(slot_error());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        };
        if meta.file_attributes() & 0x400 != 0 {
            return Err(slot_error());
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: valid borrowed handle and initialized result storage.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        if info.nNumberOfLinks != 1 {
            return Err(slot_error());
        }
    }
    Ok(())
}

struct Segmented {
    _held: Vec<File>,
    _owner: File,
    root: PathBuf,
    slot: usize,
    marker: Vec<u8>,
    files: Vec<File>,
    index: usize,
    bytes: u64,
    limit: u64,
}

impl Segmented {
    fn open(root: &Path) -> io::Result<Self> {
        let catalog = root.join(CATALOG);
        let _guard = janus_services::guard_diagnostic_directory(&catalog)?;
        // Prefer unused slots. When full, recycle the oldest closed, plain,
        // fully validated slot. Marker mtime orders reuse but grants no trust.
        let mut candidates: Vec<_> = (0..RUN_SLOTS)
            .map(|slot| {
                let dir = catalog.join(format!("slot-{:02}", slot + 1));
                let modified = fs::symlink_metadata(dir.join(OWNER))
                    .ok()
                    .and_then(|m| m.modified().ok());
                (modified, slot, dir)
            })
            .collect();
        candidates.sort_by_key(|(modified, slot, _)| (*modified, *slot));
        for (_, slot, path) in candidates {
            if let Ok(output) = Self::open_slot(path, slot) {
                return Ok(output);
            }
        }
        Err(slot_error())
    }

    fn open_slot(root: PathBuf, slot: usize) -> io::Result<Self> {
        let fresh = match fs::create_dir(&root) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        let held = janus_services::guard_diagnostic_directory(&root)?;
        let mut owner = open_plain(&root.join(OWNER), fresh)?;
        owner.try_lock().map_err(io::Error::from)?;
        let prefix = format!("JANUS-DIAGNOSTICS-V1:{}:", slot + 1);
        let mut marker = Vec::new();
        if fresh {
            marker = format!(
                "{prefix}{}-{}\n",
                std::process::id(),
                janus_core::time::wall_now().as_nanosecond().max(0)
            )
            .into_bytes();
            owner.write_all(&marker)?;
            owner.sync_all()?;
        } else {
            if owner.metadata()?.len() > 128 {
                return Err(slot_error());
            }
            owner.read_to_end(&mut marker)?;
            let text = std::str::from_utf8(&marker).map_err(|_| slot_error())?;
            let nonce = text
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix('\n'))
                .ok_or_else(slot_error)?;
            let (pid, time) = nonce.split_once('-').ok_or_else(slot_error)?;
            if pid.is_empty()
                || time.is_empty()
                || !pid.bytes().all(|b| b.is_ascii_digit())
                || !time.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(slot_error());
            }
        }
        // Check *all* directory entries before any segment truncation.
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let name = entry.file_name();
            if name != OWNER && !(0..SEGMENTS).any(|i| name == format!("{:02}.log", i + 1).as_str())
            {
                return Err(slot_error());
            }
        }
        let mut files = Vec::with_capacity(SEGMENTS);
        for index in 0..SEGMENTS {
            let path = root.join(format!("{:02}.log", index + 1));
            match open_plain(&path, false) {
                Ok(mut file) => {
                    if fresh || file.metadata()?.len() > MAX_BYTES {
                        return Err(slot_error());
                    }
                    let mut header = vec![0; marker.len()];
                    file.read_exact(&mut header)?;
                    if header != marker {
                        return Err(slot_error());
                    }
                    files.push(Some(file));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => files.push(None),
                Err(e) => return Err(e),
            }
        }
        // Every existing segment has been proven to belong to this locked
        // slot. Keep its already-open, non-link handle; never unlink names.
        let mut opened = Vec::with_capacity(SEGMENTS);
        for (index, file) in files.into_iter().enumerate() {
            let mut file = match file {
                Some(file) => file,
                None => open_plain(&root.join(format!("{:02}.log", index + 1)), true)?,
            };
            verify_plain(&file)?;
            file.set_len(0)?;
            file.rewind()?;
            file.write_all(&marker)?;
            opened.push(file);
        }
        // Reuse refreshes mtime without changing the marker used by segments.
        verify_plain(&owner)?;
        owner.rewind()?;
        owner.write_all(&marker)?;
        owner.sync_all()?;
        Ok(Self {
            _held: held,
            _owner: owner,
            root,
            slot,
            marker: marker.clone(),
            files: opened,
            index: 0,
            bytes: marker.len() as u64,
            limit: MAX_BYTES,
        })
    }

    fn filename(&self) -> String {
        format!(
            "{CATALOG}/slot-{:02}/{:02}.log",
            self.slot + 1,
            self.index + 1
        )
    }

    fn write(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64;
        if self.marker.len() as u64 + len > self.limit {
            return Err(io::Error::other("diagnostic line exceeds segment limit"));
        }
        if self.bytes.saturating_add(len) > self.limit {
            self.index = (self.index + 1) % SEGMENTS;
            // Recheck directory guard before recycling a slot. Writes always
            // target owned handles, not newly resolved paths.
            let _guard = janus_services::guard_diagnostic_directory(&self.root)?;
            verify_plain(&self.files[self.index])?;
            self.files[self.index].set_len(0)?;
            self.files[self.index].rewind()?;
            self.files[self.index].write_all(&self.marker)?;
            self.bytes = self.marker.len() as u64;
        }
        self.files[self.index].write_all(line.as_bytes())?;
        self.bytes += len;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_temp() -> PathBuf {
        // On macOS /var may be a link; the fixture's trusted temp directory
        // can be resolved. Windows path policy deliberately rejects verbatim
        // prefixes (canonicalize would turn C:\ into \\?\C:\).
        #[cfg(unix)]
        return std::env::temp_dir().canonicalize().unwrap();
        #[cfg(not(unix))]
        return std::env::temp_dir();
    }
    fn log_text(root: &Path) -> String {
        fs::read_dir(root.join(CATALOG))
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|slot| fs::read_dir(slot.path()).into_iter().flatten().flatten())
            .filter(|entry| entry.path().extension().is_some_and(|x| x == "log"))
            .filter_map(|entry| fs::read_to_string(entry.path()).ok())
            .collect()
    }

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
            assert!(sessions.event(&error(id)).is_none());
            assert_eq!(
                fields(&mut sessions, disconnected(id)),
                (Level::Info, "session_closed", label)
            );
            assert!(sessions.event(&error(id)).is_none());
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
        assert!(sessions.event(&error(1)).is_none());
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
        assert_eq!(remaining, vec![(Level::Info, "session_closed", "tcp")]);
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
            log_text(folder)
        }

        let root = test_temp().join(format!(
            "janus-log-worker-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        let obstruction = root.join("blocked");
        fs::write(&obstruction, "leave this untouched").unwrap();
        let first = root.join("first");
        let second = root.join("second");

        let runtime = Arc::new(Runtime::new());
        let background = Arc::clone(&runtime);
        let handle = std::thread::spawn(move || worker(&background));

        set_config(&runtime, Some(obstruction.join("log")), Level::Info);
        wait_until(|| runtime.failed.load(Relaxed));
        set_config(&runtime, Some(first.clone()), Level::Info);
        wait_until(|| first.is_dir());
        enqueue(&runtime, Level::Info, "visible_first", Detail::Static("-"));
        enqueue(
            &runtime,
            Level::Info,
            "modbus_local_approval",
            Detail::ModbusApproval {
                ticket: 42,
                key: janus_services::SessionKey {
                    session_id: 7,
                    epoch: 3,
                },
                result: ModbusApproval::Submitted(9),
            },
        );
        wait_until(|| {
            text(&first).contains(
                "modbus_local_approval\tticket=42 session=7 epoch=3 phase=submitted request=9",
            )
        });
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
        runtime.wake.notify_all();
        handle.join().unwrap();
        assert!(!disabled.exists());
        assert_eq!(
            fs::read_to_string(&obstruction).unwrap(),
            "leave this untouched"
        );

        for folder in [first, second] {
            fs::remove_dir_all(folder).unwrap();
        }
        fs::remove_file(obstruction).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn missing_storage_reports_enabled_sink_failure_and_off_clears_it() {
        let runtime = Runtime::new();
        assert!(!runtime.failed.load(Relaxed));
        set_config(&runtime, None, Level::Info);
        assert!(runtime.failed.load(Relaxed));
        set_config(&runtime, None, Level::Error);
        assert!(runtime.failed.load(Relaxed));
        set_config(&runtime, None, Level::Off);
        assert!(!runtime.failed.load(Relaxed));
        set_config(&runtime, Some(PathBuf::from("not opened")), Level::Error);
        assert!(!runtime.failed.load(Relaxed)); // Worker will verify actual path.
    }

    #[test]
    fn panic_enqueue_never_waits_for_either_contended_lock() {
        let runtime = Runtime::new();
        set_config(&runtime, Some(PathBuf::from("not opened")), Level::Error);
        {
            let _locked = runtime.config.lock().unwrap();
            panic_enqueue(&runtime);
        }
        {
            let q = runtime.queues.lock().unwrap();
            panic_enqueue(&runtime);
            assert!(q.empty());
        }
        panic_enqueue(&runtime);
        let mut q = runtime.queues.lock().unwrap();
        assert_eq!(q.pop().unwrap().code, "application_panic");
        assert!(q.empty());
    }

    const E2E_ROOT_ENV: &str = "JANUS_TEST_DIAGNOSTIC_E2E_ROOT";

    #[test]
    fn real_udp_open_failure_reaches_production_sink_in_isolated_process() {
        let root = test_temp().join(format!(
            "janus-log-e2e-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .args([
                "--exact",
                "runtime_log::tests::diagnostic_udp_child",
                "--ignored",
                "--nocapture",
            ])
            .env(E2E_ROOT_ENV, &root)
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("isolated diagnostic child timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success());
        let text = log_text(&directory(root.clone()));
        assert!(text.contains("domain=udp operation=bind reason=conflict"));
        assert!(!text.contains("127.0.0.1"));
        // Parent independently confirms the child actually ran and produced a
        // single diagnostic, rather than silently selecting no tests.
        assert_eq!(text.matches("\tdiagnostic\t").count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "child process only; parent creates an isolated temporary root"]
    fn diagnostic_udp_child() {
        let Some(root) = std::env::var_os(E2E_ROOT_ENV).map(PathBuf::from) else {
            return;
        };
        assert_eq!(root.parent(), Some(test_temp().as_path()));
        assert!(
            root.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("janus-log-e2e-"))
        );
        let path = directory(root);
        let guard = start().expect("isolated production logger");
        assert!(janus_core::diagnostic::install_sink(diagnostic));
        configure(Some(path.clone()), Level::Trace);
        let occupied = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target = janus_services::NetworkTarget::Udp(janus_services::UdpConfig {
            bind: occupied.local_addr().unwrap(),
            peer: None,
            receive_from_peer_only: false,
        });
        let error = match target.open() {
            Err(error) => error,
            Ok(_) => panic!("occupied UDP bind succeeded"),
        };
        let incident =
            janus_core::diagnostic::incident_from_io(&error).expect("typed service failure");
        let id = incident.id.to_string();
        assert!(error.to_string().contains(&id));
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let text = log_text(&path);
            if text.contains(&format!(
                "id={id} domain=udp operation=bind reason=conflict"
            )) {
                assert_eq!(text.matches(&format!("id={id} ")).count(), 1);
                break;
            }
            assert!(Instant::now() < end, "real diagnostic did not reach file");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(guard);
    }

    #[test]
    fn queue_reserves_critical_capacity_and_saturates_counts() {
        let runtime = Runtime::new();
        set_config(&runtime, Some(PathBuf::from("not opened")), Level::Trace);
        for _ in 0..LOW_QUEUE_SIZE + 1 {
            enqueue(&runtime, Level::Info, "low", Detail::Static("-"));
        }
        for _ in 0..HIGH_QUEUE_SIZE + 1 {
            enqueue(&runtime, Level::Error, "high", Detail::Static("-"));
        }
        let mut q = runtime.queues.lock().unwrap();
        assert_eq!(q.low.len(), LOW_QUEUE_SIZE);
        assert_eq!(q.high.len(), HIGH_QUEUE_SIZE);
        assert_eq!(q.loss.queue[Level::Info as usize], 1);
        assert_eq!(q.loss.queue[Level::Error as usize], 1);
        assert_eq!(q.pop().unwrap().code, "high");
        drop(q);
        set_config(
            &runtime,
            Some(PathBuf::from("different generation")),
            Level::Off,
        );
        let q = runtime.queues.lock().unwrap();
        assert!(q.high.is_empty() && q.low.is_empty());
        assert_eq!(q.loss, Loss::default());
    }

    #[test]
    fn failed_sink_counts_losses_then_flushes_on_idle_without_new_event() {
        let root = test_temp().join(format!(
            "janus-log-loss-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        let blocked = root.join("blocked");
        fs::write(&blocked, b"obstruction").unwrap();
        let path = blocked.join("logs");
        let runtime = Arc::new(Runtime::new());
        set_config(&runtime, Some(path.clone()), Level::Error);
        let bg = Arc::clone(&runtime);
        let worker = std::thread::spawn(move || worker_with_retry(&bg, Duration::from_millis(30)));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !runtime.failed.load(Relaxed) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        enqueue(&runtime, Level::Error, "lost_error", Detail::Static("-"));
        while runtime.queues.lock().unwrap().loss.io[Level::Error as usize] == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        fs::remove_file(&blocked).unwrap();
        fs::create_dir(&blocked).unwrap();
        // No more events: recovery writes a durable summary on the worker's idle wake.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let text = log_text(&path);
            let found = text.contains("Error\tlog_dropped") && text.contains("io_error=1");
            if found {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        runtime.closing.store(true, Relaxed);
        runtime.wake.notify_all();
        worker.join().unwrap();
        assert!(!runtime.failed.load(Relaxed));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rtt_vendor_trace_is_persisted_with_correlated_safe_fields() {
        use janus_core::diagnostic::{
            Domain, DriverDiagnostic, DriverStatus, Incident, Operation, ProbeKind, Reason,
            Severity,
        };
        use janus_services::rtt::{VendorReport, VendorStage};
        let root = test_temp().join(format!(
            "janus-log-rtt-vendor-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        let runtime = Arc::new(Runtime::new());
        set_config(&runtime, Some(root.clone()), Level::Info);
        let bg = Arc::clone(&runtime);
        let handle = std::thread::spawn(move || worker(&bg));
        let incident = Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::DriverIncompatible,
            Severity::Error,
        )
        .with_probe(ProbeKind::JLink)
        .with_driver(DriverDiagnostic {
            status: DriverStatus::Incompatible,
            problem: Some(0),
            node_status: Some(8),
        });
        for (stage, success, detail, source) in [
            (VendorStage::Fallback, true, 0, Some(incident)),
            (VendorStage::Discover, true, 2, None),
            (VendorStage::Phase(8), true, 0, None),
            (VendorStage::Address, true, 0x20000100, None),
            (VendorStage::Channels, true, (3 << 16) | 2, None),
            (VendorStage::Close, false, 0, None),
        ] {
            let report = VendorReport {
                id: incident.id,
                stage,
                success,
                elapsed_ms: 17,
                version: 98000,
                detail,
                source,
            };
            enqueue(
                &runtime,
                if success { Level::Info } else { Level::Warn },
                "rtt_vendor",
                Detail::RttVendor(report),
            );
        }
        runtime.closing.store(true, Relaxed);
        runtime.wake.notify_all();
        handle.join().unwrap();
        let text = log_text(&root);
        assert!(text.contains(&format!(
            "id={} backend={} stage=fallback",
            incident.id,
            if cfg!(target_os = "linux") {
                "segger_so"
            } else if cfg!(target_os = "macos") {
                "segger_dylib"
            } else {
                "segger_dll"
            }
        )));
        assert!(text.contains("reason=driver_incompatible"));
        assert!(text.contains("stage=verify_firmware result=ok"));
        assert!(text.contains("source=registry_official"));
        assert!(text.contains("rtt_address=0x20000100"));
        assert!(text.contains("up_count=3 down_count=2"));
        assert!(text.contains("stage=close result=failed"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rtt_diagnostic_has_actual_safe_id_fields_on_disk_and_recent() {
        use janus_core::diagnostic::{
            Domain, DriverDiagnostic, DriverStatus, Incident, Operation, ProbeKind, Reason,
            Severity,
        };
        let root = test_temp().join(format!(
            "janus-log-incident-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        let runtime = Arc::new(Runtime::new());
        set_config(&runtime, Some(root.clone()), Level::Error);
        let bg = Arc::clone(&runtime);
        let handle = std::thread::spawn(move || worker(&bg));
        let secret = io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SECRET_MARKER_TEST token host path\nsecond-line",
        );
        let incident = Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::UsbCommunication,
            Severity::Error,
        )
        .with_io(secret.kind(), Some(5))
        .with_probe(ProbeKind::JLink)
        .with_driver(DriverDiagnostic {
            status: DriverStatus::Missing,
            problem: Some(28),
            node_status: Some(0x400),
        });
        enqueue(
            &runtime,
            Level::Error,
            "diagnostic",
            Detail::Diagnostic(incident),
        );
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let r = runtime.recent.lock().unwrap();
            if r.lines
                .iter()
                .any(|line| line.contains(&incident.id.to_string()))
            {
                break;
            }
            drop(r);
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        runtime.closing.store(true, Relaxed);
        runtime.wake.notify_all();
        handle.join().unwrap();
        let text = log_text(&root);
        let expected = format!(
            "Error\tdiagnostic\tid={} domain=rtt operation=probe_open reason=usb_communication io_kind=PermissionDenied os_code=5 probe=jlink driver=missing pnp_problem=28 pnp_status=0x00000400",
            incident.id
        );
        assert!(text.contains(&expected));
        assert!(!text.contains("SECRET_MARKER_TEST"));
        assert!(!text.contains("second-line"));
        let recent = runtime.recent.lock().unwrap();
        assert!(recent.filename.starts_with("diagnostics-v1/slot-"));
        assert!(
            recent
                .lines
                .iter()
                .all(|line| !line.contains("os_code") && !line.contains("driver=missing"))
        );
        drop(recent);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_reuses_only_closed_owned_slots_and_preserves_foreign_files() {
        let root = test_temp().join(format!(
            "janus-log-catalog-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("older.log"), b"old log untouched").unwrap();
        let mut runs = Vec::new();
        for _ in 0..RUN_SLOTS {
            let mut run = Segmented::open(&root).unwrap();
            run.write("test run\n").unwrap();
            runs.push(run);
        }
        assert!(Segmented::open(&root).is_err(), "all slots locked");
        let first = runs.swap_remove(0);
        let first_root = first.root.clone();
        drop(first);
        let foreign = first_root.join("foreign.txt");
        fs::write(&foreign, b"do not touch").unwrap();
        assert!(
            Segmented::open(&root).is_err(),
            "foreign content must block reclaim"
        );
        let second = runs.pop().unwrap();
        let second_slot = second.slot;
        drop(second);
        let recycled = Segmented::open(&root).unwrap();
        assert_eq!(recycled.slot, second_slot);
        assert_eq!(fs::read(&foreign).unwrap(), b"do not touch");
        assert_eq!(
            fs::read(root.join("older.log")).unwrap(),
            b"old log untouched"
        );
        assert_eq!(fs::read_dir(root.join(CATALOG)).unwrap().count(), RUN_SLOTS);
        drop(recycled);
        drop(runs);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn catalog_refuses_linked_root_and_linked_segment() {
        use std::os::unix::fs::symlink;
        let root = test_temp().join(format!(
            "janus-log-link-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        fs::create_dir(&root).unwrap();
        let external = root.join("external");
        fs::create_dir(&external).unwrap();
        let linked = root.join("linked");
        symlink(&external, &linked).unwrap();
        assert!(Segmented::open(&linked).is_err());
        assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
        let run = Segmented::open(&root.join("logs")).unwrap();
        let slot = run.root.clone();
        let marker = run.marker.clone();
        let index = run.slot;
        drop(run);
        let foreign = external.join("foreign.log");
        fs::write(&foreign, &marker).unwrap();
        let replaced = slot.join("01.log");
        fs::remove_file(&replaced).unwrap();
        symlink(&foreign, &replaced).unwrap();
        assert!(Segmented::open_slot(slot, index).is_err());
        assert_eq!(fs::read(&foreign).unwrap(), marker);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn segmented_files_rotate_only_this_writers_slots() {
        let root = test_temp().join(format!(
            "janus-runlog-{}-{}",
            std::process::id(),
            janus_core::time::wall_now().as_nanosecond()
        ));
        {
            let mut output = Segmented::open(&root).unwrap();
            let unrelated = root.join("older.log");
            fs::write(&unrelated, "leave this untouched").unwrap();
            output.limit = output.marker.len() as u64 + 8;
            for i in 0..9 {
                output.write(&format!("line-{i}\n")).unwrap();
            }
            assert_eq!(output.files.len(), SEGMENTS);
            drop(output);
            assert_eq!(
                fs::read_to_string(unrelated).unwrap(),
                "leave this untouched"
            );
            assert!(log_text(&root).contains("line-8\n"));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
