//! Windows-only explicitly enabled adapter for a locally paired chart.
//! Its UI, proof and confirmation run off the MCP stdio request loop.
use super::{Era, ok, tool_error, windows_prompt};
use janus_core::mcp_bridge::{
    ChartRoster, ChartState, ChartStatistics, ChartTransport, FactoryOfflineStatus, FactoryPhase,
    GrantRoster, Refusal, ReplyBody, Request, RequestBody, UartCaptureStatus, UartOpenStatus,
    UartRehearsalStatus,
    pairing::Client,
    windows::{PipeLiveness, connect_candidate},
};
use serde_json::{Map, Value, json};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    future::Future,
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::Notify;
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetFileInformationByHandle,
    },
};

const ADAPTER_NAME: &str = "janus-mcp.exe";
const DESKTOP_NAME: &str = "janus-ui.exe";
const INVITATION_TIME: Duration = Duration::from_secs(60);
const APPROVAL_TIME: Duration = Duration::from_secs(10);
const CALL_TIME: Duration = Duration::from_secs(12);

enum Name {
    Summary,
    Pause,
    Statistics,
    FactoryOpen,
    FactoryRun,
    FactoryReport,
    FactoryCancel,
    CaptureStart,
    CaptureStatus,
    CaptureStop,
    GhRpcRequestLinkStatus,
    UartRequestClose,
    RehearsalStart,
    RehearsalStatus,
    RehearsalStop,
    UartRequestOpen,
    UartOpenStatus,
}

impl Name {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "chart_summary" => Some(Self::Summary),
            "chart_pause" => Some(Self::Pause),
            "chart_statistics" => Some(Self::Statistics),
            "factory_offline_open" => Some(Self::FactoryOpen),
            "factory_offline_run" => Some(Self::FactoryRun),
            "factory_offline_report" => Some(Self::FactoryReport),
            "factory_offline_cancel" => Some(Self::FactoryCancel),
            "uart_capture_start" => Some(Self::CaptureStart),
            "uart_capture_status" => Some(Self::CaptureStatus),
            "uart_capture_stop" => Some(Self::CaptureStop),
            "gh_rpc_request_link_status" => Some(Self::GhRpcRequestLinkStatus),
            "uart_request_close" => Some(Self::UartRequestClose),
            "uart_rehearsal_start" => Some(Self::RehearsalStart),
            "uart_rehearsal_status" => Some(Self::RehearsalStatus),
            "uart_rehearsal_stop" => Some(Self::RehearsalStop),
            "uart_request_open" => Some(Self::UartRequestOpen),
            "uart_open_status" => Some(Self::UartOpenStatus),
            _ => None,
        }
    }

    fn tools(scope: Scope) -> Value {
        if scope == Scope::Closed {
            return Value::Array(Vec::new());
        }
        if scope == Scope::Active(GrantRoster::UartDraftOpen) {
            return Value::Array([
                ("uart_request_open", "Request local approval for a single attempt to open the locally selected UART draft. Success only acknowledges scheduling.", false),
                ("uart_open_status", "Read the current phase of the granted UART open attempt.", true),
            ].into_iter().map(|(name, description, read_only)| json!({
                "name":name,"description":description,
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false}
            })).collect());
        }
        if scope == Scope::Active(GrantRoster::UartWaitOnlyRehearsal) {
            return Value::Array([
                ("uart_rehearsal_start", "Request local approval for one 20-second wait-only rehearsal; no data is sent or read.", false),
                ("uart_rehearsal_status", "Read the granted wait-only rehearsal's current status.", true),
                ("uart_rehearsal_stop", "Request local approval to stop only the granted wait-only rehearsal.", false),
            ].into_iter().map(|(name, description, read_only)| json!({
                "name":name,"description":description,
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":false}
            })).collect());
        }
        if scope == Scope::Active(GrantRoster::UartIdleClose) {
            return json!([{
                "name":"uart_request_close",
                "description":"Request local approval to queue closing the granted idle UART. A queued request does not mean the connection has closed.",
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false,"openWorldHint":false}
            }]);
        }
        if scope == Scope::Active(GrantRoster::GhRpcLinkStatus) {
            return json!([{
                "name":"gh_rpc_request_link_status",
                "description":"Request local approval to queue the fixed GH-RPC LinkStatus query; no device reply is returned.",
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false}
            }]);
        }
        if scope == Scope::Active(GrantRoster::UartCapture) {
            return Value::Array([
                ("uart_capture_start", "Request local approval to begin the granted UART capture.", false),
                ("uart_capture_status", "Read only the granted UART capture's current status.", true),
                ("uart_capture_stop", "Request local approval to stop the granted UART capture.", false),
            ].into_iter().map(|(name, description, read_only)| json!({
                "name":name,"description":description,
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":false}
            })).collect());
        }
        if scope == Scope::Active(GrantRoster::FactoryOffline) {
            return Value::Array([
                ("factory_offline_open", "Open the granted bundled offline rehearsal without starting it.", false),
                ("factory_offline_run", "Request local approval to run the bundled offline rehearsal once.", false),
                ("factory_offline_report", "Read coarse counters and outcome for the granted offline rehearsal.", true),
                ("factory_offline_cancel", "Cancel and clean up only this granted offline rehearsal.", false),
            ].into_iter().map(|(name, description, read_only)| json!({
                "name":name,"description":description,
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":false}
            })).collect());
        }
        let mut tools = vec![
            json!({
                "name":"chart_summary", "description":"Read the locally paired Janus chart summary.",
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":true,"openWorldHint":false}
            }),
            json!({
                "name":"chart_pause", "description":"Request local approval to pause the paired Janus chart display.",
                "inputSchema":{"type":"object","properties":{"expectedRevision":{"type":"integer","minimum":0,"maximum":u64::MAX}},"required":["expectedRevision"],"additionalProperties":false},
                "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false}
            }),
        ];
        if matches!(scope, Scope::Active(roster) if roster.has_statistics()) {
            tools.push(json!({
                "name":"chart_statistics",
                "description":"Read one locally approved frozen aggregate; no raw samples or identifiers.",
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                "annotations":{"readOnlyHint":true,"openWorldHint":false}
            }));
        }
        Value::Array(tools)
    }

    fn input(self, args: &Map<String, Value>) -> Option<RequestBody> {
        match self {
            Self::Summary if args.is_empty() => Some(RequestBody::ChartSummary),
            Self::Statistics if args.is_empty() => Some(RequestBody::ChartStatistics),
            Self::FactoryOpen if args.is_empty() => Some(RequestBody::FactoryOfflineOpen),
            Self::FactoryRun if args.is_empty() => Some(RequestBody::FactoryOfflineRun),
            Self::FactoryReport if args.is_empty() => Some(RequestBody::FactoryOfflineReport),
            Self::FactoryCancel if args.is_empty() => Some(RequestBody::FactoryOfflineCancel),
            Self::CaptureStart if args.is_empty() => Some(RequestBody::UartCaptureStart),
            Self::CaptureStatus if args.is_empty() => Some(RequestBody::UartCaptureStatus),
            Self::CaptureStop if args.is_empty() => Some(RequestBody::UartCaptureStop),
            Self::UartRequestClose if args.is_empty() => Some(RequestBody::UartRequestClose),
            Self::RehearsalStart if args.is_empty() => Some(RequestBody::UartRehearsalStart),
            Self::RehearsalStatus if args.is_empty() => Some(RequestBody::UartRehearsalStatus),
            Self::RehearsalStop if args.is_empty() => Some(RequestBody::UartRehearsalStop),
            Self::UartRequestOpen if args.is_empty() => Some(RequestBody::UartRequestOpen),
            Self::UartOpenStatus if args.is_empty() => Some(RequestBody::UartOpenStatus),
            Self::GhRpcRequestLinkStatus if args.is_empty() => {
                Some(RequestBody::GhRpcRequestLinkStatus)
            }
            Self::Pause if args.len() == 1 => Some(RequestBody::ChartPause {
                expected_revision: args.get("expectedRevision")?.as_u64()?,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Preview,
    Active(GrantRoster),
    Closed,
}
impl Scope {
    fn allows(self, body: RequestBody) -> bool {
        match self {
            Self::Preview => GrantRoster::Chart(ChartRoster::with_statistics(false)).allows(body),
            Self::Active(roster) => roster.allows(body),
            Self::Closed => false,
        }
    }
}

pub(super) fn tools(scope: Scope) -> Value {
    Name::tools(scope)
}

pub(super) fn request(name: &str, args: &Map<String, Value>, scope: Scope) -> Option<RequestBody> {
    let request = Name::parse(name)?.input(args)?;
    // A previously negotiated but closed session keeps typed notPaired
    // failures for known tools without listing or dispatching any of them.
    (scope == Scope::Closed || scope.allows(request)).then_some(request)
}

#[derive(Clone, Copy)]
pub enum Unavailable {
    NotPaired,
    Busy,
    AttemptUsed,
}

impl Unavailable {
    pub fn response(self) -> Value {
        match self {
            Self::NotPaired => {
                tool_error("notPaired", "Use the local Janus pairing windows.").response
            }
            Self::Busy => tool_error("busy", "Another local Janus request is pending.").response,
            Self::AttemptUsed => {
                tool_error(
                    "attemptUsed",
                    "Use a fresh local Janus grant for another attempt.",
                )
                .response
            }
        }
    }
}

fn chart(state: ChartState) -> Value {
    let transport = match state.transport {
        ChartTransport::Uart => "uart",
        ChartTransport::Ble => "ble",
        ChartTransport::Tcp => "tcp",
    };
    let data = json!({"transport":transport,"paused":state.paused,"revision":state.revision});
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn frozen_statistics(stats: ChartStatistics) -> Value {
    let data = json!({
        "count":stats.count(),"min":stats.min(),"max":stats.max(),
        "mean":stats.mean(),"diff":stats.diff()
    });
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn factory(status: FactoryOfflineStatus) -> Value {
    let phase = match status.phase() {
        FactoryPhase::NotOpen => "notOpen",
        FactoryPhase::Ready => "ready",
        FactoryPhase::Running => "running",
        FactoryPhase::AwaitingEnvironment => "awaitingEnvironment",
        FactoryPhase::Pass => "pass",
        FactoryPhase::Fail => "fail",
        FactoryPhase::Error => "error",
        FactoryPhase::Cancelled => "cancelled",
    };
    let data = json!({"synthetic":true, "phase":phase,
        "total":status.total(),"completed":status.completed(),"passed":status.passed(),
        "failed":status.failed(),"errors":status.errors(),"cleanupComplete":status.cleanup_complete()
    });
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn capture(state: UartCaptureStatus) -> Value {
    let status = match state {
        UartCaptureStatus::Idle => "idle",
        UartCaptureStatus::Starting => "starting",
        UartCaptureStatus::Active => "active",
        UartCaptureStatus::Draining => "draining",
        UartCaptureStatus::Finished => "finished",
        UartCaptureStatus::Failed => "failed",
    };
    let data = json!({"status": status});
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn rehearsal(state: UartRehearsalStatus) -> Value {
    let status = match state {
        UartRehearsalStatus::Idle => "idle",
        UartRehearsalStatus::Running => "running",
        UartRehearsalStatus::Paused => "paused",
        UartRehearsalStatus::Stopping => "stopping",
        UartRehearsalStatus::Completed => "completed",
        UartRehearsalStatus::Stopped => "stopped",
        UartRehearsalStatus::Failed => "failed",
    };
    let data = json!({"status": status});
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn open_status(status: &str) -> Value {
    let data = json!({"status": status});
    json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
}

fn output(body: ReplyBody) -> Value {
    match body {
        ReplyBody::ChartSummary(state) | ReplyBody::ChartPaused(state) => chart(state),
        ReplyBody::ChartStatistics(stats) => frozen_statistics(stats),
        ReplyBody::FactoryOffline(stats) => factory(stats),
        ReplyBody::UartCapture(state) => capture(state),
        ReplyBody::UartRehearsal(state) => rehearsal(state),
        ReplyBody::OpenRequested => open_status("openRequested"),
        ReplyBody::UartOpen(state) => open_status(match state {
            UartOpenStatus::Idle => "idle",
            UartOpenStatus::Opening => "opening",
            UartOpenStatus::Opened => "opened",
            UartOpenStatus::Failed => "failed",
            UartOpenStatus::Cancelled => "cancelled",
            UartOpenStatus::TimedOut => "timedOut",
        }),
        ReplyBody::CloseRequested => {
            let data = json!({"status": "closeRequested"});
            json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
        }
        ReplyBody::GhRpcLinkStatusQueued => {
            let data = json!({"status": "queued"});
            json!({"isError":false,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})
        }
        ReplyBody::Refused(reason) => {
            match reason {
                Refusal::Unauthorized => {
                    tool_error("unauthorized", "Janus did not authorize this operation.")
                }
                Refusal::Stale => tool_error("stale", "The authorized Janus state changed."),
                Refusal::Cancelled => {
                    tool_error("cancelled", "Janus did not approve this request.")
                }
                Refusal::Busy => tool_error("busy", "Another local Janus request is pending."),
            }
            .response
        }
    }
}

struct Job {
    request: RequestBody,
    id: Value,
    era: Era,
    cancel: Arc<Notify>,
}

struct Active {
    id: Value,
    cancel: Arc<Notify>,
}

async fn cancellable<T>(signal: &Notify, future: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        _ = signal.notified() => None,
        answer = future => Some(answer),
    }
}

pub(super) enum Prompt {
    Native,
    #[cfg(test)]
    Owned(Option<File>),
}
impl Prompt {
    fn invitation(&mut self, deadline: Instant) -> Option<[u8; 32]> {
        match self {
            Self::Native => windows_prompt::invitation(deadline),
            #[cfg(test)]
            Self::Owned(pipe) => {
                use std::io::Read as _;
                let mut pipe = pipe.take()?;
                let mut invitation = [0; 32];
                pipe.read_exact(&mut invitation).ok()?;
                (Instant::now() < deadline).then_some(invitation)
            }
        }
    }
    fn confirm(&self, deadline: Instant) -> bool {
        match self {
            Self::Native => windows_prompt::confirm(deadline),
            #[cfg(test)]
            Self::Owned(_) => Instant::now() < deadline,
        }
    }
}

pub struct Live {
    sender: SyncSender<Job>,
    ready: Arc<AtomicBool>,
    scope: Arc<Mutex<Option<(GrantRoster, PipeLiveness)>>>,
    active: Arc<Mutex<Option<Active>>>,
    closed: Arc<AtomicBool>,
    open_admitted: AtomicBool,
}

impl Live {
    pub(super) fn start(
        mut prompt: Prompt,
        mut emit: impl FnMut(Value) -> io::Result<()> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(1);
        let ready = Arc::new(AtomicBool::new(false));
        let scope = Arc::new(Mutex::new(None));
        let active = Arc::new(Mutex::new(None::<Active>));
        let closed = Arc::new(AtomicBool::new(false));
        let worker_closed = Arc::clone(&closed);
        let worker_ready = Arc::clone(&ready);
        let worker_scope = Arc::clone(&scope);
        let worker_active = Arc::clone(&active);
        // No output from setup or native dialogs. A failure is simply unpaired.
        let _ = thread::Builder::new()
            .name("janus-mcp-live".into())
            .spawn(move || {
                let mut run = || -> Option<()> {
                    let desktop = expected_desktop().ok()?;
                    let deadline = Instant::now() + INVITATION_TIME;
                    let invite = prompt.invitation(deadline)?;
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .ok()?;
                    let mut client = Client::from_direct_invitation(invite, Instant::now()).ok()?;
                    let pending = runtime
                        .block_on(async {
                            connect_candidate(&mut client, deadline)
                                .await?
                                .prove(client, deadline)
                                .await
                        })
                        .ok()?;
                    let mut pending = pending;
                    let observed = pending.peer_image_path().ok()?;
                    desktop.check(&observed).ok()?;
                    let confirm = deadline.min(Instant::now() + APPROVAL_TIME);
                    if !prompt.confirm(confirm) {
                        return None;
                    }
                    desktop.check(&pending.peer_image_path().ok()?).ok()?;
                    let mut channel = runtime.block_on(pending.confirm_locally(confirm)).ok()?;
                    if worker_closed.load(Ordering::Acquire) {
                        return None;
                    }
                    // A mismatched older preview never supplies a v2 roster.
                    // Fail closed rather than enabling an implicit capability.
                    let roster = runtime
                        .block_on(channel.receive_roster(Instant::now() + Duration::from_secs(5)))
                        .ok()?;
                    *worker_scope.lock().ok()? = Some((roster, channel.liveness_guard().ok()?));
                    worker_ready.store(true, Ordering::Release);
                    let mut sequence = 0u32;
                    while let Ok(job) = receiver.recv() {
                        if worker_closed.load(Ordering::Acquire) {
                            break;
                        }
                        let Some(id) = sequence.checked_add(1) else {
                            break;
                        };
                        sequence = id;
                        let response = runtime.block_on(cancellable(
                            &job.cancel,
                            channel.round_trip(
                                Request {
                                    id,
                                    body: job.request,
                                },
                                Instant::now() + CALL_TIME,
                            ),
                        ));
                        // Retire this exact in-flight ID before writing any completed response.
                        // A cancellation accepted under this lock must suppress the reply.
                        let Ok(mut pending) = worker_active.lock() else {
                            break;
                        };
                        pending.take();
                        if worker_closed.load(Ordering::Acquire)
                            || !worker_ready.load(Ordering::Acquire)
                            || response.is_none()
                        {
                            break;
                        }
                        let (result, terminal) = match response.unwrap() {
                            Ok(body) => {
                                let terminal = roster.is_uart_idle_close();
                                if terminal {
                                    // Correlation and type are already validated. Retire
                                    // publication under the active-job lock, but keep
                                    // this channel until the final stdout reply is sent.
                                    worker_ready.store(false, Ordering::Release);
                                }
                                (output(body), terminal)
                            }
                            Err(_) => {
                                worker_ready.store(false, Ordering::Release);
                                (
                                    tool_error("connectionLost", "No confirmed reply from Janus.")
                                        .response,
                                    true,
                                )
                            }
                        };
                        drop(pending);
                        let sent = emit(ok(job.id, result, job.era));
                        if terminal || sent.is_err() {
                            break;
                        }
                    }
                    Some(())
                };
                let _ = run();
                worker_ready.store(false, Ordering::Release);
                if let Ok(mut pending) = worker_active.lock() {
                    pending.take();
                }
            });
        Self {
            sender,
            ready,
            scope,
            active,
            closed,
            open_admitted: AtomicBool::new(false),
        }
    }

    pub(super) fn scope(&self) -> Scope {
        let Ok(scope) = self.scope.lock() else {
            return Scope::Closed;
        };
        match scope.as_ref() {
            None if !self.closed.load(Ordering::Acquire) => Scope::Preview,
            Some((roster, pipe))
                if self.ready.load(Ordering::Acquire)
                    && !self.closed.load(Ordering::Acquire)
                    && pipe.check().is_ok() =>
            {
                Scope::Active(*roster)
            }
            _ => Scope::Closed,
        }
    }

    fn consume_open_admission(&self, request: RequestBody) -> Result<(), Unavailable> {
        if request == RequestBody::UartRequestOpen
            && self.open_admitted.swap(true, Ordering::AcqRel)
        {
            return Err(Unavailable::AttemptUsed);
        }
        Ok(())
    }

    pub fn enqueue(&self, request: RequestBody, id: Value, era: Era) -> Result<(), Unavailable> {
        let mut active = self.active.lock().map_err(|_| Unavailable::NotPaired)?;
        if self.closed.load(Ordering::Acquire) || !self.ready.load(Ordering::Acquire) {
            return Err(Unavailable::NotPaired);
        }
        if !self.scope().allows(request) {
            return Err(Unavailable::NotPaired);
        }
        if active.is_some() {
            return Err(Unavailable::Busy);
        }
        self.consume_open_admission(request)?;
        let cancel = Arc::new(Notify::new());
        *active = Some(Active {
            id: id.clone(),
            cancel: Arc::clone(&cancel),
        });
        if self
            .sender
            .try_send(Job {
                request,
                id,
                era,
                cancel,
            })
            .is_err()
        {
            active.take();
            return Err(Unavailable::NotPaired);
        }
        Ok(())
    }

    /// Matching pending cancellation retires the complete relay. A cancellation
    /// arriving after retirement cannot undo an action already committed in Janus.
    pub fn cancel(&self, id: &Value) {
        self.cancel_matching(Some(id));
    }

    fn cancel_matching(&self, id: Option<&Value>) {
        if let Ok(active) = self.active.lock()
            && let Some(active) = active.as_ref()
            && id.is_none_or(|id| *id == active.id)
        {
            self.ready.store(false, Ordering::Release);
            active.cancel.notify_one();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.ready.store(false, Ordering::Release);
        self.cancel_matching(None);
    }
}

fn not_trusted() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Unverified Janus installation",
    )
}

fn require_normal_components(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().starts_with(b"\\\\") {
        return Err(not_trusted());
    }
    for prefix in path.ancestors() {
        if prefix.parent().is_none() {
            continue;
        }
        let info = prefix.symlink_metadata()?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(not_trusted());
        }
    }
    Ok(())
}

struct Desktop {
    raw: PathBuf,
    canonical: PathBuf,
    hold: File,
}

impl Desktop {
    fn check(&self, path: &Path) -> io::Result<()> {
        require_normal_components(path)?;
        // Require a matching path and continue holding the exact opened sibling
        // without write/delete sharing throughout pairing and all operations.
        if path.canonicalize()? != self.canonical || self.raw.canonicalize()? != self.canonical {
            return Err(not_trusted());
        }
        let observed = open_image(path)?;
        if file_identity(&observed)? != file_identity(&self.hold)? {
            return Err(not_trusted());
        }
        Ok(())
    }
}

fn file_identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the borrowed file handle and writable result remain alive.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|_| not_trusted())?;
    if info.nFileIndexHigh == 0 && info.nFileIndexLow == 0 {
        return Err(not_trusted());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn open_image(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(not_trusted());
    }
    Ok(file)
}

fn expected_desktop() -> io::Result<Desktop> {
    let adapter = std::env::current_exe()?;
    require_normal_components(&adapter)?;
    if adapter.file_name() != Some(OsStr::new(ADAPTER_NAME)) {
        return Err(not_trusted());
    }
    let raw = adapter.with_file_name(DESKTOP_NAME);
    require_normal_components(&raw)?;
    let hold = open_image(&raw)?;
    let canonical = raw.canonicalize()?;
    Ok(Desktop {
        raw,
        canonical,
        hold,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn waiting() -> (Live, mpsc::Receiver<Job>) {
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Live {
                sender,
                ready: Arc::new(AtomicBool::new(true)),
                scope: Arc::new(Mutex::new(None)),
                active: Arc::new(Mutex::new(None)),
                closed: Arc::new(AtomicBool::new(false)),
                open_admitted: AtomicBool::new(false),
            },
            receiver,
        )
    }

    fn time_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn wrong_identifier_keeps_one_request_live_exact_cancel_retires_it() {
        let (live, receiver) = waiting();
        assert!(
            live.enqueue(
                RequestBody::ChartPause {
                    expected_revision: 7
                },
                json!(11),
                Era::Modern
            )
            .is_ok()
        );
        let job = receiver.recv().unwrap();
        live.cancel(&json!("11"));
        live.cancel(&json!(12));
        assert!(matches!(
            live.enqueue(RequestBody::ChartSummary, json!(12), Era::Modern),
            Err(Unavailable::Busy)
        ));
        let runtime = time_runtime();
        assert_eq!(
            runtime.block_on(cancellable(&job.cancel, std::future::ready(7))),
            Some(7)
        );
        live.cancel(&json!(11));
        assert!(matches!(
            live.enqueue(RequestBody::ChartSummary, json!(12), Era::Modern),
            Err(Unavailable::NotPaired)
        ));

        struct MarkDrop(Arc<AtomicBool>);
        impl Drop for MarkDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let marker = MarkDrop(dropped.clone());
        assert_eq!(
            runtime.block_on(cancellable(&job.cancel, async move {
                let _owner = marker;
                7
            })),
            None
        );
        assert!(dropped.load(Ordering::Acquire));
    }

    #[test]
    fn stdin_eof_style_drop_signals_active_job_and_closes_admission() {
        let (live, receiver) = waiting();
        assert!(
            live.enqueue(RequestBody::ChartSummary, json!(3), Era::Modern)
                .is_ok()
        );
        let job = receiver.recv().unwrap();
        assert!(live.ready.load(Ordering::Acquire));
        let ready = live.ready.clone();
        drop(live);
        assert!(!ready.load(Ordering::Acquire));
        assert_eq!(
            time_runtime().block_on(cancellable(&job.cancel, std::future::ready(7))),
            None
        );
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
    #[test]
    fn frozen_stats_need_negotiated_schema_and_no_client_selector() {
        let ids = |scope| {
            tools(scope)
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Scope::Preview), ["chart_summary", "chart_pause"]);
        assert_eq!(
            ids(Scope::Active(ChartRoster::with_statistics(true).into())),
            ["chart_summary", "chart_pause", "chart_statistics"]
        );
        assert!(request("chart_statistics", &Map::new(), Scope::Preview).is_none());
        assert_eq!(
            request(
                "chart_statistics",
                &Map::new(),
                Scope::Active(ChartRoster::with_statistics(true).into())
            ),
            Some(RequestBody::ChartStatistics)
        );
        let arbitrary = json!({"trace":0,"range":[0, 1]});
        assert!(
            request(
                "chart_statistics",
                arbitrary.as_object().unwrap(),
                Scope::Active(ChartRoster::with_statistics(true).into())
            )
            .is_none()
        );
        let stats = ChartStatistics::from_aggregates(5, 1.0, 5.0, 3.0).unwrap();
        assert_eq!(
            frozen_statistics(stats)["structuredContent"],
            json!({"count":5,"min":1.0,"max":5.0,"mean":3.0,"diff":4.0})
        );
    }
    #[test]
    fn factory_schema_and_report_are_exclusive_coarse_and_parameterless() {
        let scope = Scope::Active(GrantRoster::FactoryOffline);
        let names: Vec<_> = tools(scope)
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "factory_offline_open",
                "factory_offline_run",
                "factory_offline_report",
                "factory_offline_cancel"
            ]
        );
        assert_eq!(
            request("factory_offline_run", &Map::new(), scope),
            Some(RequestBody::FactoryOfflineRun)
        );
        assert!(request("factory_offline_run", &Map::new(), Scope::Preview).is_none());
        assert!(
            request(
                "factory_offline_run",
                &Map::new(),
                Scope::Active(ChartRoster::with_statistics(true).into())
            )
            .is_none()
        );
        assert!(request("chart_summary", &Map::new(), scope).is_none());
        assert!(
            request(
                "factory_offline_run",
                json!({"target":"COM9"}).as_object().unwrap(),
                scope
            )
            .is_none()
        );
        assert!(request("factory_environment_confirm", &Map::new(), scope).is_none());
        let report = FactoryOfflineStatus::new(FactoryPhase::Cancelled, 6, 5, 0, 0, true).unwrap();
        assert_eq!(
            output(ReplyBody::FactoryOffline(report))["structuredContent"],
            json!({
                "synthetic":true,"phase":"cancelled","total":6,"completed":5,
                "passed":5,"failed":0,"errors":0,"cleanupComplete":true
            })
        );
    }
    #[test]
    fn idle_close_only_lists_one_parameterless_scope_and_advisory_reply() {
        let scope = Scope::Active(GrantRoster::UartIdleClose);
        let name = "uart_request_close";
        assert_eq!(tools(scope).as_array().unwrap().len(), 1);
        assert_eq!(tools(scope)[0]["name"], name);
        assert_eq!(
            tools(scope)[0]["inputSchema"]["additionalProperties"],
            false
        );
        assert_eq!(tools(Scope::Closed), json!([]));
        assert!(request(name, &Map::new(), Scope::Preview).is_none());
        // Closed deliberately recognizes known schemas so stdio returns
        // typed notPaired, but never allows or dispatches any request.
        assert_eq!(
            request(name, &Map::new(), Scope::Closed),
            Some(RequestBody::UartRequestClose)
        );
        assert!(!Scope::Closed.allows(RequestBody::UartRequestClose));
        let (live, jobs) = waiting();
        live.ready.store(false, Ordering::Release);
        assert!(matches!(
            live.enqueue(RequestBody::UartRequestClose, json!(1), Era::Modern),
            Err(Unavailable::NotPaired)
        ));
        assert!(jobs.try_recv().is_err());
        assert!(request("uart_capture_stop", &Map::new(), scope).is_none());
        assert!(request(name, json!({"port":"COM9"}).as_object().unwrap(), scope).is_none());
        assert_eq!(
            request(name, &Map::new(), scope),
            Some(RequestBody::UartRequestClose)
        );
        assert_eq!(
            output(ReplyBody::CloseRequested)["structuredContent"],
            json!({"status":"closeRequested"})
        );
    }

    #[test]
    fn open_is_one_admitted_empty_call_but_status_remains_available() {
        let scope = Scope::Active(GrantRoster::UartDraftOpen);
        let open = "uart_request_open";
        let status = "uart_open_status";
        assert_eq!(tools(scope).as_array().unwrap().len(), 2);
        assert_eq!(tools(scope)[0]["name"], open);
        assert_eq!(tools(scope)[1]["name"], status);
        for name in [open, status] {
            assert!(request(name, &Map::new(), Scope::Preview).is_none());
            assert!(
                request(name, &Map::new(), Scope::Active(GrantRoster::UartIdleClose)).is_none()
            );
            assert!(
                request(
                    name,
                    json!({"endpoint":"draft"}).as_object().unwrap(),
                    scope
                )
                .is_none()
            );
        }
        assert!(request("uart_request_close", &Map::new(), scope).is_none());
        let (live, jobs) = waiting();
        assert!(matches!(
            live.enqueue(RequestBody::UartRequestOpen, json!(1), Era::Modern),
            Err(Unavailable::NotPaired)
        ));
        assert!(jobs.try_recv().is_err());
        assert!(
            live.consume_open_admission(RequestBody::UartOpenStatus)
                .is_ok()
        );
        assert!(
            live.consume_open_admission(RequestBody::UartRequestOpen)
                .is_ok()
        );
        assert!(matches!(
            live.consume_open_admission(RequestBody::UartRequestOpen),
            Err(Unavailable::AttemptUsed)
        ));
        assert!(
            live.consume_open_admission(RequestBody::UartOpenStatus)
                .is_ok()
        );
        assert_eq!(
            output(ReplyBody::OpenRequested)["structuredContent"],
            json!({"status":"openRequested"})
        );
        assert_eq!(
            output(ReplyBody::UartOpen(UartOpenStatus::Opened))["structuredContent"],
            json!({"status":"opened"})
        );
    }

    #[test]
    fn wait_only_rehearsal_has_no_plan_or_caller_inputs_and_coarse_output() {
        let scope = Scope::Active(GrantRoster::UartWaitOnlyRehearsal);
        let names = [
            "uart_rehearsal_start",
            "uart_rehearsal_status",
            "uart_rehearsal_stop",
        ];
        let listed = tools(scope);
        assert_eq!(listed.as_array().unwrap().len(), 3);
        for (index, name) in names.into_iter().enumerate() {
            assert_eq!(listed[index]["name"], name);
            assert_eq!(listed[index]["inputSchema"]["additionalProperties"], false);
            assert!(request(name, &Map::new(), Scope::Preview).is_none());
            assert!(
                request(name, &Map::new(), Scope::Active(GrantRoster::UartIdleClose)).is_none()
            );
            assert!(request(name, json!({"duration":1}).as_object().unwrap(), scope).is_none());
        }
        assert_eq!(
            request(names[0], &Map::new(), scope),
            Some(RequestBody::UartRehearsalStart)
        );
        assert_eq!(
            request(names[1], &Map::new(), scope),
            Some(RequestBody::UartRehearsalStatus)
        );
        assert_eq!(
            request(names[2], &Map::new(), scope),
            Some(RequestBody::UartRehearsalStop)
        );
        assert!(request("uart_capture_start", &Map::new(), scope).is_none());
        assert!(request("uart_request_close", &Map::new(), scope).is_none());
        assert_eq!(
            output(ReplyBody::UartRehearsal(UartRehearsalStatus::Paused))["structuredContent"],
            json!({"status":"paused"})
        );
    }

    #[test]
    fn gh_rpc_link_status_only_lists_one_parameterless_scoped_query() {
        let scope = Scope::Active(GrantRoster::GhRpcLinkStatus);
        let tool = "gh_rpc_request_link_status";
        assert_eq!(tools(scope).as_array().unwrap().len(), 1);
        assert_eq!(tools(scope)[0]["name"], tool);
        assert_eq!(
            tools(scope)[0]["inputSchema"]["additionalProperties"],
            false
        );
        assert!(request(tool, &Map::new(), Scope::Preview).is_none());
        assert!(request("uart_capture_status", &Map::new(), scope).is_none());
        assert!(request("chart_summary", &Map::new(), scope).is_none());
        assert!(request(tool, json!({"kind":1}).as_object().unwrap(), scope).is_none());
        assert_eq!(
            request(tool, &Map::new(), scope),
            Some(RequestBody::GhRpcRequestLinkStatus)
        );
        assert_eq!(
            output(ReplyBody::GhRpcLinkStatusQueued)["structuredContent"],
            json!({"status":"queued"})
        );
    }

    #[test]
    fn uart_capture_status_has_one_field_and_exclusive_parameterless_schema() {
        let scope = Scope::Active(GrantRoster::UartCapture);
        let schemas = tools(scope);
        let names = schemas
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "uart_capture_start",
                "uart_capture_status",
                "uart_capture_stop"
            ]
        );
        assert!(request("uart_capture_start", &Map::new(), Scope::Preview).is_none());
        assert!(
            request(
                "uart_capture_status",
                &Map::new(),
                Scope::Active(GrantRoster::FactoryOffline)
            )
            .is_none()
        );
        assert!(request("chart_summary", &Map::new(), scope).is_none());
        assert!(
            request(
                "uart_capture_start",
                json!({"path":"chosen-by-client"}).as_object().unwrap(),
                scope
            )
            .is_none()
        );
        assert_eq!(
            request("uart_capture_stop", &Map::new(), scope),
            Some(RequestBody::UartCaptureStop)
        );
        assert_eq!(
            output(ReplyBody::UartCapture(UartCaptureStatus::Draining))["structuredContent"],
            json!({"status":"draining"})
        );
    }
    #[test]
    fn exact_sibling_comparison_checks_file_identity() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let raw = root.path().join(DESKTOP_NAME);
        std::fs::write(&raw, b"expected file fixture")?;
        let desktop = Desktop {
            canonical: raw.canonicalize()?,
            hold: open_image(&raw)?,
            raw,
        };
        assert!(desktop.check(&desktop.raw).is_ok());
        let other = root.path().join("other");
        std::fs::create_dir(&other)?;
        let other = other.join(DESKTOP_NAME);
        std::fs::write(&other, b"other fixture with same executable basename")?;
        assert_eq!(
            desktop.check(&other).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        Ok(())
    }
}
