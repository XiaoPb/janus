//! Windows preview. Private pairing and per-scope local approval are independent.
use crate::{
    JanusApp, Route,
    mcp_factory::{Factory, RunTicket},
    mcp_live::{
        Call, HostEpoch, Reducer, Rejected, Reply, Target, Ticket, Trace, View, ViewTransport,
    },
};
use janus_core::mcp_bridge::{
    self as wire,
    pairing::Host,
    windows::{HostPending, PipeLiveness, PrivateServer},
};
use janus_services::{
    AppService, ConnectParams, McpCaptureAction, McpCaptureConsent, McpCaptureStatus,
    McpGhRpcLinkStatusConsent, McpGhRpcQueryRefusal, McpUartCaptureGrant, McpUartCloseConsent,
    McpUartCloseRefusal, McpUartOpenConsent, McpUartOpenGrant, McpUartOpenRefusal,
    McpUartOpenState, McpUartOpened, ServiceMode, SessionKey, StreamBinding, TransportState,
    TransportType,
    automation::mcp_rehearsal::{
        McpAutomationRehearsal, RehearsalAction, RehearsalConsent, RehearsalRefusal,
        RehearsalStatus,
    },
};
use std::{
    ffi::OsString,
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
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetFileInformationByHandle,
    },
};

const LAUNCH_FLAG: &str = "--local-mcp-preview";
const INVITATION_TTL: Duration = Duration::from_secs(60);
const PAIR_DECISION: Duration = Duration::from_secs(10);
const PAUSE_DECISION: Duration = Duration::from_secs(10);
const GRANT_TTL: Duration = Duration::from_secs(15 * 60);
const REPLY_TTL: Duration = Duration::from_secs(5);
const WORKER_POLL: Duration = Duration::from_millis(20);
const REQUEST_INTERVAL: Duration = Duration::from_millis(50);
const REVEAL_TTL: Duration = Duration::from_secs(10);
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
pub(crate) const INVITATION_CHARS: usize = 52;

pub(crate) fn requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter().skip(1).any(|arg| arg == LAUNCH_FLAG)
}

/// Borrowed invitation, independently formatted one visible character at a
/// time so no shaped full secret or selectable text is cached by GPUI.
pub(crate) fn invitation_char(secret: &[u8; 32], index: usize) -> Option<char> {
    if index >= INVITATION_CHARS {
        return None;
    }
    let bit = index * 5;
    let shift = 11 - bit % 8;
    let high = u16::from(secret[bit / 8]);
    let low = secret.get(bit / 8 + 1).copied().unwrap_or(0);
    Some(char::from(
        ALPHABET[usize::from(((high << 8 | u16::from(low)) >> shift) & 31)],
    ))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Starting,
    Invite,
    Confirm,
    Pairing,
    Connected,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeScope {
    Chart,
    Factory,
    UartCapture,
    GhRpcLinkStatus,
    UartIdleClose,
    UartDraftOpen,
    UartWaitOnlyRehearsal,
}

#[derive(Clone, Copy)]
enum RehearsalCall {
    Status,
    Change(RehearsalAction),
}

struct RehearsalPrompt {
    serial: u64,
    action: RehearsalAction,
    until: Instant,
    consent: RehearsalConsent,
}

#[derive(Default)]
struct UartRehearsal {
    pairing: bool,
    grant: Option<McpAutomationRehearsal>,
    revoke: Option<McpAutomationRehearsal>,
    until: Option<Instant>,
    action: Option<RehearsalCall>,
    prompt: Option<RehearsalPrompt>,
    serial: u64,
    status: Option<RehearsalStatus>,
}

fn rehearsal_target_current(service: &AppService, target: Target) -> bool {
    service.mode() == ServiceMode::Hardware
        && target.binding.transport == TransportType::Serial
        && target.key.session_id == target.binding.device_id
        && service
            .live_session(target.key)
            .is_some_and(|live| live.state == TransportState::Open)
        && service.stream_binding(target.binding.device_id).ok() == Some(target.binding)
}

fn rehearsal_reply(
    result: Result<RehearsalStatus, RehearsalRefusal>,
    action: Option<RehearsalAction>,
) -> wire::ReplyBody {
    use RehearsalStatus::*;
    let status = match result {
        Ok(s) => s,
        Err(reason) => {
            return wire::ReplyBody::Refused(match reason {
                RehearsalRefusal::Stale => wire::Refusal::Stale,
                RehearsalRefusal::Busy => wire::Refusal::Busy,
                RehearsalRefusal::Cancelled => wire::Refusal::Cancelled,
            });
        }
    };
    if !matches!(
        (action, status),
        (None, _)
            | (Some(RehearsalAction::Start), Running)
            | (Some(RehearsalAction::Stop), Stopping | Stopped)
    ) {
        return wire::ReplyBody::Refused(wire::Refusal::Stale);
    }
    wire::ReplyBody::UartRehearsal(match status {
        Idle => wire::UartRehearsalStatus::Idle,
        Running => wire::UartRehearsalStatus::Running,
        Paused => wire::UartRehearsalStatus::Paused,
        Stopping => wire::UartRehearsalStatus::Stopping,
        Completed => wire::UartRehearsalStatus::Completed,
        Stopped => wire::UartRehearsalStatus::Stopped,
        Failed => wire::UartRehearsalStatus::Failed,
    })
}

#[derive(Clone, Copy)]
enum CaptureCall {
    Status,
    Start,
    Stop,
}

struct CapturePrompt {
    serial: u64,
    until: Instant,
    consent: McpCaptureConsent,
}

struct GhLinkPrompt {
    serial: u64,
    until: Instant,
    consent: McpGhRpcLinkStatusConsent,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct UartCloseTarget {
    binding: StreamBinding,
    key: SessionKey,
}

#[derive(Default)]
struct UartClose {
    candidates: Vec<(UartCloseTarget, String)>,
    selected: Option<UartCloseTarget>,
    target: Option<UartCloseTarget>,
    until: Option<Instant>,
    action: bool,
    prompt: Option<(McpUartCloseConsent, Instant)>,
    reply_by: Option<Instant>,
}

impl UartClose {
    fn target_present(&self) -> bool {
        self.target
            .is_some_and(|target| self.candidates.iter().any(|(id, _)| *id == target))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct UartOpenChoice {
    epoch: u64,
    index: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum UartOpenCall {
    Request,
    Status,
}

#[derive(Default)]
struct UartOpen {
    selected: Option<UartOpenChoice>,
    grant: Option<McpUartOpenGrant>,
    revision: u64,
    focus: Option<Arc<AtomicBool>>,
    window: Option<gpui_kit::WindowId>,
    activation: Option<gpui_kit::Subscription>,
    offered: bool,
    spent: bool,
    action: Option<UartOpenCall>,
    consent: Option<McpUartOpenConsent>,
    status: Option<wire::UartOpenStatus>,
}

fn uart_open_label(draft: &ConnectParams) -> String {
    let parity = match draft.parity {
        janus_services::Parity::None => "N",
        janus_services::Parity::Even => "E",
        janus_services::Parity::Odd => "O",
    };
    format!(
        "{} / {} / {}{}{} / {}",
        draft.port_name,
        draft.baud_rate,
        draft.data_bits,
        parity,
        draft.stop_bits,
        draft.flow_control.wire_name()
    )
}

fn uart_open_request_receipt(status: wire::UartOpenStatus) -> wire::ReplyBody {
    use wire::{Refusal, ReplyBody, UartOpenStatus};
    // The authenticated pipe validates replies against the exact request.
    // Only the separate Status call can carry a UartOpen(status) payload.
    match status {
        UartOpenStatus::Opening => ReplyBody::OpenRequested,
        UartOpenStatus::Cancelled | UartOpenStatus::TimedOut => {
            ReplyBody::Refused(Refusal::Cancelled)
        }
        UartOpenStatus::Failed => ReplyBody::Refused(Refusal::Unauthorized),
        UartOpenStatus::Idle | UartOpenStatus::Opened => ReplyBody::Refused(Refusal::Stale),
    }
}

fn uart_open_refusal(reason: McpUartOpenRefusal) -> wire::Refusal {
    match reason {
        McpUartOpenRefusal::Busy => wire::Refusal::Busy,
        McpUartOpenRefusal::Stale => wire::Refusal::Stale,
        McpUartOpenRefusal::Cancelled => wire::Refusal::Cancelled,
        McpUartOpenRefusal::Unavailable => wire::Refusal::Unauthorized,
    }
}

fn uart_close_refusal(reason: McpUartCloseRefusal) -> wire::ReplyBody {
    use McpUartCloseRefusal::*;
    wire::ReplyBody::Refused(match reason {
        Stale => wire::Refusal::Stale,
        Expired => wire::Refusal::Cancelled,
        Busy => wire::Refusal::Busy,
        Unavailable => wire::Refusal::Unauthorized,
    })
}

fn gh_link_target(target: Target) -> bool {
    target.binding.transport == TransportType::Serial && target.binding.protocol.id == "gh-rpc"
}

fn filter_gh_link_candidates(service: &AppService, candidates: &mut Vec<(Target, String)>) {
    candidates.retain(|(target, _)| {
        gh_link_target(*target)
            && service.mcp_gh_rpc_link_status_is_current(target.binding, target.key)
    });
}

fn gh_link_refusal(reason: McpGhRpcQueryRefusal) -> wire::ReplyBody {
    let reason = match reason {
        McpGhRpcQueryRefusal::Stale => wire::Refusal::Stale,
        McpGhRpcQueryRefusal::Expired => wire::Refusal::Cancelled,
        McpGhRpcQueryRefusal::Busy => wire::Refusal::Busy,
        McpGhRpcQueryRefusal::Unavailable => wire::Refusal::Unauthorized,
    };
    wire::ReplyBody::Refused(reason)
}

fn capture_status_reply(s: McpCaptureStatus) -> wire::ReplyBody {
    wire::ReplyBody::UartCapture(match s {
        McpCaptureStatus::Idle => wire::UartCaptureStatus::Idle,
        McpCaptureStatus::Starting => wire::UartCaptureStatus::Starting,
        McpCaptureStatus::Active => wire::UartCaptureStatus::Active,
        McpCaptureStatus::Draining => wire::UartCaptureStatus::Draining,
        McpCaptureStatus::Finished => wire::UartCaptureStatus::Finished,
        McpCaptureStatus::Failed => wire::UartCaptureStatus::Failed,
    })
}

#[derive(Clone)]
enum Connection {
    Pipe(PipeLiveness),
    #[cfg(test)]
    Fixture(Arc<AtomicBool>),
}

impl Connection {
    fn alive(&self) -> bool {
        match self {
            Self::Pipe(guard) => guard.check().is_ok(),
            #[cfg(test)]
            Self::Fixture(alive) => alive.load(Ordering::Acquire),
        }
    }
}

enum Event {
    Listening,
    AwaitingPair,
    Paired(Connection),
    Ready,
    Action(Call),
    FactoryAction(FactoryCall),
    CaptureAction(CaptureCall),
    GhLinkAction,
    UartCloseAction,
    UartOpenAction(UartOpenCall),
    RehearsalAction(RehearsalCall),
    TerminalDone,
    Closed,
}

enum Directive {
    Pair,
    Grant(wire::GrantRoster),
    Answer(wire::ReplyBody),
    FinalAnswer(wire::ReplyBody),
}

struct Task {
    commands: SyncSender<Directive>,
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    host: Invitation,
}

pub(crate) type Invitation = Arc<Mutex<Option<Host>>>;

impl Drop for Task {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut slot) = self.host.try_lock()
            && let Some(mut host) = slot.take()
        {
            host.revoke();
        }
    }
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn require_normal_components(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().starts_with(b"\\\\") {
        return Err(denied());
    }
    for part in path.ancestors().filter(|part| part.parent().is_some()) {
        if part.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(denied());
        }
    }
    Ok(())
}

fn open_image(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(denied());
    }
    Ok(file)
}

fn file_identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the borrowed handle and writable result remain alive.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|_| denied())?;
    if info.nFileIndexHigh == 0 && info.nFileIndexLow == 0 {
        return Err(denied());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

struct InstalledAdapter {
    raw: PathBuf,
    canonical: PathBuf,
    hold: File,
}

impl InstalledAdapter {
    fn open(self_path: &Path) -> io::Result<Self> {
        require_normal_components(self_path)?;
        if !self_path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("janus-ui.exe"))
        {
            return Err(denied());
        }
        let raw = self_path.with_file_name("janus-mcp.exe");
        require_normal_components(&raw)?;
        let hold = open_image(&raw)?;
        let canonical = raw.canonicalize()?;
        if canonical.parent() != self_path.canonicalize()?.parent() {
            return Err(denied());
        }
        Ok(Self {
            raw,
            canonical,
            hold,
        })
    }

    fn check(&self, reported_path: &Path) -> io::Result<()> {
        require_normal_components(&self.raw)?;
        require_normal_components(reported_path)?;
        if self.raw.canonicalize()? != self.canonical
            || reported_path.canonicalize()? != self.canonical
        {
            return Err(denied());
        }
        let observed = open_image(reported_path)?;
        if file_identity(&observed)? != file_identity(&self.hold)? {
            return Err(denied());
        }
        Ok(())
    }
}

fn verified_adapter(candidate: &mut HostPending, expected: &InstalledAdapter) -> io::Result<()> {
    // The process is retained/revalidated by the OS pipe transport. This
    // checks the exact installed sibling path and held file identity, not
    // publisher signature or the bytes mapped into an already-running process.
    expected.check(&candidate.peer_image_path()?)?;
    let _ = candidate.peer_pid()?;
    Ok(())
}

async fn cancellable<T>(
    future: impl Future<Output = io::Result<T>>,
    stop: &AtomicBool,
) -> io::Result<T> {
    let mut future = std::pin::pin!(future);
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Ok(result) = tokio::time::timeout(WORKER_POLL, future.as_mut()).await {
            return result;
        }
    }
}

async fn next(
    commands: &Receiver<Directive>,
    deadline: Instant,
    connection: Option<&Connection>,
) -> io::Result<Directive> {
    loop {
        if connection.is_some_and(|connection| !connection.alive()) {
            return Err(denied());
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match commands.try_recv() {
            Ok(command) => return Ok(command),
            Err(mpsc::TryRecvError::Empty) => tokio::time::sleep(WORKER_POLL).await,
            Err(mpsc::TryRecvError::Disconnected) => return Err(denied()),
        }
    }
}

fn emit(events: &SyncSender<Event>, event: Event) -> io::Result<()> {
    events.try_send(event).map_err(|_| denied())
}

#[derive(Clone, Copy)]
enum FactoryCall {
    Open,
    Run,
    Report,
    Cancel,
}

fn request_event(body: wire::RequestBody) -> Event {
    match body {
        wire::RequestBody::FactoryOfflineOpen => Event::FactoryAction(FactoryCall::Open),
        wire::RequestBody::FactoryOfflineRun => Event::FactoryAction(FactoryCall::Run),
        wire::RequestBody::FactoryOfflineReport => Event::FactoryAction(FactoryCall::Report),
        wire::RequestBody::FactoryOfflineCancel => Event::FactoryAction(FactoryCall::Cancel),
        wire::RequestBody::UartCaptureStart => Event::CaptureAction(CaptureCall::Start),
        wire::RequestBody::UartCaptureStatus => Event::CaptureAction(CaptureCall::Status),
        wire::RequestBody::UartCaptureStop => Event::CaptureAction(CaptureCall::Stop),
        wire::RequestBody::GhRpcRequestLinkStatus => Event::GhLinkAction,
        wire::RequestBody::UartRequestClose => Event::UartCloseAction,
        wire::RequestBody::UartRequestOpen => Event::UartOpenAction(UartOpenCall::Request),
        wire::RequestBody::UartOpenStatus => Event::UartOpenAction(UartOpenCall::Status),
        wire::RequestBody::UartRehearsalStart => {
            Event::RehearsalAction(RehearsalCall::Change(RehearsalAction::Start))
        }
        wire::RequestBody::UartRehearsalStatus => Event::RehearsalAction(RehearsalCall::Status),
        wire::RequestBody::UartRehearsalStop => {
            Event::RehearsalAction(RehearsalCall::Change(RehearsalAction::Stop))
        }
        wire::RequestBody::ChartSummary => Event::Action(Call::Summary),
        wire::RequestBody::ChartStatistics => Event::Action(Call::Statistics),
        wire::RequestBody::ChartPause { expected_revision } => {
            Event::Action(Call::Pause { expected_revision })
        }
    }
}

fn reply(result: Result<Reply, Rejected>) -> Option<wire::ReplyBody> {
    use wire::{ChartState, ChartTransport, Refusal, ReplyBody};
    let state = |s: crate::mcp_live::Summary| ChartState {
        transport: match s.transport {
            ViewTransport::Uart => ChartTransport::Uart,
            ViewTransport::Ble => ChartTransport::Ble,
            ViewTransport::Tcp => ChartTransport::Tcp,
        },
        revision: s.revision,
        paused: s.paused,
    };
    Some(match result {
        Ok(Reply::Summary(s)) => ReplyBody::ChartSummary(state(s)),
        Ok(Reply::Statistics(stats)) => ReplyBody::ChartStatistics(stats),
        Ok(Reply::Paused(s)) => ReplyBody::ChartPaused(state(s)),
        Ok(Reply::AwaitingApproval(_)) => return None, // only final wire responses
        Err(Rejected::Unauthorized) => ReplyBody::Refused(Refusal::Unauthorized),
        Err(Rejected::StaleRevision | Rejected::StaleTarget) => ReplyBody::Refused(Refusal::Stale),
        Err(Rejected::Pending) => ReplyBody::Refused(Refusal::Busy),
        Err(Rejected::InvalidTicket | Rejected::Exhausted) => {
            ReplyBody::Refused(Refusal::Cancelled)
        }
    })
}

async fn worker(
    host: &Mutex<Option<Host>>,
    locator: [u8; 16],
    expires: Instant,
    events: &SyncSender<Event>,
    commands: &Receiver<Directive>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let expected = InstalledAdapter::open(&std::env::current_exe()?)?;
    let server = PrivateServer::create(locator)?;
    emit(events, Event::Listening)?;
    let candidate = cancellable(server.accept_candidate(expires), stop).await?;
    let mut pending = {
        // Move the host out when a candidate arrives; the renderer can no
        // longer see the invitation, and no render lock spans the await.
        let mut host = host
            .lock()
            .map_err(|_| denied())?
            .take()
            .ok_or_else(denied)?;
        let proved = cancellable(candidate.prove(&mut host, expires), stop).await;
        host.revoke();
        proved?
    };
    verified_adapter(&mut pending, &expected)?;
    emit(events, Event::AwaitingPair)?;
    let confirm_by = expires.min(Instant::now() + PAIR_DECISION);
    if !matches!(
        cancellable(next(commands, confirm_by, None), stop).await?,
        Directive::Pair
    ) {
        return Err(denied());
    }
    verified_adapter(&mut pending, &expected)?;
    let mut pipe = cancellable(pending.confirm_locally(confirm_by), stop).await?;
    let connection = Connection::Pipe(pipe.liveness_guard()?);
    emit(events, Event::Paired(connection.clone()))?;
    let roster_by = Instant::now() + REPLY_TTL;
    let Directive::Grant(roster) =
        cancellable(next(commands, roster_by, Some(&connection)), stop).await?
    else {
        return Err(denied());
    };
    cancellable(pipe.publish_roster(roster, roster_by), stop).await?;
    emit(events, Event::Ready)?;
    let grant_end = Instant::now() + GRANT_TTL;
    loop {
        let request = cancellable(pipe.receive_request(grant_end), stop).await?;
        emit(events, request_event(request.body))?;
        let reply_by = grant_end.min(Instant::now() + PAUSE_DECISION + REPLY_TTL);
        let terminal = roster.is_uart_idle_close();
        let response = cancellable(next(commands, reply_by, Some(&connection)), stop).await?;
        let body = match (response, terminal) {
            (Directive::Answer(body), false) | (Directive::FinalAnswer(body), true) => body,
            _ => return Err(denied()),
        };
        cancellable(
            pipe.reply(body, grant_end.min(Instant::now() + REPLY_TTL)),
            stop,
        )
        .await?;
        if terminal {
            // Keep the native pipe open until the adapter consumes the final
            // receipt and closes its end. The roster rejects every next frame.
            let _ = cancellable(
                pipe.receive_request(grant_end.min(Instant::now() + REPLY_TTL)),
                stop,
            )
            .await;
            emit(events, Event::TerminalDone)?;
            return Ok(());
        }
        tokio::time::sleep(REQUEST_INTERVAL).await;
    }
}

impl Task {
    fn start(now: Instant) -> io::Result<Self> {
        let expires = now + INVITATION_TTL;
        let mut invite = Host::new(now).map_err(|_| denied())?;
        let locator = invite.locator(now).map_err(|_| denied())?;
        let host = Arc::new(Mutex::new(Some(invite)));
        let (commands, incoming) = mpsc::sync_channel(1);
        let (out, events) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker_host = host.clone();
        std::thread::Builder::new()
            .name("janus-mcp-local".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    let _ = rt.block_on(worker(
                        &worker_host,
                        locator,
                        expires,
                        &out,
                        &incoming,
                        &worker_stop,
                    ));
                }
                if let Ok(mut slot) = worker_host.lock()
                    && let Some(mut host) = slot.take()
                {
                    host.revoke();
                }
                let _ = emit(&out, Event::Closed);
            })?;
        Ok(Self {
            commands,
            events,
            stop,
            host,
        })
    }
}

#[derive(Default)]
pub(crate) struct Desktop {
    enabled: bool,
    factory_scope: bool,
    capture_scope: bool,
    gh_link_scope: bool,
    uart_close_scope: bool,
    uart_close: UartClose,
    uart_open_scope: bool,
    uart_open: UartOpen,
    uart_open_choices: Vec<ConnectParams>,
    uart_open_revision: u64,
    uart_open_attempt: u64,
    uart_open_receipt: Option<McpUartOpened>,
    rehearsal_scope: bool,
    rehearsal: UartRehearsal,
    gh_link_until: Option<Instant>,
    gh_link_action: bool,
    gh_link_prompt: Option<GhLinkPrompt>,
    gh_link_serial: u64,
    gh_link_spent: bool,
    capture_pair: bool,
    capture_action: Option<CaptureCall>,
    capture_grant: Option<McpUartCaptureGrant>,
    revoke_capture: Option<McpUartCaptureGrant>,
    capture_root: Option<PathBuf>,
    capture_prompt: Option<CapturePrompt>,
    capture_prompt_serial: u64,
    capture_status: Option<McpCaptureStatus>,
    capture_spent: bool,
    capture_settling: bool,
    factory: Factory,
    factory_until: Option<Instant>,
    candidates: Vec<(Target, String)>,
    selected: Option<Target>,
    traces: Vec<(Trace, String)>,
    selected_trace: Option<Trace>,
    frozen: Option<(Trace, wire::ChartStatistics)>,
    task: Option<Task>,
    phase: Phase,
    generation: u64,
    // Keep a lifetime clock across fresh pairing attempts: Reducer never
    // rewinds its high-water time, host epochs, or one-use approval tickets.
    clock_origin: Option<Instant>,
    invite_by: Option<Instant>,
    published_target: Option<Target>,
    permit: Reducer,
    epoch: Option<HostEpoch>,
    connection: Option<Connection>,
    ticket: Option<(Ticket, Instant)>,
    reveal_until: Option<Instant>,
}

impl Desktop {
    pub(crate) fn enable(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.close(Phase::Idle);
            self.selected = None;
            self.selected_trace = None;
            self.candidates.clear();
            self.traces.clear();
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }
    pub(crate) fn candidates(&self) -> &[(Target, String)] {
        &self.candidates
    }
    pub(crate) fn factory_scope(&self) -> bool {
        self.factory_scope
    }

    pub(crate) fn scope(&self) -> NativeScope {
        if self.factory_scope {
            NativeScope::Factory
        } else if self.capture_scope {
            NativeScope::UartCapture
        } else if self.uart_close_scope {
            NativeScope::UartIdleClose
        } else if self.uart_open_scope {
            NativeScope::UartDraftOpen
        } else if self.rehearsal_scope {
            NativeScope::UartWaitOnlyRehearsal
        } else if self.gh_link_scope {
            NativeScope::GhRpcLinkStatus
        } else {
            NativeScope::Chart
        }
    }

    pub(crate) fn capture_scope(&self) -> bool {
        self.capture_scope
    }

    pub(crate) fn select_scope(&mut self, scope: NativeScope) {
        if self.enabled && self.task.is_none() {
            let entering_sensitive = self.scope() != scope
                && matches!(
                    scope,
                    NativeScope::UartCapture
                        | NativeScope::GhRpcLinkStatus
                        | NativeScope::UartIdleClose
                        | NativeScope::UartDraftOpen
                        | NativeScope::UartWaitOnlyRehearsal
                );
            self.factory_scope = scope == NativeScope::Factory;
            self.capture_scope = scope == NativeScope::UartCapture;
            self.gh_link_scope = scope == NativeScope::GhRpcLinkStatus;
            self.uart_close_scope = scope == NativeScope::UartIdleClose;
            self.uart_open_scope = scope == NativeScope::UartDraftOpen;
            if entering_sensitive || !self.uart_open_scope {
                self.uart_open = UartOpen::default();
            }
            self.rehearsal_scope = scope == NativeScope::UartWaitOnlyRehearsal;
            if entering_sensitive || !self.uart_close_scope {
                self.uart_close = UartClose::default();
            }
            if entering_sensitive {
                // A dedicated scope needs a fresh, explicit waveform choice.
                self.selected = None;
                self.selected_trace = None;
                self.traces.clear();
            }
            self.phase = Phase::Idle;
        }
    }

    pub(crate) fn uart_close_candidates(&self) -> &[(UartCloseTarget, String)] {
        &self.uart_close.candidates
    }

    pub(crate) fn uart_close_selected(&self) -> Option<UartCloseTarget> {
        self.uart_close.selected
    }

    pub(crate) fn uart_close_waiting(&self) -> bool {
        self.uart_close.prompt.is_some()
    }

    pub(crate) fn uart_close_replying(&self) -> bool {
        self.uart_close.reply_by.is_some()
    }

    pub(crate) fn select_uart_close(&mut self, choice: UartCloseTarget) {
        if self.enabled
            && self.uart_close_scope
            && self.task.is_none()
            && self
                .uart_close
                .candidates
                .iter()
                .any(|(target, _)| *target == choice)
        {
            self.uart_close.selected = Some(choice);
            self.phase = Phase::Idle;
        }
    }

    fn refresh_uart_close(&mut self, list: Vec<(UartCloseTarget, String)>) -> bool {
        if list == self.uart_close.candidates {
            return false;
        }
        if self
            .uart_close
            .selected
            .is_some_and(|choice| !list.iter().any(|(target, _)| *target == choice))
        {
            self.uart_close.selected = None;
        }
        self.uart_close.candidates = list;
        true
    }

    pub(crate) fn gh_link_scope(&self) -> bool {
        self.gh_link_scope
    }

    pub(crate) fn gh_link_prompt(&self) -> Option<u64> {
        self.gh_link_prompt.as_ref().map(|prompt| prompt.serial)
    }

    #[cfg(test)]
    fn select_factory_scope(&mut self, enabled: bool) {
        self.select_scope(if enabled {
            NativeScope::Factory
        } else {
            NativeScope::Chart
        });
    }

    pub(crate) fn capture_prompt(&self) -> Option<(u64, McpCaptureAction)> {
        self.capture_prompt
            .as_ref()
            .map(|p| (p.serial, p.consent.action()))
    }

    pub(crate) fn capture_status(&self) -> Option<McpCaptureStatus> {
        self.capture_status
    }

    pub(crate) fn factory_status(&self) -> Option<wire::FactoryOfflineStatus> {
        (self.factory_scope && self.phase == Phase::Connected)
            .then(|| self.factory.status())
            .flatten()
    }

    pub(crate) fn factory_pending(&self) -> Option<RunTicket> {
        self.factory.pending().map(|(ticket, _)| ticket)
    }

    pub(crate) fn selected(&self) -> Option<Target> {
        self.selected
    }
    pub(crate) fn traces(&self) -> &[(Trace, String)] {
        &self.traces
    }
    pub(crate) fn selected_trace(&self) -> Option<Trace> {
        self.selected_trace
    }
    fn refresh_traces(&mut self, traces: Vec<(Trace, String)>) -> bool {
        if self.traces == traces || self.task.is_some() {
            return false;
        }
        self.traces = traces;
        if self
            .selected_trace
            .is_some_and(|id| !self.traces.iter().any(|(trace, _)| *trace == id))
        {
            self.selected_trace = None;
        }
        true
    }
    pub(crate) fn select_trace(&mut self, target: Target, trace: Option<Trace>) {
        if self.task.is_none()
            && self.selected == Some(target)
            && trace.is_none_or(|id| self.traces.iter().any(|(trace, _)| *trace == id))
        {
            self.selected_trace = trace;
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
    pub(crate) fn waiting(&self) -> Option<Ticket> {
        self.ticket.map(|(ticket, _)| ticket)
    }

    pub(crate) fn select(&mut self, target: Target) {
        if self.enabled
            && self.task.is_none()
            && self.candidates.iter().any(|(t, _)| *t == target)
            && (!(self.capture_scope || self.rehearsal_scope)
                || target.binding.transport == TransportType::Serial)
            && (!self.gh_link_scope || gh_link_target(target))
        {
            if self.selected != Some(target) {
                self.selected_trace = None;
                self.traces.clear();
            }
            self.selected = Some(target);
            self.phase = Phase::Idle;
        }
    }

    pub(crate) fn stop(&mut self, generation: u64) {
        if self.generation == generation {
            if self.uart_close_replying() {
                return;
            }
            if self.uart_close.prompt.is_some() || self.uart_close.action {
                self.finish_uart_close(
                    wire::ReplyBody::Refused(wire::Refusal::Cancelled),
                    Instant::now(),
                );
                return;
            }
            self.close(Phase::Idle);
        }
    }

    pub(crate) fn reveal(&mut self, generation: u64, now: Instant) {
        if self.generation == generation && self.phase == Phase::Invite {
            self.reveal_until = self.reveal_until.is_none().then_some(now + REVEAL_TTL);
        }
    }

    pub(crate) fn hide(&mut self) {
        self.reveal_until = None;
    }

    pub(crate) fn shown_invitation(&self) -> Option<(Invitation, Instant)> {
        let until = self.reveal_until?;
        if self.phase == Phase::Invite && Instant::now() < until {
            Some((self.task.as_ref()?.host.clone(), until))
        } else {
            None
        }
    }

    fn close(&mut self, next: Phase) {
        self.permit.revoke();
        // start_task refuses another pairing until the owner is explicitly
        // revoked. Dropping a token does not revoke service authority.
        if let Some(grant) = self.capture_grant.take() {
            debug_assert!(self.revoke_capture.is_none());
            self.revoke_capture = Some(grant);
        }
        let revoked = self.rehearsal.grant.take();
        let pending = self.rehearsal.revoke.take();
        debug_assert!(revoked.is_none() || pending.is_none());
        self.rehearsal = UartRehearsal {
            revoke: revoked.or(pending),
            ..UartRehearsal::default()
        };
        self.capture_pair = false;
        self.capture_action = None;
        self.capture_prompt = None;
        self.capture_status = None;
        self.capture_root = None;
        self.capture_spent = false;
        self.gh_link_until = None;
        self.gh_link_action = false;
        self.gh_link_prompt = None;
        self.gh_link_spent = false;
        self.uart_close = UartClose::default();
        // Dropping the exact grant immediately revokes new worker IO; its
        // service-side reservation survives until the worker proves release.
        self.uart_open = UartOpen::default();
        self.uart_open_choices.clear();
        self.factory.retire(Instant::now());
        self.factory_until = None;
        self.task = None;
        self.phase = next;
        self.published_target = None;
        self.frozen = None;
        self.invite_by = None;
        self.epoch = None;
        self.connection = None;
        self.ticket = None;
        self.hide();
    }

    fn send(&mut self, command: Directive) {
        if !self
            .task
            .as_ref()
            .is_some_and(|task| task.commands.try_send(command).is_ok())
        {
            self.close(Phase::Failed);
        }
    }

    fn time_invitation(&mut self, now: Instant) {
        self.clock_origin.get_or_insert(now);
        self.invite_by = now.checked_add(INVITATION_TTL);
    }

    pub(crate) fn start(&mut self, expected: Target, now: Instant, view: &impl View) {
        if !self.enabled
            || self.factory_scope
            || self.uart_close_scope
            || self.uart_open_scope
            || self.task.is_some()
            || self.selected != Some(expected)
            || ((self.capture_scope || self.rehearsal_scope)
                && expected.binding.transport != TransportType::Serial)
            || (self.gh_link_scope && !gh_link_target(expected))
            || view.observe(expected).is_none()
        {
            return;
        }
        let frozen = if self.scope() == NativeScope::Chart
            && let Some(trace) = self.selected_trace
        {
            let Some(stats) = view.freeze_statistics(expected, trace) else {
                self.close(Phase::Failed);
                return;
            };
            Some((trace, stats))
        } else {
            None
        };
        self.start_task(Some(expected), frozen, now);
    }

    pub(crate) fn start_factory(&mut self, now: Instant) {
        if self.enabled && self.factory_scope && self.task.is_none() {
            self.start_task(None, None, now);
        }
    }

    fn start_uart_close(&mut self, target: UartCloseTarget, service: &AppService, now: Instant) {
        if self.enabled
            && self.uart_close_scope
            && self.task.is_none()
            && self.uart_close.selected == Some(target)
            && service.mcp_uart_close_is_current(target.binding, target.key)
        {
            self.start_task(None, None, now);
            if self.phase == Phase::Starting {
                self.uart_close.target = Some(target);
            }
        }
    }

    fn start_task(
        &mut self,
        target: Option<Target>,
        frozen: Option<(Trace, wire::ChartStatistics)>,
        now: Instant,
    ) {
        if self.revoke_capture.is_some() || self.rehearsal.revoke.is_some() {
            return;
        }
        let Some(generation) = self.generation.checked_add(1) else {
            self.close(Phase::Failed);
            return;
        };
        self.generation = generation;
        match Task::start(now) {
            Ok(task) => {
                self.task = Some(task);
                self.published_target = target;
                self.frozen = frozen;
                self.time_invitation(now);
                self.phase = Phase::Starting;
            }
            Err(_) => self.close(Phase::Failed),
        }
    }

    pub(crate) fn confirm(&mut self, generation: u64) {
        if self.generation == generation && self.phase == Phase::Confirm {
            self.phase = Phase::Pairing;
            self.send(Directive::Pair);
        }
    }

    pub(crate) fn respond(
        &mut self,
        generation: u64,
        ticket: Ticket,
        allow: bool,
        now: Instant,
        view: &mut impl View,
    ) {
        if self.generation != generation
            || self.waiting() != Some(ticket)
            || self.phase != Phase::Connected
        {
            return;
        }
        self.ticket = None;
        let Some(connection) = self.connection.clone().filter(Connection::alive) else {
            self.close(Phase::Idle);
            return;
        };
        let result = if allow {
            let mut checked = CheckedView { connection, view };
            self.permit.approve(ticket, self.elapsed(now), &mut checked)
        } else {
            self.permit.dismiss(ticket);
            Err(Rejected::InvalidTicket)
        };
        if let Some(body) = reply(result) {
            self.send(Directive::Answer(body));
        }
    }

    fn factory_live(&self, now: Instant) -> bool {
        self.factory_scope
            && self.phase == Phase::Connected
            && self.factory_until.is_some_and(|until| now < until)
            && self.connection.as_ref().is_some_and(Connection::alive)
    }

    fn factory_action(&mut self, call: FactoryCall, now: Instant) {
        if !self.factory_live(now) {
            self.close(Phase::Idle);
            return;
        }
        let status = match call {
            FactoryCall::Open => self.factory.open(),
            FactoryCall::Report => self.factory.status(),
            FactoryCall::Cancel => self.factory.cancel(now),
            FactoryCall::Run => {
                if self.factory.request(now).is_some() {
                    return;
                }
                None
            }
        };
        self.send(Directive::Answer(
            status
                .map(wire::ReplyBody::FactoryOffline)
                .unwrap_or(wire::ReplyBody::Refused(wire::Refusal::Stale)),
        ));
    }

    pub(crate) fn respond_factory(
        &mut self,
        generation: u64,
        ticket: RunTicket,
        allow: bool,
        now: Instant,
    ) {
        if generation != self.generation || self.factory_pending() != Some(ticket) {
            return;
        }
        if !self.factory_live(now) {
            self.close(Phase::Idle);
            return;
        }
        let body = self
            .factory
            .decide(ticket, allow, now)
            .map(wire::ReplyBody::FactoryOffline)
            .unwrap_or(wire::ReplyBody::Refused(wire::Refusal::Cancelled));
        self.send(Directive::Answer(body));
    }

    pub(crate) fn confirm_factory_environment(&mut self, generation: u64, now: Instant) {
        if generation != self.generation || !self.factory.waiting_for_environment() {
            return;
        }
        if !self.factory_live(now) {
            self.close(Phase::Idle);
            return;
        }
        let _ = self.factory.confirm_environment(now);
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.clock_origin
            .and_then(|start| now.checked_duration_since(start))
            .unwrap_or(Duration::MAX)
    }

    pub(crate) fn poll(
        &mut self,
        candidates: Vec<(Target, String)>,
        settings_visible: bool,
        now: Instant,
        view: &mut impl View,
    ) -> bool {
        let old = (self.phase, self.selected, self.waiting(), self.reveal_until);
        let old_factory = (self.factory_status(), self.factory_pending());
        let candidates_changed = self.candidates != candidates;
        self.candidates = candidates;
        if let Some(selected) = self.selected
            && !self
                .candidates
                .iter()
                .any(|(target, _)| *target == selected)
        {
            self.selected = None;
            self.selected_trace = None;
            self.traces.clear();
        }
        if !settings_visible || self.reveal_until.is_some_and(|until| now >= until) {
            self.hide();
        }
        if self.task.is_some() && self.factory_scope {
            if !settings_visible
                || (self.phase == Phase::Connected && !self.factory_live(now))
                || (self.phase != Phase::Connected
                    && self.invite_by.is_none_or(|until| now >= until))
            {
                self.close(Phase::Idle);
            } else if self.phase == Phase::Connected {
                if let Some((ticket, until)) = self.factory.pending()
                    && now >= until
                {
                    self.respond_factory(self.generation, ticket, false, now);
                }
                self.factory.tick(now);
            }
        } else if self.task.is_some() && self.uart_open_scope {
            if !settings_visible
                || !self.uart_open_focused()
                || (self.phase != Phase::Connected
                    && self.invite_by.is_none_or(|until| now >= until))
                || self.connection.as_ref().is_some_and(|c| !c.alive())
            {
                self.close(Phase::Idle);
            }
        } else if self.task.is_some() && self.uart_close_scope {
            if self.phase != Phase::Connected
                && (!settings_visible
                    || !self.uart_close.target_present()
                    || self.invite_by.is_none_or(|until| now >= until))
            {
                self.close(Phase::Idle);
            }
            // In Connected, sync makes any pending action a terminal refusal.
            // A requested close can invalidate its own target before ACK.
        } else if self.task.is_some() && self.gh_link_scope {
            if !settings_visible
                || self.published_target.is_none_or(|target| {
                    !self
                        .candidates
                        .iter()
                        .any(|(candidate, _)| *candidate == target)
                        || view.observe(target).is_none()
                })
                || (self.phase != Phase::Connected
                    && self.invite_by.is_none_or(|until| now >= until))
                || (self.phase == Phase::Connected && !self.gh_link_live(settings_visible, now))
            {
                self.close(Phase::Idle);
            }
        } else if self.task.is_some() && (self.capture_scope || self.rehearsal_scope) {
            if !settings_visible
                || self.published_target.is_none_or(|target| {
                    view.observe(target).is_none()
                        || (self.rehearsal_scope
                            && !self
                                .candidates
                                .iter()
                                .any(|(candidate, _)| *candidate == target))
                })
                || (self.phase != Phase::Connected
                    && self.invite_by.is_none_or(|until| now >= until))
                || (self.phase == Phase::Connected
                    && !self.connection.as_ref().is_some_and(Connection::alive))
            {
                self.close(Phase::Idle);
            }
        } else if self.task.is_some() {
            let elapsed = self.elapsed(now);
            if self
                .published_target
                .is_none_or(|target| view.observe(target).is_none())
                || self.frozen.is_some_and(|(trace, _)| {
                    self.published_target
                        .is_none_or(|target| !view.trace_current(target, trace))
                })
                || (self.phase != Phase::Connected
                    && (!settings_visible || self.invite_by.is_none_or(|until| now >= until)))
                || (self.phase == Phase::Connected
                    && (!self.permit.poll(elapsed, view)
                        || (self.ticket.is_some()
                            && !self.connection.as_ref().is_some_and(Connection::alive))))
            {
                self.close(Phase::Idle);
            }
        }
        if let Some((ticket, until)) = self.ticket
            && (!settings_visible || now >= until)
        {
            self.respond(self.generation, ticket, false, now, view);
        }

        // At most two buffered worker transitions, not an unbounded UI queue.
        for _ in 0..2 {
            let Some(task) = &self.task else { break };
            match task.events.try_recv() {
                Ok(Event::Listening) if self.phase == Phase::Starting => self.phase = Phase::Invite,
                Ok(Event::AwaitingPair) if self.phase == Phase::Invite => {
                    self.hide();
                    self.phase = Phase::Confirm;
                }
                Ok(Event::Paired(connection))
                    if self.phase == Phase::Pairing && settings_visible && connection.alive() =>
                {
                    if self.factory_scope {
                        self.factory_until = Some(now + GRANT_TTL);
                        self.connection = Some(connection);
                        self.send(Directive::Grant(wire::GrantRoster::FactoryOffline));
                        continue;
                    }
                    if self.uart_open_scope {
                        self.connection = Some(connection);
                        // L2 alone decides when the frozen draft is observable.
                        // sync_uart_open will advertise only when it is ready.
                        continue;
                    }
                    if self.uart_close_scope {
                        self.uart_close.until = Some(now + GRANT_TTL);
                        self.connection = Some(connection);
                        self.send(Directive::Grant(wire::GrantRoster::UartIdleClose));
                        continue;
                    }
                    if self.gh_link_scope {
                        // Candidate list and exact view were revalidated above.
                        self.gh_link_until = Some(now + GRANT_TTL);
                        self.connection = Some(connection);
                        self.send(Directive::Grant(wire::GrantRoster::GhRpcLinkStatus));
                        continue;
                    }
                    if self.rehearsal_scope {
                        self.connection = Some(connection);
                        self.rehearsal.pairing = true;
                        continue;
                    }
                    if self.capture_scope {
                        self.connection = Some(connection);
                        self.capture_pair = true;
                        continue;
                    }
                    let elapsed = self.elapsed(now);
                    let permit =
                        self.published_target
                            .ok_or(Rejected::StaleTarget)
                            .and_then(|target| {
                                self.permit.issue_frozen(target, self.frozen, elapsed, view)
                            });
                    if let Ok(epoch) = permit {
                        self.epoch = Some(epoch);
                        self.connection = Some(connection);
                        self.send(Directive::Grant(
                            wire::ChartRoster::with_statistics(self.frozen.is_some()).into(),
                        ));
                    } else {
                        self.close(Phase::Idle);
                    }
                }
                Ok(Event::Ready)
                    if self.phase == Phase::Pairing
                        && settings_visible
                        && (self.epoch.is_some()
                            || self.factory_until.is_some()
                            || self.capture_grant.is_some()
                            || self.rehearsal.grant.is_some()
                            || self.gh_link_until.is_some()
                            || self.uart_close.until.is_some()
                            || self.uart_open.offered)
                        && self.connection.as_ref().is_some_and(Connection::alive) =>
                {
                    self.phase = Phase::Connected;
                }
                Ok(Event::FactoryAction(call))
                    if self.phase == Phase::Connected && self.factory_scope && settings_visible =>
                {
                    self.factory_action(call, now);
                }
                Ok(Event::UartOpenAction(call))
                    if self.phase == Phase::Connected
                        && self.uart_open_scope
                        && settings_visible
                        && self.uart_open.action.is_none()
                        && self.uart_open.consent.is_none() =>
                {
                    self.uart_open.action = Some(call);
                }
                Ok(Event::UartCloseAction)
                    if self.phase == Phase::Connected
                        && self.uart_close_scope
                        && !self.uart_close.action
                        && !self.uart_close_waiting()
                        && !self.uart_close_replying() =>
                {
                    self.uart_close.action = true;
                }
                Ok(Event::TerminalDone) if self.uart_close_replying() => {
                    self.close(Phase::Idle);
                    break;
                }
                Ok(Event::GhLinkAction)
                    if self.gh_link_live(settings_visible, now)
                        && !self.gh_link_action
                        && self.gh_link_prompt.is_none() =>
                {
                    self.gh_link_action = true;
                }
                Ok(Event::RehearsalAction(call))
                    if self.rehearsal_live(settings_visible, now)
                        && self.rehearsal.action.is_none()
                        && self.rehearsal.prompt.is_none() =>
                {
                    self.rehearsal.action = Some(call);
                }
                Ok(Event::CaptureAction(call))
                    if self.phase == Phase::Connected
                        && self.capture_scope
                        && settings_visible
                        && self.capture_action.is_none()
                        && self.capture_prompt.is_none() =>
                {
                    self.capture_action = Some(call);
                }
                Ok(Event::Action(call))
                    if self.phase == Phase::Connected && self.scope() == NativeScope::Chart =>
                {
                    let elapsed = self.elapsed(now);
                    let result = if matches!(call, Call::Pause { .. }) && !settings_visible {
                        Err(Rejected::InvalidTicket)
                    } else {
                        self.epoch
                            .ok_or(Rejected::Unauthorized)
                            .and_then(|epoch| self.permit.call(epoch, call, elapsed, view))
                    };
                    if let Ok(Reply::AwaitingApproval(ticket)) = result {
                        self.ticket = Some((ticket, now + PAUSE_DECISION));
                    } else if let Some(body) = reply(result) {
                        self.send(Directive::Answer(body));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Ok(Event::Closed) | Err(mpsc::TryRecvError::Disconnected) => {
                    if let Some(epoch) = self.epoch {
                        self.permit.transport_lost(epoch);
                    }
                    self.close(Phase::Failed);
                }
                _ => self.close(Phase::Failed),
            }
        }
        // Process any already delivered terminal receipt before applying the
        // deadline, while still bounding a worker that never settles.
        if self.uart_close.reply_by.is_some_and(|until| now >= until) {
            self.close(Phase::Failed);
        }
        candidates_changed
            || old != (self.phase, self.selected, self.waiting(), self.reveal_until)
            || old_factory != (self.factory_status(), self.factory_pending())
    }

    pub(crate) fn uart_open_selected(&self) -> Option<UartOpenChoice> {
        self.uart_open.selected
    }

    pub(crate) fn uart_open_options(&self) -> Vec<(UartOpenChoice, String)> {
        self.uart_open_choices
            .iter()
            .enumerate()
            .map(|(index, draft)| {
                (
                    UartOpenChoice {
                        epoch: self.uart_open_revision,
                        index,
                    },
                    uart_open_label(draft),
                )
            })
            .collect()
    }

    pub(crate) fn uart_open_label(&self) -> Option<String> {
        self.uart_open_draft().map(uart_open_label)
    }

    pub(crate) fn uart_open_waiting(&self) -> bool {
        self.uart_open.consent.is_some()
    }

    pub(crate) fn uart_open_status(&self) -> wire::UartOpenStatus {
        self.uart_open.status.unwrap_or(wire::UartOpenStatus::Idle)
    }

    fn uart_open_focused(&self) -> bool {
        self.uart_open
            .focus
            .as_ref()
            .is_some_and(|focus| focus.load(Ordering::Acquire))
    }

    fn uart_open_draft(&self) -> Option<&ConnectParams> {
        let choice = self.uart_open_selected()?;
        (choice.epoch != 0 && choice.epoch == self.uart_open_revision)
            .then(|| self.uart_open_choices.get(choice.index))
            .flatten()
    }

    fn refresh_uart_open(&mut self, choices: &[ConnectParams]) -> bool {
        if self.task.is_some() {
            if self.uart_open_scope && self.uart_open_draft().is_none_or(|c| !choices.contains(c)) {
                self.close(Phase::Idle);
                return true;
            }
            return false;
        }
        if self.uart_open_choices == choices {
            return false;
        }
        self.uart_open_choices.clear();
        self.uart_open.selected = None;
        // No wrap or reuse of a GPUI menu selection ID.
        if let Some(revision) = self.uart_open_revision.checked_add(1) {
            self.uart_open_revision = revision;
            if self.uart_open_scope {
                self.uart_open_choices.extend_from_slice(choices);
            }
        }
        true
    }

    pub(crate) fn select_uart_open(&mut self, choice: UartOpenChoice) {
        if self.enabled
            && self.uart_open_scope
            && self.task.is_none()
            && choice.epoch == self.uart_open_revision
            && self.uart_open_choices.get(choice.index).is_some()
        {
            self.uart_open.selected = Some(choice);
        }
    }

    pub(crate) fn take_uart_open_receipt(&mut self) -> Option<McpUartOpened> {
        self.uart_open_receipt.take()
    }

    fn sync_uart_open(&mut self, service: &mut AppService, visible: bool, now: Instant) -> bool {
        service.settle_mcp_uart_open(now);
        let Some(grant) = self.uart_open.grant.as_ref() else {
            return false;
        };
        let active = visible
            && self.uart_open_focused()
            && self.uart_open_draft().is_some()
            && self.connection.as_ref().is_none_or(Connection::alive);
        if !active {
            service.revoke_mcp_uart_open(grant, now);
            self.close(Phase::Idle);
            return true;
        }
        let before = (
            self.uart_open_status(),
            self.uart_open_waiting(),
            self.uart_open.offered,
        );
        let Ok((state, opened)) =
            service.poll_mcp_uart_open(grant, self.uart_open.revision, active, now)
        else {
            self.close(Phase::Failed);
            return true;
        };
        if let Some(opened) = opened {
            self.uart_open_receipt = Some(opened);
        }
        self.uart_open.status = Some(match state {
            McpUartOpenState::Observing | McpUartOpenState::ReadyForApproval => {
                wire::UartOpenStatus::Idle
            }
            McpUartOpenState::Opening => wire::UartOpenStatus::Opening,
            McpUartOpenState::Opened => wire::UartOpenStatus::Opened,
            McpUartOpenState::Failed => wire::UartOpenStatus::Failed,
            McpUartOpenState::Cancelled => wire::UartOpenStatus::Cancelled,
            McpUartOpenState::TimedOut => wire::UartOpenStatus::TimedOut,
        });
        if !self.uart_open.offered
            && matches!(
                state,
                McpUartOpenState::Failed | McpUartOpenState::Cancelled | McpUartOpenState::TimedOut
            )
        {
            self.close(Phase::Failed);
            return true;
        }
        if self.phase == Phase::Pairing
            && self.connection.is_some()
            && !self.uart_open.offered
            && state == McpUartOpenState::ReadyForApproval
        {
            self.uart_open.offered = true;
            self.send(Directive::Grant(wire::GrantRoster::UartDraftOpen));
            return true;
        }
        if !matches!(
            state,
            McpUartOpenState::Observing | McpUartOpenState::ReadyForApproval
        ) && self.uart_open.consent.take().is_some()
        {
            self.send(Directive::Answer(uart_open_request_receipt(
                self.uart_open_status(),
            )));
            return true;
        }
        if let Some(action) = self.uart_open.action.take() {
            let body = match action {
                UartOpenCall::Status => wire::ReplyBody::UartOpen(self.uart_open_status()),
                UartOpenCall::Request if self.uart_open.spent => {
                    wire::ReplyBody::Refused(wire::Refusal::Unauthorized)
                }
                UartOpenCall::Request => {
                    self.uart_open.spent = true;
                    match service.prepare_mcp_uart_open(grant, self.uart_open.revision, active, now)
                    {
                        Ok(consent) => {
                            self.uart_open.consent = Some(consent);
                            return true;
                        }
                        Err(reason) => wire::ReplyBody::Refused(uart_open_refusal(reason)),
                    }
                }
            };
            self.send(Directive::Answer(body));
        }
        before
            != (
                self.uart_open_status(),
                self.uart_open_waiting(),
                self.uart_open.offered,
            )
    }

    fn respond_uart_open(
        &mut self,
        service: &mut AppService,
        generation: u64,
        window: gpui_kit::WindowId,
        allow: bool,
        visible: bool,
        now: Instant,
    ) {
        if self.generation != generation
            || !self.uart_open_scope
            || self.phase != Phase::Connected
            || self.uart_open.window != Some(window)
        {
            return;
        }
        let Some(consent) = self.uart_open.consent.take() else {
            return;
        };
        let Some(grant) = self.uart_open.grant.as_ref() else {
            return;
        };
        let Some((focus, connection)) = self.uart_open.focus.clone().zip(self.connection.clone())
        else {
            self.close(Phase::Idle);
            return;
        };
        let live = move || {
            focus.load(Ordering::Acquire) && connection.alive() && focus.load(Ordering::Acquire)
        };
        if !visible || !live() || self.uart_open_draft().is_none() {
            service.revoke_mcp_uart_open(grant, now);
            self.close(Phase::Idle);
            return;
        }
        let body = match service.approve_mcp_uart_open(
            grant,
            consent,
            allow,
            self.uart_open.revision,
            live,
            now,
        ) {
            Ok(()) if allow => {
                self.uart_open.status = Some(wire::UartOpenStatus::Opening);
                uart_open_request_receipt(wire::UartOpenStatus::Opening)
            }
            Ok(()) | Err(McpUartOpenRefusal::Cancelled) => {
                self.uart_open.status = Some(wire::UartOpenStatus::Cancelled);
                uart_open_request_receipt(wire::UartOpenStatus::Cancelled)
            }
            Err(reason) => wire::ReplyBody::Refused(uart_open_refusal(reason)),
        };
        self.send(Directive::Answer(body));
    }

    fn finish_uart_close(&mut self, body: wire::ReplyBody, now: Instant) {
        if self.uart_close_replying() {
            return;
        }
        self.uart_close.prompt = None;
        self.uart_close.action = false;
        self.uart_close.reply_by = Some(now + REPLY_TTL * 2);
        self.send(Directive::FinalAnswer(body));
    }

    fn sync_uart_close(&mut self, service: &AppService, visible: bool, now: Instant) -> bool {
        if self.phase != Phase::Connected || !self.uart_close_scope || self.uart_close_replying() {
            return false;
        }
        if !self.connection.as_ref().is_some_and(Connection::alive) {
            self.close(Phase::Idle);
            return true;
        }
        let requested = self.uart_close.action || self.uart_close_waiting();
        let target = self
            .uart_close
            .target
            .filter(|target| service.mcp_uart_close_is_current(target.binding, target.key));
        let expired = self.uart_close.until.is_none_or(|until| now >= until)
            || self
                .uart_close
                .prompt
                .as_ref()
                .is_some_and(|(_, until)| now >= *until);
        if !visible || target.is_none() || expired {
            if requested {
                let reason = if !visible || expired {
                    wire::Refusal::Cancelled
                } else {
                    wire::Refusal::Stale
                };
                self.finish_uart_close(wire::ReplyBody::Refused(reason), now);
            } else {
                self.close(Phase::Idle);
            }
            return true;
        }
        if std::mem::take(&mut self.uart_close.action)
            && let Some(target) = target
        {
            match service.request_mcp_uart_close(target.binding, target.key) {
                Ok(consent) => self.uart_close.prompt = Some((consent, now + PAUSE_DECISION)),
                Err(reason) => self.finish_uart_close(uart_close_refusal(reason), now),
            }
            return true;
        }
        false
    }

    fn respond_uart_close(
        &mut self,
        service: &mut AppService,
        generation: u64,
        allow: bool,
        visible: bool,
    ) {
        if self.generation != generation || !self.uart_close_scope || self.phase != Phase::Connected
        {
            return;
        }
        let Some((consent, until)) = self.uart_close.prompt.take() else {
            return;
        };
        let now = Instant::now();
        if !self.connection.as_ref().is_some_and(Connection::alive) {
            self.close(Phase::Idle);
            return;
        }
        let result = if !allow
            || !visible
            || now >= until
            || self.uart_close.until.is_none_or(|end| now >= end)
        {
            wire::ReplyBody::Refused(wire::Refusal::Cancelled)
        } else if self
            .uart_close
            .target
            .is_none_or(|target| !service.mcp_uart_close_is_current(target.binding, target.key))
        {
            wire::ReplyBody::Refused(wire::Refusal::Stale)
        } else {
            match service.approve_mcp_uart_close(consent) {
                Ok(()) => wire::ReplyBody::CloseRequested,
                Err(reason) => uart_close_refusal(reason),
            }
        };
        self.finish_uart_close(result, now);
    }

    fn gh_link_live(&self, visible: bool, now: Instant) -> bool {
        visible
            && self.gh_link_scope
            && self.phase == Phase::Connected
            && self.gh_link_until.is_some_and(|until| now < until)
            && self.connection.as_ref().is_some_and(Connection::alive)
            && self.published_target.is_some_and(|target| {
                gh_link_target(target)
                    && self
                        .candidates
                        .iter()
                        .any(|(candidate, _)| *candidate == target)
            })
    }

    fn sync_gh_link(&mut self, service: &AppService, visible: bool, now: Instant) -> bool {
        let was = (self.phase, self.gh_link_prompt());
        if self
            .gh_link_prompt
            .as_ref()
            .is_some_and(|prompt| now >= prompt.until)
        {
            // No side effect on timeout; simply drop the proprietary local receipt.
            self.gh_link_prompt = None;
            if self.gh_link_live(visible, now) {
                self.send(Directive::Answer(wire::ReplyBody::Refused(
                    wire::Refusal::Cancelled,
                )));
            } else {
                self.close(Phase::Idle);
            }
        }
        if std::mem::take(&mut self.gh_link_action) {
            if !self.gh_link_live(visible, now) {
                self.close(Phase::Idle);
            } else if self.gh_link_spent {
                self.send(Directive::Answer(wire::ReplyBody::Refused(
                    wire::Refusal::Unauthorized,
                )));
            } else if let (Some(target), Some(serial)) =
                (self.published_target, self.gh_link_serial.checked_add(1))
            {
                match service.request_mcp_gh_rpc_link_status(target.binding, target.key) {
                    Ok(consent) => {
                        self.gh_link_serial = serial;
                        self.gh_link_prompt = Some(GhLinkPrompt {
                            serial,
                            until: now + PAUSE_DECISION,
                            consent,
                        });
                    }
                    Err(reason) => self.send(Directive::Answer(gh_link_refusal(reason))),
                }
            } else {
                self.close(Phase::Failed);
            }
        }
        was != (self.phase, self.gh_link_prompt())
    }

    fn respond_gh_link(
        &mut self,
        service: &mut AppService,
        button: (u64, u64),
        approve: bool,
        visible_and_current: bool,
    ) {
        let (generation, serial) = button;
        if self.generation != generation || self.gh_link_prompt() != Some(serial) {
            return;
        }
        let Some(prompt) = self.gh_link_prompt.take() else {
            return;
        };
        let now = Instant::now();
        // Consumption precedes the final exact live pipe check, not an
        // eventual controller tick. L2 rechecks route, profile and epoch.
        if !self.gh_link_live(visible_and_current, now) {
            self.close(Phase::Idle);
            return;
        }
        let result = if !approve || now >= prompt.until {
            wire::ReplyBody::Refused(wire::Refusal::Cancelled)
        } else {
            match service.approve_mcp_gh_rpc_link_status(prompt.consent) {
                Ok(()) => {
                    self.gh_link_spent = true;
                    wire::ReplyBody::GhRpcLinkStatusQueued
                }
                Err(reason) => gh_link_refusal(reason),
            }
        };
        self.send(Directive::Answer(result));
    }

    pub(crate) fn rehearsal_status(&self) -> Option<RehearsalStatus> {
        self.rehearsal.status
    }

    pub(crate) fn rehearsal_prompt(&self) -> Option<(u64, RehearsalAction)> {
        self.rehearsal.prompt.as_ref().map(|p| (p.serial, p.action))
    }

    fn rehearsal_live(&self, visible: bool, now: Instant) -> bool {
        self.enabled
            && visible
            && self.rehearsal_scope
            && self.phase == Phase::Connected
            && self.rehearsal.until.is_some_and(|until| now < until)
            && self.rehearsal.grant.is_some()
            && self.connection.as_ref().is_some_and(Connection::alive)
    }

    fn settle_rehearsal(&mut self, service: &mut AppService, now: Instant) {
        if let Some(mut grant) = self.rehearsal.revoke.take() {
            service.revoke_mcp_automation_rehearsal(&mut grant, now);
        }
    }

    fn sync_rehearsal(&mut self, service: &mut AppService, visible: bool, now: Instant) -> bool {
        let previous = (self.phase, self.rehearsal.status, self.rehearsal_prompt());
        self.settle_rehearsal(service, now);
        if std::mem::take(&mut self.rehearsal.pairing) {
            if self.enabled
                && visible
                && self.rehearsal_scope
                && self.phase == Phase::Pairing
                && self.connection.as_ref().is_some_and(Connection::alive)
                && let Some(target) = self.published_target
                && let Some(until) = now.checked_add(GRANT_TTL)
                && let Ok(grant) =
                    service.grant_mcp_automation_rehearsal(target.binding, target.key, now)
            {
                self.rehearsal.grant = Some(grant);
                self.rehearsal.until = Some(until);
                self.rehearsal.status = Some(RehearsalStatus::Idle);
                self.send(Directive::Grant(wire::GrantRoster::UartWaitOnlyRehearsal));
            } else {
                self.close(Phase::Idle);
            }
        }
        if self.rehearsal.grant.is_some() && self.phase == Phase::Connected {
            if self.rehearsal_live(visible, now)
                && let Some(grant) = self.rehearsal.grant.as_mut()
                && let Ok(status) = service.mcp_automation_rehearsal_status(grant, now)
            {
                self.rehearsal.status = Some(status);
            } else {
                self.close(Phase::Idle);
            }
        }
        if let Some(prompt) = self.rehearsal.prompt.as_ref()
            && now >= prompt.until
        {
            self.respond_rehearsal(
                service,
                (self.generation, prompt.serial),
                false,
                visible,
                now,
            );
        }
        if let Some(call) = self.rehearsal.action.take() {
            self.rehearsal_call(service, call, visible, now);
        }
        self.settle_rehearsal(service, now);
        previous != (self.phase, self.rehearsal.status, self.rehearsal_prompt())
    }

    fn rehearsal_call(
        &mut self,
        service: &mut AppService,
        call: RehearsalCall,
        visible: bool,
        now: Instant,
    ) {
        if !self.rehearsal_live(visible, now) {
            self.close(Phase::Idle);
            return;
        }
        let rehears = &mut self.rehearsal;
        let Some(grant) = rehears.grant.as_mut() else {
            return;
        };
        match call {
            RehearsalCall::Status => {
                let response =
                    rehearsal_reply(service.mcp_automation_rehearsal_status(grant, now), None);
                self.send(Directive::Answer(response));
            }
            RehearsalCall::Change(action) => {
                let Some(serial) = rehears.serial.checked_add(1) else {
                    self.close(Phase::Failed);
                    return;
                };
                match service.prepare_mcp_automation_rehearsal(grant, action, now) {
                    Ok(consent) => {
                        rehears.serial = serial;
                        rehears.prompt = Some(RehearsalPrompt {
                            serial,
                            action,
                            until: now + PAUSE_DECISION,
                            consent,
                        });
                    }
                    Err(reason) => self.send(Directive::Answer(rehearsal_reply(
                        Err(reason),
                        Some(action),
                    ))),
                }
            }
        }
    }

    fn respond_rehearsal(
        &mut self,
        service: &mut AppService,
        (generation, serial): (u64, u64),
        allow: bool,
        visible_current: bool,
        now: Instant,
    ) {
        if self.generation != generation
            || self.rehearsal_prompt().is_none_or(|(id, _)| id != serial)
        {
            return;
        }
        let Some(prompt) = self.rehearsal.prompt.take() else {
            return;
        };
        if !self.rehearsal_live(visible_current, now) {
            self.close(Phase::Idle);
            self.settle_rehearsal(service, now);
            return;
        }
        let (Some(connection), Some(grant)) =
            (self.connection.as_ref(), self.rehearsal.grant.as_mut())
        else {
            return;
        };
        let result = service.finish_mcp_automation_rehearsal(
            grant,
            prompt.consent,
            allow && now < prompt.until,
            || connection.alive(),
            now,
        );
        if let Ok(status) = result {
            self.rehearsal.status = Some(status);
        }
        self.send(Directive::Answer(rehearsal_reply(
            result,
            Some(prompt.action),
        )));
        self.settle_rehearsal(service, now);
    }

    fn capture_live(&self, visible: bool, root: Option<&Path>) -> bool {
        visible
            && self.capture_scope
            && self.phase == Phase::Connected
            && self.connection.as_ref().is_some_and(Connection::alive)
            && self.capture_grant.is_some()
            && self.capture_root.as_deref() == root
            && self.published_target.is_some()
    }

    fn settle_capture(&mut self, service: &mut AppService) {
        if let Some(grant) = self.revoke_capture.take() {
            service.revoke_mcp_uart_capture(&grant);
            self.capture_settling = true;
        }
        if self.capture_settling {
            self.capture_settling = service.settle_mcp_uart_capture();
        }
    }

    fn sync_capture(
        &mut self,
        service: &mut AppService,
        visible: bool,
        root: Option<&Path>,
        now: Instant,
    ) -> bool {
        let was = (self.phase, self.capture_status, self.capture_prompt());
        self.settle_capture(service);
        if self.capture_pair {
            self.capture_pair = false;
            // The worker may have dropped the authenticated pipe after its
            // paired event. Do not mint a service authority from old events.
            if visible
                && self.capture_scope
                && self.phase == Phase::Pairing
                && self.connection.as_ref().is_some_and(Connection::alive)
                && let (Some(target), Some(path)) = (self.published_target, root)
                && target.binding.transport == TransportType::Serial
                && !self.capture_settling
                && service.set_mcp_capture_root(Some(path)).is_ok()
                && let Ok(grant) = service.authorize_mcp_uart_capture(target.key, target.binding)
            {
                self.capture_grant = Some(grant);
                self.capture_root = Some(path.to_owned());
                self.capture_status = Some(McpCaptureStatus::Idle);
                self.send(Directive::Grant(wire::GrantRoster::UartCapture));
            } else {
                self.close(Phase::Failed);
            }
        }
        if self.capture_grant.is_some() && self.phase == Phase::Connected {
            if !self.capture_live(visible, root) {
                self.close(Phase::Idle);
            } else if let Some(grant) = self.capture_grant.as_ref() {
                if let Ok(status) = service.mcp_uart_capture_status(grant) {
                    self.capture_status = Some(status);
                } else {
                    self.close(Phase::Idle);
                }
            }
        }
        if let Some((serial, _)) = self.capture_prompt()
            && self
                .capture_prompt
                .as_ref()
                .is_some_and(|prompt| now >= prompt.until)
        {
            self.respond_capture(service, (self.generation, serial), false, visible, root);
        }
        if let Some(action) = self.capture_action.take() {
            self.request_capture(service, action, visible, root, now);
        }
        self.settle_capture(service);
        was != (self.phase, self.capture_status, self.capture_prompt())
    }

    fn request_capture(
        &mut self,
        service: &mut AppService,
        action: CaptureCall,
        visible: bool,
        root: Option<&Path>,
        now: Instant,
    ) {
        if !self.capture_live(visible, root) {
            self.close(Phase::Idle);
            return;
        }
        let Some(grant) = self.capture_grant.as_ref() else {
            return;
        };
        if matches!(action, CaptureCall::Status) {
            let body = service
                .mcp_uart_capture_status(grant)
                .map(capture_status_reply)
                .unwrap_or(wire::ReplyBody::Refused(wire::Refusal::Unauthorized));
            self.send(Directive::Answer(body));
            return;
        }
        if matches!(action, CaptureCall::Start) && self.capture_spent {
            self.send(Directive::Answer(wire::ReplyBody::Refused(
                wire::Refusal::Unauthorized,
            )));
            return;
        }
        let next = self.capture_prompt_serial.checked_add(1);
        let action = match action {
            CaptureCall::Stop => McpCaptureAction::Stop,
            _ => McpCaptureAction::Start,
        };
        if let Some(serial) = next
            && let Ok(consent) = service.request_mcp_uart_capture(grant, action)
        {
            self.capture_prompt_serial = serial;
            self.capture_prompt = Some(CapturePrompt {
                serial,
                until: now + PAUSE_DECISION,
                consent,
            });
        } else {
            self.send(Directive::Answer(wire::ReplyBody::Refused(
                wire::Refusal::Busy,
            )));
        }
    }

    fn respond_capture(
        &mut self,
        service: &mut AppService,
        button: (u64, u64),
        allow: bool,
        visible: bool,
        root: Option<&Path>,
    ) {
        let (generation, serial) = button;
        if self.generation != generation
            || self
                .capture_prompt
                .as_ref()
                .is_none_or(|prompt| prompt.serial != serial)
        {
            return;
        }
        // Consume the exact GUI prompt once, then do the last liveness check
        // immediately before the local service effect. Neither a cached
        // authorization nor dropping the token may authorize a start.
        let Some(prompt) = self.capture_prompt.take() else {
            return;
        };
        if !self.capture_live(visible, root) {
            self.close(Phase::Idle);
            return;
        }
        let Some(grant) = &self.capture_grant else {
            return;
        };
        let result = if allow && Instant::now() < prompt.until {
            let action = prompt.consent.action();
            if action == McpCaptureAction::Start {
                self.capture_spent = true;
                self.capture_settling = true;
            }
            service
                .confirm_mcp_uart_capture(grant, prompt.consent)
                .and_then(|()| service.mcp_uart_capture_status(grant))
                .map(|status| {
                    let consistent = matches!(
                        (action, status),
                        (_, McpCaptureStatus::Failed)
                            | (
                                McpCaptureAction::Start,
                                McpCaptureStatus::Starting | McpCaptureStatus::Active
                            )
                            | (
                                McpCaptureAction::Stop,
                                McpCaptureStatus::Draining | McpCaptureStatus::Finished
                            )
                    );
                    if consistent {
                        capture_status_reply(status)
                    } else {
                        wire::ReplyBody::Refused(wire::Refusal::Stale)
                    }
                })
                .unwrap_or(wire::ReplyBody::Refused(wire::Refusal::Unauthorized))
        } else {
            service.decline_mcp_uart_capture(grant, prompt.consent);
            wire::ReplyBody::Refused(wire::Refusal::Cancelled)
        };
        self.send(Directive::Answer(result));
    }
}

struct CheckedView<'a, T> {
    connection: Connection,
    view: &'a mut T,
}

impl<T: View> View for CheckedView<'_, T> {
    fn observe(&self, target: Target) -> Option<crate::mcp_live::Summary> {
        self.view.observe(target)
    }

    fn trace_current(&self, target: Target, trace: Trace) -> bool {
        self.view.trace_current(target, trace)
    }

    fn pause(
        &mut self,
        target: Target,
        revision: u64,
    ) -> Result<crate::mcp_live::Summary, Rejected> {
        // Final, synchronous and non-consuming check in the same GPUI
        // callback as CAS. A disconnect after the check cannot unapply a
        // local view change, but queued/stale availability is not authority.
        if !self.connection.alive() {
            return Err(Rejected::Unauthorized);
        }
        self.view.pause(target, revision)
    }
}

impl JanusApp {
    pub(crate) fn poll_local_mcp(&mut self) -> bool {
        let visible = self.route == Route::Settings && self.preferences.mcp_storage_visible();
        if !self.preferences.mcp_local.enabled() {
            self.service.settle_mcp_uart_open(Instant::now());
            self.preferences.mcp_local.settle_capture(&mut self.service);
            self.preferences
                .mcp_local
                .settle_rehearsal(&mut self.service, Instant::now());
            return false;
        }
        let root = self
            .preferences
            .mcp_local
            .capture_scope()
            .then(|| self.preferences.applied().storage_root())
            .flatten();
        let now = Instant::now();
        let close_choices = if self.preferences.mcp_local.uart_close_scope {
            self.devices
                .iter()
                .filter(|device| device.connected)
                .filter_map(|device| {
                    let binding = self.service.stream_binding(device.device_id).ok()?;
                    let key = self.service.session_key(device.device_id)?;
                    self.service
                        .mcp_uart_close_is_current(binding, key)
                        .then(|| (UartCloseTarget { binding, key }, device.port_name.clone()))
                })
                .collect()
        } else {
            Vec::new()
        };
        let close_choices_changed = self.preferences.mcp_local.refresh_uart_close(close_choices);
        let open_choices = if self.preferences.mcp_local.uart_open_scope {
            self.service.settings().recent_connections()
        } else {
            &[]
        };
        let open_choices_changed = self.preferences.mcp_local.refresh_uart_open(open_choices);
        let mut fresh = self.plot_workspace.mcp_candidates(&self.service);
        if self.preferences.mcp_local.gh_link_scope() {
            filter_gh_link_candidates(&self.service, &mut fresh);
        }
        if self.preferences.mcp_local.rehearsal_scope {
            fresh.retain(|(target, _)| rehearsal_target_current(&self.service, *target));
        }
        let traces = self
            .plot_workspace
            .mcp_traces(self.preferences.mcp_local.selected());
        let traces_changed = self.preferences.mcp_local.refresh_traces(traces);
        let changed = {
            let mut view = self.plot_workspace.mcp_view(&self.service);
            self.preferences
                .mcp_local
                .poll(fresh, visible, now, &mut view)
        };
        let link_changed = self
            .preferences
            .mcp_local
            .sync_gh_link(&self.service, visible, now);
        let close_changed = self
            .preferences
            .mcp_local
            .sync_uart_close(&self.service, visible, now);
        let open_changed =
            self.preferences
                .mcp_local
                .sync_uart_open(&mut self.service, visible, now);
        let rehearsal_changed =
            self.preferences
                .mcp_local
                .sync_rehearsal(&mut self.service, visible, now);
        self.preferences
            .mcp_local
            .sync_capture(&mut self.service, visible, root.as_deref(), now)
            || rehearsal_changed
            || close_changed
            || close_choices_changed
            || open_choices_changed
            || open_changed
            || link_changed
            || changed
            || traces_changed
    }

    pub(crate) fn start_local_mcp_uart_open(
        &mut self,
        choice: UartOpenChoice,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<JanusApp>,
    ) {
        let visible = self.route == Route::Settings && self.preferences.mcp_storage_visible();
        let state = &mut self.preferences.mcp_local;
        if !visible
            || !window.is_window_active()
            || !state.enabled
            || !state.uart_open_scope
            || state.task.is_some()
            || state.uart_open_selected() != Some(choice)
            || state.uart_open_receipt.is_some()
        {
            return;
        }
        let Some(draft) = state.uart_open_draft().cloned() else {
            return;
        };
        if !self
            .service
            .settings()
            .recent_connections()
            .contains(&draft)
        {
            return;
        }
        let Some(revision) = state.uart_open_attempt.checked_add(1) else {
            state.close(Phase::Failed);
            return;
        };
        state.uart_open_attempt = revision;
        let now = Instant::now();
        let Ok(grant) = self
            .service
            .capture_mcp_uart_open_draft(draft, revision, now)
        else {
            state.close(Phase::Failed);
            return;
        };
        state.start_task(None, None, now);
        if state.phase == Phase::Starting {
            let focus = Arc::new(AtomicBool::new(true));
            let observer = focus.clone();
            state.uart_open.activation =
                Some(cx.observe_window_activation(window, move |_, window, _| {
                    if !window.is_window_active() {
                        // Losing focus permanently revokes this attempt.
                        observer.store(false, Ordering::Release);
                    }
                }));
            state.uart_open.window = Some(window.window_handle().window_id());
            state.uart_open.focus = Some(focus);
            state.uart_open.revision = revision;
            state.uart_open.grant = Some(grant);
        }
    }

    pub(crate) fn respond_local_mcp_uart_open(
        &mut self,
        generation: u64,
        allow: bool,
        window: &gpui_kit::Window,
    ) {
        let visible = self.route == Route::Settings
            && self.preferences.mcp_storage_visible()
            && window.is_window_active();
        self.preferences.mcp_local.respond_uart_open(
            &mut self.service,
            generation,
            window.window_handle().window_id(),
            allow,
            visible,
            Instant::now(),
        );
    }

    pub(crate) fn start_local_mcp_uart_close(&mut self, target: UartCloseTarget) {
        if self.route == Route::Settings && self.preferences.mcp_storage_visible() {
            self.preferences
                .mcp_local
                .start_uart_close(target, &self.service, Instant::now());
        }
    }

    pub(crate) fn respond_local_mcp_uart_close(&mut self, generation: u64, allow: bool) {
        let visible = self.route == Route::Settings && self.preferences.mcp_storage_visible();
        self.preferences.mcp_local.respond_uart_close(
            &mut self.service,
            generation,
            allow,
            visible,
        );
    }

    pub(crate) fn stop_local_mcp(&mut self, generation: u64) {
        self.preferences.mcp_local.stop(generation);
        self.service.settle_mcp_uart_open(Instant::now());
        self.preferences.mcp_local.settle_capture(&mut self.service);
        self.preferences
            .mcp_local
            .settle_rehearsal(&mut self.service, Instant::now());
    }

    pub(crate) fn respond_local_mcp_capture(&mut self, generation: u64, serial: u64, allow: bool) {
        let visible = self.route == Route::Settings
            && self.preferences.mcp_storage_visible()
            && self
                .preferences
                .mcp_local
                .published_target
                .is_some_and(|target| {
                    self.plot_workspace
                        .mcp_view(&self.service)
                        .observe(target)
                        .is_some()
                });
        let root = self.preferences.applied().storage_root();
        self.preferences.mcp_local.respond_capture(
            &mut self.service,
            (generation, serial),
            allow,
            visible,
            root.as_deref(),
        );
        self.preferences.mcp_local.settle_capture(&mut self.service);
    }

    pub(crate) fn respond_local_mcp_rehearsal(
        &mut self,
        generation: u64,
        serial: u64,
        allow: bool,
    ) {
        let visible_current = self.route == Route::Settings
            && self.preferences.mcp_storage_visible()
            && self
                .preferences
                .mcp_local
                .published_target
                .is_some_and(|target| {
                    rehearsal_target_current(&self.service, target)
                        && self
                            .plot_workspace
                            .mcp_view(&self.service)
                            .observe(target)
                            .is_some()
                });
        self.preferences.mcp_local.respond_rehearsal(
            &mut self.service,
            (generation, serial),
            allow,
            visible_current,
            Instant::now(),
        );
    }

    pub(crate) fn start_local_mcp(&mut self, target: Target) {
        if self.route == Route::Settings
            && self.preferences.mcp_storage_visible()
            && (!self.preferences.mcp_local.rehearsal_scope
                || rehearsal_target_current(&self.service, target))
            && (!self.preferences.mcp_local.gh_link_scope()
                || self
                    .service
                    .mcp_gh_rpc_link_status_is_current(target.binding, target.key))
        {
            let view = self.plot_workspace.mcp_view(&self.service);
            self.preferences
                .mcp_local
                .start(target, Instant::now(), &view);
        }
    }

    pub(crate) fn respond_local_mcp_gh_link(
        &mut self,
        generation: u64,
        serial: u64,
        approve: bool,
    ) {
        let visible_and_current = self.route == Route::Settings
            && self.preferences.mcp_storage_visible()
            && self
                .preferences
                .mcp_local
                .published_target
                .is_some_and(|target| {
                    self.plot_workspace
                        .mcp_view(&self.service)
                        .observe(target)
                        .is_some()
                        && self
                            .service
                            .mcp_gh_rpc_link_status_is_current(target.binding, target.key)
                });
        self.preferences.mcp_local.respond_gh_link(
            &mut self.service,
            (generation, serial),
            approve,
            visible_and_current,
        );
    }

    pub(crate) fn respond_local_mcp(&mut self, generation: u64, ticket: Ticket, allow: bool) {
        if self.route == Route::Settings && self.preferences.mcp_storage_visible() {
            let mut view = self.plot_workspace.mcp_view(&self.service);
            self.preferences.mcp_local.respond(
                generation,
                ticket,
                allow,
                Instant::now(),
                &mut view,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_disabled_and_exact_explicit_runtime_arg() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        let state = Desktop::default();
        assert!(!state.enabled());
        assert_eq!(state.phase(), Phase::Idle);
        assert!(!requested(args(&["janus-ui.exe"])));
        assert!(!requested(args(&[
            "janus-ui.exe",
            "--local-mcp-preview=yes"
        ])));
        assert!(requested(args(&["janus-ui.exe", "--local-mcp-preview"])));
    }

    #[test]
    fn rehearsal_scope_requires_fresh_explicit_uart_selection_and_service_authority() {
        let mut desktop = Desktop::default();
        desktop.enable(true);
        let tcp = crate::mcp_live::tests::target(7, 11, 13);
        let uart = Target {
            binding: StreamBinding {
                transport: TransportType::Serial,
                ..tcp.binding
            },
            ..tcp
        };
        desktop.candidates = vec![(tcp, "tcp".into()), (uart, "synthetic only".into())];
        desktop.select(tcp);
        desktop.select_scope(NativeScope::UartWaitOnlyRehearsal);
        assert!(desktop.scope() == NativeScope::UartWaitOnlyRehearsal);
        assert!(desktop.selected().is_none());
        desktop.select(tcp);
        assert!(desktop.selected().is_none());
        desktop.select(uart);
        assert!(desktop.selected() == Some(uart));
        let mut app = AppService::new();
        let now = Instant::now();
        assert!(!rehearsal_target_current(&app, uart));
        assert!(
            app.grant_mcp_automation_rehearsal(uart.binding, uart.key, now)
                .is_err()
        );
    }

    #[test]
    fn rehearsal_actions_are_distinct_and_never_acknowledge_a_wrong_phase() {
        use RehearsalAction::{Start, Stop};
        use RehearsalStatus::{Completed, Idle, Running, Stopped};
        assert!(matches!(
            request_event(wire::RequestBody::UartRehearsalStart),
            Event::RehearsalAction(RehearsalCall::Change(Start))
        ));
        assert!(matches!(
            request_event(wire::RequestBody::UartRehearsalStop),
            Event::RehearsalAction(RehearsalCall::Change(Stop))
        ));
        assert!(matches!(
            request_event(wire::RequestBody::UartRehearsalStatus),
            Event::RehearsalAction(RehearsalCall::Status)
        ));
        assert_eq!(
            rehearsal_reply(Ok(Idle), Some(Start)),
            wire::ReplyBody::Refused(wire::Refusal::Stale)
        );
        assert_eq!(
            rehearsal_reply(Ok(Running), Some(Stop)),
            wire::ReplyBody::Refused(wire::Refusal::Stale)
        );
        assert_eq!(
            rehearsal_reply(Ok(Completed), None),
            wire::ReplyBody::UartRehearsal(wire::UartRehearsalStatus::Completed)
        );
        assert_eq!(
            rehearsal_reply(Ok(Stopped), Some(Stop)),
            wire::ReplyBody::UartRehearsal(wire::UartRehearsalStatus::Stopped)
        );
        assert_eq!(
            rehearsal_reply(Err(RehearsalRefusal::Cancelled), Some(Start)),
            wire::ReplyBody::Refused(wire::Refusal::Cancelled)
        );
    }

    #[test]
    fn uart_capture_scope_never_falls_back_to_tcp_or_factory() {
        let now = Instant::now();
        let tcp = crate::mcp_live::tests::target(9, 2, 3);
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.candidates = vec![(tcp, "not UART".into())];
        desktop.select(tcp);
        desktop.select_scope(NativeScope::UartCapture);
        assert!(desktop.capture_scope());
        assert!(!desktop.factory_scope());
        assert_eq!(desktop.selected(), None);
        desktop.select(tcp);
        assert_eq!(desktop.selected(), None);
        let view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(tcp);
        desktop.start(tcp, now, &view);
        assert!(desktop.task.is_none());
        desktop.select_scope(NativeScope::Factory);
        assert!(desktop.factory_scope() && !desktop.capture_scope());
    }

    #[test]
    fn disabling_preview_requires_fresh_uart_waveform_selection() {
        let mut uart = crate::mcp_live::tests::target(9, 2, 3);
        uart.binding.transport = TransportType::Serial;
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.select_scope(NativeScope::UartCapture);
        desktop.candidates = vec![(uart, "UART waveform".into())];
        desktop.select(uart);
        assert_eq!(desktop.selected(), Some(uart));
        desktop.enable(false);
        desktop.enable(true);
        assert_eq!(desktop.selected(), None);
        assert_eq!(desktop.selected_trace(), None);
        assert!(desktop.candidates().is_empty());
        assert!(desktop.traces().is_empty());
        assert!(desktop.capture_grant.is_none());
    }

    #[test]
    fn capture_pair_synthetic_view_does_not_publish_a_uart_capture_roster() {
        let now = Instant::now();
        let mut target = crate::mcp_live::tests::target(9, 2, 3);
        target.binding.transport = TransportType::Serial;
        let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let (task, events, directives, stopped) = channel(now);
        let alive = Arc::new(AtomicBool::new(true));
        let mut desktop = Desktop {
            task: Some(task),
            phase: Phase::Pairing,
            enabled: true,
            capture_scope: true,
            generation: 1,
            published_target: Some(target),
            selected: Some(target),
            ..Desktop::default()
        };
        desktop.time_invitation(now);
        let candidates = vec![(target, "synthetic view".into())];
        events
            .send(Event::Paired(Connection::Fixture(alive)))
            .unwrap();
        desktop.poll(candidates, true, now, &mut view);
        assert!(desktop.capture_pair);
        assert!(directives.try_recv().is_err());
        let mut service = AppService::new();
        desktop.sync_capture(
            &mut service,
            true,
            Some(&std::env::temp_dir()),
            Instant::now(),
        );
        assert_eq!(desktop.phase, Phase::Failed);
        assert!(stopped.load(Ordering::Acquire));
        assert!(directives.try_recv().is_err());
    }

    #[test]
    fn link_status_scope_excludes_tcp_and_non_gh_uart() {
        let tcp = crate::mcp_live::tests::target(5, 3, 4);
        let mut uart = tcp;
        uart.binding.transport = TransportType::Serial;
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.candidates = vec![(tcp, "tcp".into()), (uart, "uart".into())];
        desktop.select(uart);
        desktop.select_scope(NativeScope::GhRpcLinkStatus);
        assert_eq!(desktop.selected(), None);
        desktop.select(tcp);
        desktop.select(uart);
        assert_eq!(desktop.selected(), None);
    }

    #[test]
    fn link_status_no_roster_or_request_on_owned_loopback_tcp_or_forged_uart() -> io::Result<()> {
        use std::{io::Read as _, net::TcpListener};
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let mut service = AppService::new();
        let id = service
            .connect_tcp(listener.local_addr()?)
            .map_err(io::Error::other)?;
        let (mut peer, _) = listener.accept()?;
        peer.set_nonblocking(true)?;
        let current = service.stream_binding(id).map_err(io::Error::other)?;
        let binding = service
            .bind_protocol(current, "gh-rpc", 1, None)
            .map_err(io::Error::other)?;
        let key = service.session_key(id).ok_or_else(denied)?;
        let tcp = Target {
            tab: 9,
            binding,
            key,
        };
        let fake_uart = Target {
            binding: janus_services::StreamBinding {
                transport: TransportType::Serial,
                ..binding
            },
            ..tcp
        };
        let now = Instant::now();
        for target in [tcp, fake_uart] {
            let (task, events, directives, stopped) = channel(now);
            let mut desktop = Desktop {
                enabled: true,
                gh_link_scope: true,
                phase: Phase::Pairing,
                selected: Some(target),
                published_target: Some(target),
                task: Some(task),
                ..Desktop::default()
            };
            desktop.time_invitation(now);
            let mut views = vec![(target, "untrusted test Document".into())];
            filter_gh_link_candidates(&service, &mut views);
            assert!(views.is_empty());
            let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
            events
                .send(Event::Paired(Connection::Fixture(Arc::new(
                    AtomicBool::new(true),
                ))))
                .unwrap();
            desktop.poll(views, true, now, &mut view);
            desktop.sync_gh_link(&service, true, now);
            assert_eq!(desktop.phase(), Phase::Idle);
            assert!(desktop.gh_link_prompt().is_none());
            assert!(stopped.load(Ordering::Acquire));
            assert!(directives.try_recv().is_err());
        }
        assert_eq!(
            peer.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(service.typed_status(binding).is_none());
        Ok(())
    }

    #[test]
    fn queued_link_prompt_event_is_discarded_when_the_pipe_dies() {
        let now = Instant::now();
        let mut target = crate::mcp_live::tests::target(9, 2, 3);
        target.binding.transport = TransportType::Serial;
        target.binding.protocol.id = "gh-rpc";
        let (task, _, directives, stopped) = channel(now);
        let mut desktop = Desktop {
            enabled: true,
            gh_link_scope: true,
            phase: Phase::Connected,
            gh_link_action: true,
            gh_link_until: Some(now + GRANT_TTL),
            selected: Some(target),
            published_target: Some(target),
            task: Some(task),
            candidates: vec![(target, "fixture".into())],
            connection: Some(Connection::Fixture(Arc::new(AtomicBool::new(false)))),
            ..Desktop::default()
        };
        let service = AppService::new();
        desktop.sync_gh_link(&service, true, now);
        assert!(desktop.gh_link_prompt().is_none());
        assert_eq!(desktop.phase(), Phase::Idle);
        assert!(stopped.load(Ordering::Acquire));
        assert!(directives.try_recv().is_err());
    }

    fn channel(
        now: Instant,
    ) -> (
        Task,
        SyncSender<Event>,
        Receiver<Directive>,
        Arc<AtomicBool>,
    ) {
        let (commands, read_commands) = mpsc::sync_channel(1);
        let (write_events, events) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let host = Arc::new(Mutex::new(Some(Host::new(now).unwrap())));
        (
            Task {
                commands,
                events,
                stop: stop.clone(),
                host,
            },
            write_events,
            read_commands,
            stop,
        )
    }

    #[test]
    fn desktop_pair_and_pause_cannot_skip_local_confirmation_or_survive_revocation() {
        let now = Instant::now();
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let choices = vec![(target, "local waveform".into())];
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.poll(choices.clone(), true, now, &mut view);
        desktop.select(target);
        let (task, events, decisions, stopped) = channel(now);
        desktop.task = Some(task);
        desktop.phase = Phase::Starting;
        desktop.time_invitation(now);
        desktop.generation = 3;
        desktop.published_target = Some(target);

        events.send(Event::Listening).unwrap();
        events.send(Event::AwaitingPair).unwrap();
        desktop.poll(choices.clone(), true, now, &mut view);
        assert_eq!(desktop.phase(), Phase::Confirm);
        desktop.confirm(2);
        assert!(decisions.try_recv().is_err());
        desktop.confirm(3);
        assert!(matches!(decisions.try_recv(), Ok(Directive::Pair)));
        events
            .send(Event::Paired(Connection::Fixture(Arc::new(
                AtomicBool::new(true),
            ))))
            .unwrap();
        desktop.poll(choices.clone(), true, now, &mut view);
        assert_eq!(desktop.phase(), Phase::Pairing);
        assert!(
            matches!(decisions.try_recv(), Ok(Directive::Grant(roster)) if !roster.has_statistics())
        );
        events.send(Event::Ready).unwrap();
        desktop.poll(choices.clone(), true, now, &mut view);
        assert_eq!(desktop.phase(), Phase::Connected);

        events
            .send(Event::Action(Call::Pause {
                expected_revision: 0,
            }))
            .unwrap();
        desktop.poll(choices.clone(), false, now, &mut view);
        assert!(matches!(
            decisions.try_recv(),
            Ok(Directive::Answer(wire::ReplyBody::Refused(
                wire::Refusal::Cancelled
            )))
        ));
        assert!(!view.observe(target).unwrap().paused);

        events
            .send(Event::Action(Call::Pause {
                expected_revision: 0,
            }))
            .unwrap();
        desktop.poll(choices, true, now, &mut view);
        let ticket = desktop.waiting().unwrap();
        assert!(!view.observe(target).unwrap().paused);
        desktop.stop(3);
        desktop.respond(3, ticket, true, now, &mut view);
        assert!(stopped.load(Ordering::Acquire));
        assert!(!view.observe(target).unwrap().paused);
    }

    #[test]
    fn lost_target_cancels_invitation_without_opening_or_replacing_a_session() {
        let now = Instant::now();
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let wrong = crate::mcp_live::tests::target(1, 3, 3);
        let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.poll(vec![(target, "view".into())], true, now, &mut view);
        desktop.select(wrong);
        desktop.start(wrong, now, &view);
        assert!(desktop.task.is_none());

        let (task, _, _, stopped) = channel(now);
        desktop.task = Some(task);
        desktop.phase = Phase::Starting;
        desktop.time_invitation(now);
        desktop.published_target = Some(wrong);
        desktop.poll(vec![], true, now, &mut view);
        assert_eq!(desktop.phase(), Phase::Idle);
        assert!(stopped.load(Ordering::Acquire));
    }

    #[test]
    fn uart_open_choices_are_explicit_and_stale_snapshot_indexes_cannot_retarget() {
        let mut desktop = Desktop::default();
        desktop.enable(true);
        desktop.select_scope(NativeScope::UartDraftOpen);
        let a = ConnectParams {
            port_name: "COM71".into(),
            baud_rate: 9600,
            ..Default::default()
        };
        let b = ConnectParams {
            port_name: "COM71".into(),
            baud_rate: 9600,
            flow_control: janus_services::SerialFlowControl::RtsCts,
            ..Default::default()
        };
        assert!(desktop.refresh_uart_open(&[a.clone(), b.clone()]));
        assert!(desktop.uart_open_selected().is_none());
        let choice = desktop.uart_open_options()[0].0;
        desktop.select_uart_open(choice);
        assert_eq!(desktop.uart_open_draft(), Some(&a));
        assert!(desktop.refresh_uart_open(std::slice::from_ref(&b)));
        assert!(desktop.uart_open_selected().is_none());
        desktop.select_uart_open(choice);
        assert!(desktop.uart_open_draft().is_none());
        let choice = desktop.uart_open_options()[0].0;
        desktop.select_uart_open(choice);
        assert_eq!(desktop.uart_open_draft(), Some(&b));
        desktop.select_scope(NativeScope::Chart);
        desktop.select_scope(NativeScope::UartDraftOpen);
        assert!(desktop.uart_open_draft().is_none());
    }

    #[test]
    fn uart_open_never_offers_unobserved_draft_and_cancels_on_focus_or_route_loss() {
        let now = Instant::now();
        let target = crate::mcp_live::tests::target(9, 2, 3);
        let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        for focus_lost in [false, true] {
            let (task, events, directives, stopped) = channel(now);
            let focus = Arc::new(AtomicBool::new(true));
            let mut desktop = Desktop {
                enabled: true,
                task: Some(task),
                phase: Phase::Pairing,
                uart_open_scope: true,
                uart_open: UartOpen {
                    focus: Some(focus.clone()),
                    ..UartOpen::default()
                },
                ..Desktop::default()
            };
            desktop.time_invitation(now);
            events
                .send(Event::Paired(Connection::Fixture(Arc::new(
                    AtomicBool::new(true),
                ))))
                .unwrap();
            desktop.poll(Vec::new(), true, now, &mut view);
            assert_eq!(desktop.phase(), Phase::Pairing);
            assert!(!desktop.uart_open.offered);
            assert!(directives.try_recv().is_err());
            if focus_lost {
                focus.store(false, Ordering::Release);
            }
            desktop.poll(Vec::new(), focus_lost, now, &mut view);
            assert_eq!(desktop.phase(), Phase::Idle);
            assert!(stopped.load(Ordering::Acquire));
            assert!(directives.try_recv().is_err());
        }
    }

    #[test]
    fn uart_open_request_replies_never_use_status_payload() {
        use wire::{Refusal, ReplyBody, UartOpenStatus};
        assert_eq!(
            uart_open_request_receipt(UartOpenStatus::Opening),
            ReplyBody::OpenRequested
        );
        assert_eq!(
            uart_open_request_receipt(UartOpenStatus::Cancelled),
            ReplyBody::Refused(Refusal::Cancelled)
        );
        assert_eq!(
            uart_open_request_receipt(UartOpenStatus::TimedOut),
            ReplyBody::Refused(Refusal::Cancelled)
        );
        assert!(matches!(
            uart_open_request_receipt(UartOpenStatus::Failed),
            ReplyBody::Refused(_)
        ));
    }

    #[test]
    fn uart_open_wire_requests_do_not_carry_target_configuration() {
        assert!(matches!(
            request_event(wire::RequestBody::UartRequestOpen),
            Event::UartOpenAction(UartOpenCall::Request)
        ));
        assert!(matches!(
            request_event(wire::RequestBody::UartOpenStatus),
            Event::UartOpenAction(UartOpenCall::Status)
        ));
        assert_eq!(
            Desktop::default().uart_open_status(),
            wire::UartOpenStatus::Idle
        );
    }

    #[test]
    fn uart_close_already_queued_terminal_receipt_survives_local_target_loss() {
        let now = Instant::now();
        let (task, events, decisions, stopped) = channel(now);
        let mut desktop = Desktop {
            enabled: true,
            uart_close_scope: true,
            task: Some(task),
            phase: Phase::Connected,
            generation: 6,
            connection: Some(Connection::Fixture(Arc::new(AtomicBool::new(true)))),
            ..Desktop::default()
        };
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let mut view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let service = AppService::new();
        // Isolated state-machine fixture, not a successful UART close test:
        // stand in for the terminal receipt *after* successful L2 submission.
        desktop.finish_uart_close(wire::ReplyBody::CloseRequested, now);
        assert!(matches!(
            decisions.try_recv(),
            Ok(Directive::FinalAnswer(wire::ReplyBody::CloseRequested))
        ));
        desktop.poll(Vec::new(), false, now, &mut view);
        desktop.sync_uart_close(&service, false, now);
        assert!(!stopped.load(Ordering::Acquire));
        assert!(desktop.uart_close_replying());
        events.send(Event::TerminalDone).unwrap();
        desktop.poll(Vec::new(), false, now + REPLY_TTL * 2, &mut view);
        assert_eq!(desktop.phase(), Phase::Idle);
        assert!(stopped.load(Ordering::Acquire));
    }

    #[test]
    fn factory_report_is_passive_and_expiry_revokes_pending_run() {
        let now = Instant::now();
        let (task, _events, decisions, stopped) = channel(now);
        let mut desktop = Desktop {
            enabled: true,
            factory_scope: true,
            phase: Phase::Connected,
            generation: 9,
            factory_until: Some(now + GRANT_TTL),
            task: Some(task),
            connection: Some(Connection::Fixture(Arc::new(AtomicBool::new(true)))),
            ..Desktop::default()
        };
        let read = || match decisions.try_recv() {
            Ok(Directive::Answer(wire::ReplyBody::FactoryOffline(status))) => status.phase(),
            _ => panic!("expected offline status only"),
        };
        desktop.factory_action(FactoryCall::Report, now);
        assert_eq!(read(), wire::FactoryPhase::NotOpen);
        desktop.factory_action(FactoryCall::Open, now);
        assert_eq!(read(), wire::FactoryPhase::Ready);
        desktop.factory_action(FactoryCall::Run, now);
        let ticket = desktop.factory_pending().unwrap();
        assert!(decisions.try_recv().is_err());
        desktop.factory_action(FactoryCall::Report, now);
        assert_eq!(read(), wire::FactoryPhase::Ready);
        assert_eq!(desktop.factory_pending(), Some(ticket));
        desktop.factory_action(FactoryCall::Report, now + GRANT_TTL);
        assert!(decisions.try_recv().is_err());
        assert!(stopped.load(Ordering::Acquire));
        assert!(desktop.factory_pending().is_none());
        desktop.respond_factory(9, ticket, true, now + GRANT_TTL);
        assert!(decisions.try_recv().is_err());
        assert_eq!(desktop.phase(), Phase::Idle);
        assert_eq!(
            desktop.factory.status().unwrap().phase(),
            wire::FactoryPhase::NotOpen
        );
    }

    #[test]
    fn factory_run_approval_cannot_override_revoked_or_closed_scope() {
        let now = Instant::now();
        let (task, events, decisions, stopped) = channel(now);
        let alive = Arc::new(AtomicBool::new(true));
        let mut desktop = Desktop {
            enabled: true,
            factory_scope: true,
            phase: Phase::Connected,
            generation: 8,
            factory_until: Some(now + GRANT_TTL),
            task: Some(task),
            connection: Some(Connection::Fixture(alive.clone())),
            ..Desktop::default()
        };
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let mut chart_view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        assert!(desktop.factory.open().is_some());
        events.send(Event::FactoryAction(FactoryCall::Run)).unwrap();
        desktop.poll(Vec::new(), true, now, &mut chart_view);
        let ticket = desktop.factory_pending().unwrap();
        desktop.respond_factory(7, ticket, true, now);
        assert_eq!(desktop.factory_pending(), Some(ticket));
        assert!(decisions.try_recv().is_err());
        alive.store(false, Ordering::Release);
        desktop.respond_factory(8, ticket, true, now);
        assert_eq!(desktop.phase(), Phase::Idle);
        assert!(desktop.factory_pending().is_none());
        assert_eq!(
            desktop.factory.status().unwrap().phase(),
            wire::FactoryPhase::NotOpen
        );
        assert!(stopped.load(Ordering::Acquire));
        assert!(!chart_view.observe(target).unwrap().paused);
    }

    #[test]
    fn fresh_pair_after_revoke_uses_the_existing_lifetime_clock() {
        let now = Instant::now();
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let mut desktop = Desktop::default();
        desktop.time_invitation(now);
        let first = desktop
            .permit
            .issue(target, desktop.elapsed(now), &view)
            .unwrap();
        let later = now + Duration::from_secs(61);
        assert!(desktop.permit.poll(desktop.elapsed(later), &view));
        desktop.close(Phase::Idle);
        desktop.time_invitation(later);
        let next = desktop
            .permit
            .issue(target, desktop.elapsed(later), &view)
            .unwrap();
        assert_ne!(first, next);
        assert_eq!(desktop.invite_by, Some(later + INVITATION_TTL));
        assert!(
            desktop
                .permit
                .call(first, Call::Summary, desktop.elapsed(later), &view)
                .is_err()
        );
        assert!(
            desktop
                .permit
                .call(next, Call::Summary, desktop.elapsed(later), &view)
                .is_ok()
        );
    }

    mod peer_exit {
        use super::*;
        use janus_core::mcp_bridge::{pairing::Client, windows::connect_candidate};
        use std::{
            io::{Read, Write},
            os::windows::process::CommandExt,
            process::{Child, Command, Stdio},
        };

        const CHILD_ARG: &str = "JANUS_MCP_DESKTOP_DROP_FIXTURE";
        const CHILD_ENTRY: &str = "mcp_desktop::tests::peer_exit::adapter_fixture";

        struct Reap(Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                if self.0.try_wait().ok().flatten().is_none() {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
        }

        #[test]
        fn adapter_fixture() -> io::Result<()> {
            if std::env::var_os(CHILD_ARG).is_none()
                || std::env::args()
                    .skip(1)
                    .ne(["--exact", CHILD_ENTRY, "--nocapture"])
            {
                return Ok(());
            }
            // Test-only inherited private handle, not a production MCP input.
            let mut owned = [0; 32];
            io::stdin().read_exact(&mut owned)?;
            let finish = Arc::new(AtomicBool::new(false));
            let reader = finish.clone();
            std::thread::spawn(move || {
                let _ = io::stdin().read_exact(&mut [0]);
                reader.store(true, Ordering::Release);
            });
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let now = Instant::now();
                    let deadline = now + REPLY_TTL;
                    let mut client =
                        Client::from_direct_invitation(owned, now).map_err(|_| denied())?;
                    owned.fill(0);
                    std::hint::black_box(&mut owned);
                    let candidate = connect_candidate(&mut client, deadline).await?;
                    let mut pipe = candidate
                        .prove(client, deadline)
                        .await?
                        .confirm_locally(deadline)
                        .await?;
                    if pipe.receive_roster(deadline).await?.has_statistics() {
                        return Err(denied());
                    }
                    let request = wire::Request {
                        id: 1,
                        body: wire::RequestBody::ChartPause {
                            expected_revision: 0,
                        },
                    };
                    let mut pending = std::pin::pin!(pipe.round_trip(request, deadline));
                    loop {
                        if finish.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        if tokio::time::timeout(WORKER_POLL, pending.as_mut())
                            .await
                            .is_ok()
                        {
                            return Err(denied()); // Parent never approves or replies.
                        }
                    }
                })
        }

        #[test]
        fn proper_peer_exits_after_prompt_and_queued_operator_click_cannot_pause() -> io::Result<()>
        {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let now = Instant::now();
                    let deadline = now + REPLY_TTL;
                    let mut host = Host::new(now).map_err(|_| denied())?;
                    let server = PrivateServer::create(host.locator(now).map_err(|_| denied())?)?;
                    let executable = std::env::current_exe()?;
                    let mut command = Command::new(&executable);
                    command
                        .current_dir(executable.parent().ok_or_else(denied)?)
                        .args(["--exact", CHILD_ENTRY, "--nocapture"])
                        .env_clear()
                        .env(CHILD_ARG, "1")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .creation_flags(0x0800_0000);
                    if let Some(root) = std::env::var_os("SystemRoot") {
                        command.env("SystemRoot", root);
                    }
                    let mut child = Reap(command.spawn()?);
                    let mut bootstrap = child.0.stdin.take().ok_or_else(denied)?;
                    bootstrap.write_all(host.direct_invitation(now).map_err(|_| denied())?)?;

                    let candidate = server.accept_candidate(deadline).await?;
                    let pending = candidate.prove(&mut host, deadline).await?;
                    let mut pipe = pending.confirm_locally(deadline).await?;
                    pipe.publish_roster(wire::ChartRoster::with_statistics(false), deadline)
                        .await?;
                    let channel_guard = Connection::Pipe(pipe.liveness_guard()?);
                    assert!(channel_guard.alive());
                    let incoming = pipe.receive_request(deadline).await?;

                    // Use the real visible-prompt state and Janus Document, with
                    // no running Janus window or physical session in the fixture.
                    let target = crate::mcp_live::tests::target(4, 5, 6);
                    let mut view =
                        crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
                    let choices = vec![(target, "fixture".into())];
                    let (task, events, decisions, stopped) = channel(Instant::now());
                    let mut desktop = Desktop {
                        task: Some(task),
                        enabled: true,
                        phase: Phase::Connected,
                        generation: 9,
                        published_target: Some(target),
                        selected: Some(target),
                        connection: Some(channel_guard.clone()),
                        ..Desktop::default()
                    };
                    desktop.time_invitation(now);
                    desktop.epoch =
                        Some(desktop.permit.issue(target, Duration::ZERO, &view).unwrap());
                    events.send(request_event(incoming.body)).unwrap();
                    desktop.poll(choices, true, Instant::now(), &mut view);
                    let shown = desktop
                        .waiting()
                        .expect("pause approval is offered on the live channel");

                    bootstrap.write_all(&[1])?;
                    drop(bootstrap);
                    loop {
                        if let Some(exit) = child.0.try_wait()? {
                            assert!(exit.success());
                            break;
                        }
                        if Instant::now() >= deadline {
                            return Err(io::ErrorKind::TimedOut.into());
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    assert!(!channel_guard.alive());
                    // Do not run a liveness poll first: this click must recheck
                    // the very same closed connection synchronously on its own.
                    desktop.respond(9, shown, true, Instant::now(), &mut view);
                    assert!(stopped.load(Ordering::Acquire));
                    assert!(decisions.try_recv().is_err());
                    assert!(!view.observe(target).unwrap().paused);
                    assert_eq!(view.observe(target).unwrap().revision, 0);
                    Ok(())
                })
        }
    }

    #[test]
    fn expected_adapter_is_exact_sibling_held_read_only_without_delete_sharing() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let own = folder.path().join("janus-ui.exe");
        let sidecar = folder.path().join("janus-mcp.exe");
        let unrelated = folder.path().join("unrelated.exe");
        std::fs::write(&own, b"desktop fixture")?;
        std::fs::write(&sidecar, b"sidecar fixture")?;
        std::fs::write(&unrelated, b"sidecar fixture")?;
        let held = InstalledAdapter::open(&own)?;
        held.check(&sidecar)?;
        assert_eq!(
            held.check(&unrelated).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            file_identity(&held.hold)?,
            file_identity(&open_image(&sidecar)?)?
        );
        assert_ne!(
            file_identity(&held.hold)?,
            file_identity(&open_image(&unrelated)?)?
        );
        assert!(OpenOptions::new().write(true).open(&sidecar).is_err());
        let renamed = folder.path().join("renamed.exe");
        assert!(std::fs::rename(&sidecar, &renamed).is_err());
        drop(held);
        std::fs::rename(&sidecar, renamed)?;
        Ok(())
    }

    #[test]
    fn invitation_matches_unpadded_base32_and_finishes_on_canonical_bit() {
        assert!((0..INVITATION_CHARS).all(|i| invitation_char(&[0; 32], i) == Some('A')));
        let secret = [255; 32];
        assert_eq!(invitation_char(&secret, 0), Some('7'));
        assert_eq!(invitation_char(&secret, INVITATION_CHARS - 1), Some('Q'));
        assert_eq!(invitation_char(&secret, INVITATION_CHARS), None);
    }
}

// Opt-in acceptance only. Normal test runs never spawn the assembled preview;
// neither shipping CLI accepts a fixture mode or an invitation argument.
#[cfg(test)]
mod assembled_fixture {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::windows::process::CommandExt,
        process::{Child, ChildStdin, Command, Stdio},
    };

    const ARTIFACT: &str = "JANUS_MCP_OWNED_ADAPTER_ARTIFACT";
    const ENTRY: &str = "mcp_desktop::assembled_fixture::desktop_fixture_entry";
    const UART_CLOSE_ENTRY: &str =
        "mcp_desktop::assembled_fixture::desktop_uart_close_fixture_entry";
    const REHEARSAL_ENTRY: &str =
        "mcp_desktop::assembled_fixture::desktop_rehearsal_refusal_fixture_entry";
    const FACTORY_ENTRY: &str = "mcp_desktop::assembled_fixture::desktop_factory_fixture_entry";
    const FACTORY_CANCEL_ENTRY: &str =
        "mcp_desktop::assembled_fixture::desktop_factory_cancel_entry";
    const WINDOWLESS: u32 = 0x0800_0000;
    const PROTOCOL: &str = "2026-07-28";
    const MAX_MCP_LINE: usize = 65_536;
    const PASS: &[u8] = b"JANUS_OWNED_MCP_OK";
    const WAIT: Duration = Duration::from_secs(8);

    struct OwnedChild(Child);
    impl OwnedChild {
        fn finish(&mut self) -> io::Result<()> {
            let end = Instant::now() + WAIT;
            loop {
                if let Some(status) = self.0.try_wait()? {
                    return if status.success() {
                        Ok(())
                    } else {
                        Err(denied())
                    };
                }
                if Instant::now() >= end {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(WORKER_POLL);
            }
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    fn child(path: &Path) -> io::Result<Command> {
        let mut cmd = Command::new(path);
        cmd.current_dir(path.parent().ok_or_else(denied)?)
            .env_clear()
            .creation_flags(WINDOWLESS);
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        Ok(cmd)
    }

    #[test]
    #[ignore = "requires the explicitly assembled harness-free Windows MCP adapter"]
    fn assembled_live_mcp_owned_stdio() -> io::Result<()> {
        assemble(ENTRY)
    }

    #[test]
    #[ignore = "requires the explicitly assembled harness-free Windows MCP adapter"]
    fn assembled_offline_factory_owned_stdio() -> io::Result<()> {
        assemble(FACTORY_ENTRY)
    }

    #[test]
    #[ignore = "requires the explicitly assembled harness-free Windows MCP adapter"]
    fn assembled_offline_factory_cancel_owned_stdio() -> io::Result<()> {
        assemble(FACTORY_CANCEL_ENTRY)
    }

    #[test]
    #[ignore = "requires the explicitly assembled harness-free Windows MCP adapter"]
    fn assembled_uart_close_refusal_owned_stdio() -> io::Result<()> {
        assemble(UART_CLOSE_ENTRY)
    }

    #[test]
    #[ignore = "requires the explicitly assembled harness-free Windows MCP adapter"]
    fn assembled_uart_rehearsal_refusal_owned_stdio() -> io::Result<()> {
        assemble(REHEARSAL_ENTRY)
    }

    fn assemble(entry: &str) -> io::Result<()> {
        let raw_target = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .ok_or_else(denied)?
            .join("target");
        let workspace_target = raw_target.canonicalize()?;
        let source =
            PathBuf::from(std::env::var_os(ARTIFACT).ok_or_else(denied)?).canonicalize()?;
        if !source.starts_with(&workspace_target)
            || !source
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("mcp_windows_owned-") && name.ends_with(".exe")
                })
        {
            return Err(denied());
        }

        let temp = tempfile::Builder::new()
            .prefix("janus-mcp-owned-")
            .tempdir_in(&raw_target)?;
        let desktop = temp.path().join("janus-ui.exe");
        std::fs::copy(std::env::current_exe()?, &desktop)?;
        std::fs::copy(source, temp.path().join("janus-mcp.exe"))?;
        let mut process = OwnedChild(
            child(&desktop)?
                .args(["--exact", entry, "--nocapture"])
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        process.finish()?;
        let mut receipt = Vec::new();
        process
            .0
            .stderr
            .take()
            .ok_or_else(denied)?
            .take((PASS.len() + 1) as u64)
            .read_to_end(&mut receipt)?;
        require(
            receipt == PASS,
            "desktop integration fixture did not emit its completion receipt",
        )
    }

    struct Client {
        input: Option<ChildStdin>,
        responses: Receiver<io::Result<Option<Value>>>,
        adapter: OwnedChild,
    }

    impl Client {
        fn open(executable: &Path, host: &Invitation) -> io::Result<Self> {
            // Stdin/stdout are unmodified MCP. Stderr is an inherited *read*
            // handle to a separate anonymous one-use fixture bootstrap pipe.
            let (bootstrap, mut invitation) = io::pipe()?;
            let mut adapter = OwnedChild(
                child(executable)?
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::from(bootstrap))
                    .spawn()?,
            );
            {
                let mut host = host.lock().map_err(|_| denied())?;
                let host = host.as_mut().ok_or_else(denied)?;
                invitation.write_all(
                    host.direct_invitation(Instant::now())
                        .map_err(|_| denied())?,
                )?;
            }
            drop(invitation);
            let input = adapter.0.stdin.take();
            let out = adapter.0.stdout.take().ok_or_else(denied)?;
            let (tx, responses) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let mut reader = BufReader::new(out);
                loop {
                    let next = read(&mut reader);
                    let end = !matches!(next, Ok(Some(_)));
                    if tx.send(next).is_err() || end {
                        return;
                    }
                }
            });
            Ok(Self {
                input,
                responses,
                adapter,
            })
        }

        fn send(&mut self, id: u64, method: &str, mut params: Value) -> io::Result<()> {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":PROTOCOL,
                "io.modelcontextprotocol/clientCapabilities":{}
            });
            let value = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            let input = self.input.as_mut().ok_or_else(denied)?;
            serde_json::to_writer(&mut *input, &value).map_err(|_| denied())?;
            input.write_all(b"\n")?;
            input.flush()
        }

        fn call(&mut self, id: u64, name: &str, args: Value) -> io::Result<()> {
            self.send(id, "tools/call", json!({"name":name,"arguments":args}))
        }

        fn finish(&mut self) -> io::Result<()> {
            self.input.take();
            self.adapter.finish()
        }
    }

    fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
        let mut bytes = Vec::new();
        if input
            .take(MAX_MCP_LINE as u64 + 1)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            return Ok(None);
        }
        if bytes.len() > MAX_MCP_LINE || bytes.pop() != Some(b'\n') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| io::ErrorKind::InvalidData.into())
    }

    fn tick(attempt: impl FnMut() -> io::Result<bool>) -> io::Result<()> {
        let mut attempt = attempt;
        let expires = Instant::now() + WAIT;
        loop {
            if attempt()? {
                return Ok(());
            }
            if Instant::now() >= expires {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(WORKER_POLL);
        }
    }

    fn staged<T>(result: io::Result<T>, step: &'static str) -> io::Result<T> {
        result.map_err(|error| {
            println!("owned fixture failed at {step} ({:?})", error.kind());
            io::Error::new(error.kind(), step)
        })
    }

    fn require(test: bool, expectation: &'static str) -> io::Result<()> {
        if test {
            Ok(())
        } else {
            println!("owned fixture assertion: {expectation}");
            Err(io::Error::other(expectation))
        }
    }

    struct FixtureWorld<V> {
        target: Target,
        view: V,
        desktop: Desktop,
    }

    impl<V: View> FixtureWorld<V> {
        fn poll(&mut self) {
            self.desktop.poll(
                vec![(self.target, "isolated waveform".into())],
                true,
                Instant::now(),
                &mut self.view,
            );
        }

        fn phase(&mut self, phase: Phase) -> io::Result<()> {
            tick(|| {
                self.poll();
                require(
                    self.desktop.phase() != Phase::Failed,
                    "fixture desktop actor stopped",
                )?;
                Ok(self.desktop.phase() == phase)
            })
        }

        fn response(&mut self, client: &Client, id: u64) -> io::Result<Value> {
            let mut output = None;
            tick(|| {
                self.poll();
                match client.responses.try_recv() {
                    Ok(value) => {
                        output = value?;
                        Ok(true)
                    }
                    Err(mpsc::TryRecvError::Empty) => Ok(false),
                    Err(_) => Err(io::ErrorKind::UnexpectedEof.into()),
                }
            })?;
            let output = output.ok_or(io::ErrorKind::UnexpectedEof)?;
            require(
                output["id"] == id && output["jsonrpc"] == "2.0",
                "uncorrelated response",
            )?;
            Ok(output)
        }

        fn wait_pause(&mut self) -> io::Result<Ticket> {
            tick(|| {
                self.poll();
                require(
                    self.desktop.phase() == Phase::Connected,
                    "lost pairing before pause prompt",
                )?;
                Ok(self.desktop.waiting().is_some())
            })?;
            self.desktop.waiting().ok_or_else(denied)
        }

        fn locally_respond(&mut self, ticket: Ticket, allow: bool) {
            self.desktop.respond(
                self.desktop.generation(),
                ticket,
                allow,
                Instant::now(),
                &mut self.view,
            );
        }

        fn check_chart(&self, paused: bool, revision: u64) -> io::Result<()> {
            require(
                self.view
                    .observe(self.target)
                    .is_some_and(|s| s.paused == paused && s.revision == revision),
                "unexpected local chart state",
            )
        }
    }

    fn chart(result: &Value, paused: bool, revision: u64) -> io::Result<()> {
        require(
            result["result"]["isError"] == false
                && result["result"]["structuredContent"]
                    == json!({
                        "transport":"tcp", "paused":paused, "revision":revision
                    }),
            "chart result differs or exposes unapproved metadata",
        )
    }

    fn refusal(result: &Value, reason: Option<&str>) -> io::Result<()> {
        let payload = &result["result"];
        require(
            payload["isError"] == true
                && payload["structuredContent"]["revision"].is_null()
                && reason.is_none_or(|code| payload["structuredContent"]["code"] == code),
            "refusal missing or leaks chart state",
        )
    }

    #[test]
    fn desktop_rehearsal_refusal_fixture_entry() -> io::Result<()> {
        if std::env::args()
            .skip(1)
            .ne(["--exact", REHEARSAL_ENTRY, "--nocapture"])
        {
            return Ok(());
        }
        let path = std::env::current_exe()?;
        require(
            path.file_name() == Some(std::ffi::OsStr::new("janus-ui.exe")),
            "unexpected isolated desktop name",
        )?;
        let base = crate::mcp_live::tests::target(8, 12, 14);
        let target = Target {
            binding: StreamBinding {
                transport: TransportType::Serial,
                ..base.binding
            },
            ..base
        };
        let mut world = FixtureWorld {
            target,
            view: crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target),
            desktop: Desktop::default(),
        };
        let mut service = AppService::new();
        world.desktop.enable(true);
        world
            .desktop
            .select_scope(NativeScope::UartWaitOnlyRehearsal);
        require(
            !rehearsal_target_current(&service, target),
            "fabricated UART entered eligible picker",
        )?;
        // Deliberately inject a synthetic view into the desktop for this negative
        // test. The real Windows peer handshake must still not publish a roster.
        world.poll();
        world.desktop.select(target);
        world.desktop.start_task(Some(target), None, Instant::now());
        world.phase(Phase::Invite)?;
        let invitation = &world.desktop.task.as_ref().ok_or_else(denied)?.host;
        let mut client = Client::open(&path.with_file_name("janus-mcp.exe"), invitation)?;
        world.phase(Phase::Confirm)?;
        let roster_is_absent = |answer: &Value| {
            answer["result"]["tools"].as_array().is_some_and(|tools| {
                tools.iter().all(|tool| {
                    tool["name"]
                        .as_str()
                        .is_some_and(|name| !name.starts_with("uart_rehearsal_"))
                })
            })
        };
        client.send(1, "tools/list", json!({}))?;
        require(
            roster_is_absent(&world.response(&client, 1)?),
            "rehearsal scope visible before grant",
        )?;
        world.desktop.confirm(world.desktop.generation());
        tick(|| {
            world.poll();
            let observed = world.desktop.rehearsal.pairing;
            world
                .desktop
                .sync_rehearsal(&mut service, true, Instant::now());
            Ok(observed)
        })?;
        require(
            world.desktop.phase() == Phase::Idle && world.desktop.rehearsal.grant.is_none(),
            "synthetic view gained rehearsal authority",
        )?;
        client.send(2, "tools/list", json!({}))?;
        require(
            roster_is_absent(&world.response(&client, 2)?),
            "refused UART published rehearsal tools",
        )?;
        client.call(3, "uart_rehearsal_start", json!({}))?;
        let result = world.response(&client, 3)?;
        require(
            result["error"]["code"] == -32602
                || (result["result"]["isError"] == true
                    && result["result"]["structuredContent"]["code"] == "notPaired"),
            "refused UART accepted rehearsal Start",
        )?;
        staged(
            client.finish(),
            "waiting for refused rehearsal adapter stdio EOF",
        )?;
        io::stderr().write_all(PASS)
    }

    #[test]
    fn desktop_uart_close_fixture_entry() -> io::Result<()> {
        if std::env::args()
            .skip(1)
            .ne(["--exact", UART_CLOSE_ENTRY, "--nocapture"])
        {
            return Ok(());
        }
        let path = std::env::current_exe()?;
        require(
            path.file_name() == Some(std::ffi::OsStr::new("janus-ui.exe")),
            "unexpected isolated desktop name",
        )?;
        let chart = crate::mcp_live::tests::target(7, 11, 13);
        let target = UartCloseTarget {
            binding: StreamBinding {
                transport: TransportType::Serial,
                ..chart.binding
            },
            key: chart.key,
        };
        let mut world = FixtureWorld {
            target: chart,
            view: crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(chart),
            desktop: Desktop::default(),
        };
        let service = AppService::new();
        world.desktop.enable(true);
        world.desktop.select_scope(NativeScope::UartIdleClose);
        world
            .desktop
            .refresh_uart_close(vec![(target, "owned synthetic row".into())]);
        world.desktop.select_uart_close(target);
        require(
            !service.mcp_uart_close_is_current(target.binding, target.key),
            "fabricated source became eligible",
        )?;
        world
            .desktop
            .start_uart_close(target, &service, Instant::now());
        require(
            world.desktop.phase() == Phase::Idle,
            "fabricated source started real pairing",
        )?;
        // The fixture installs the test-only authorized wire lane, with *no*
        // L2 target. A valid remote call still must reach a real terminal
        // refusal, never an affirmative receipt or a device operation.
        world.desktop.start_task(None, None, Instant::now());
        world.desktop.uart_close.target = Some(target);
        world.phase(Phase::Invite)?;
        let invitation = &world.desktop.task.as_ref().ok_or_else(denied)?.host;
        let mut client = Client::open(&path.with_file_name("janus-mcp.exe"), invitation)?;
        world.phase(Phase::Confirm)?;
        let generation = world.desktop.generation();
        world.desktop.confirm(generation);
        world.phase(Phase::Connected)?;
        let mut id = 1;
        tick(|| {
            client.send(id, "tools/list", json!({}))?;
            let tools = world.response(&client, id)?;
            id += 1;
            Ok(tools["result"]["tools"]
                .as_array()
                .is_some_and(|list| list.len() == 1 && list[0]["name"] == "uart_request_close"))
        })?;
        client.call(id, "uart_request_close", json!({"port":"not-allowed"}))?;
        require(
            world.response(&client, id)?["error"]["code"] == -32602,
            "close scope accepted caller port",
        )?;
        id += 1;
        client.call(id, "uart_request_close", json!({}))?;
        tick(|| {
            world.poll();
            if world.desktop.uart_close.action {
                world
                    .desktop
                    .sync_uart_close(&service, true, Instant::now());
            }
            Ok(world.desktop.uart_close_replying())
        })?;
        let answer = world.response(&client, id)?;
        refusal(&answer, Some("stale"))?;
        world.phase(Phase::Idle)?;
        id += 1;
        client.send(id, "tools/list", json!({}))?;
        require(
            world.response(&client, id)?["result"]["tools"] == json!([]),
            "terminal close retained tool authority",
        )?;
        world.check_chart(false, 0)?;
        staged(client.finish(), "waiting for close adapter stdio EOF")?;
        io::stderr().write_all(PASS)
    }

    #[test]
    fn desktop_factory_fixture_entry() -> io::Result<()> {
        factory_fixture(FACTORY_ENTRY, false)
    }

    #[test]
    fn desktop_factory_cancel_entry() -> io::Result<()> {
        factory_fixture(FACTORY_CANCEL_ENTRY, true)
    }

    fn factory_fixture(entry: &str, cancel: bool) -> io::Result<()> {
        if std::env::args()
            .skip(1)
            .ne(["--exact", entry, "--nocapture"])
        {
            return Ok(());
        }
        let exe = std::env::current_exe()?;
        require(
            exe.file_name() == Some(std::ffi::OsStr::new("janus-ui.exe")),
            "wrong desktop fixture name",
        )?;
        let target = crate::mcp_live::tests::target(31, 32, 33);
        let view = crate::pages::plot::PlotWorkspace::private_mcp_fixture_view(target);
        let mut world = FixtureWorld {
            target,
            view,
            desktop: Desktop::default(),
        };
        world.desktop.enable(true);
        world.desktop.select_factory_scope(true);
        world.desktop.start_factory(Instant::now());
        staged(world.phase(Phase::Invite), "waiting for factory listener")?;
        let invitation = &world.desktop.task.as_ref().ok_or_else(denied)?.host;
        let mut client = Client::open(&exe.with_file_name("janus-mcp.exe"), invitation)?;
        staged(world.phase(Phase::Confirm), "waiting for factory pairing")?;
        client.send(1, "tools/list", json!({}))?;
        let before = world.response(&client, 1)?;
        require(
            before["result"]["tools"].as_array().is_some_and(|list| {
                list.iter().all(|tool| {
                    tool["name"]
                        .as_str()
                        .is_some_and(|name| !name.starts_with("factory_"))
                })
            }),
            "factory roster visible before consent",
        )?;
        let generation = world.desktop.generation();
        world.desktop.confirm(generation);
        world.phase(Phase::Connected)?;
        let mut id = 2;
        tick(|| {
            client.send(id, "tools/list", json!({}))?;
            let response = world.response(&client, id)?;
            id += 1;
            Ok(response["result"]["tools"].as_array().is_some_and(|list| {
                let names = list
                    .iter()
                    .filter_map(|tool| tool["name"].as_str())
                    .collect::<Vec<_>>();
                names
                    == [
                        "factory_offline_open",
                        "factory_offline_run",
                        "factory_offline_report",
                        "factory_offline_cancel",
                    ]
            }))
        })?;
        client.call(id, "chart_summary", json!({}))?;
        require(
            world.response(&client, id)?["error"]["code"] == -32602,
            "factory scope retained chart authority",
        )?;
        id += 1;
        client.call(id, "factory_offline_open", json!({"file":"external.json"}))?;
        require(
            world.response(&client, id)?["error"]["code"] == -32602,
            "factory accepted external files",
        )?;
        id += 1;
        client.call(id, "factory_offline_open", json!({}))?;
        require(
            world.response(&client, id)?["result"]["structuredContent"]
                == json!({
                    "synthetic":true,"phase":"ready","total":6,"completed":0,"passed":0,"failed":0,"errors":0,"cleanupComplete":false
                }),
            "open did not prepare only the built-in fixture",
        )?;
        id += 1;
        client.call(id, "factory_offline_run", json!({}))?;
        tick(|| {
            world.poll();
            Ok(world.desktop.factory_pending().is_some())
        })?;
        let ticket = world.desktop.factory_pending().ok_or_else(denied)?;
        require(
            world
                .desktop
                .factory_status()
                .is_some_and(|status| status.phase() == wire::FactoryPhase::Ready)
                && client.responses.try_recv().is_err(),
            "factory ran before explicit approval",
        )?;
        world
            .desktop
            .respond_factory(generation, ticket, false, Instant::now());
        let refused = world.response(&client, id)?;
        require(
            refused["result"]["isError"] == true,
            "local denial did not refuse run",
        )?;
        id += 1;
        client.call(id, "factory_offline_run", json!({}))?;
        tick(|| {
            world.poll();
            Ok(world.desktop.factory_pending().is_some())
        })?;
        let current = world.desktop.factory_pending().ok_or_else(denied)?;
        world
            .desktop
            .respond_factory(generation, ticket, true, Instant::now());
        require(
            world.desktop.factory_pending() == Some(current),
            "old approval could start a newer run",
        )?;
        world
            .desktop
            .respond_factory(generation, current, true, Instant::now());
        let started = world.response(&client, id)?;
        require(
            started["result"]["structuredContent"]["phase"] == "running",
            "approved synthetic run did not start",
        )?;
        id += 1;
        tick(|| {
            world.poll();
            Ok(world
                .desktop
                .factory_status()
                .is_some_and(|status| status.phase() == wire::FactoryPhase::AwaitingEnvironment))
        })?;
        client.call(id, "factory_offline_report", json!({}))?;
        let paused = world.response(&client, id)?;
        require(
            paused["result"]["structuredContent"]["phase"] == "awaitingEnvironment",
            "factory report skipped local environment confirmation",
        )?;
        id += 1;
        client.call(id, "factory_offline_confirm_environment", json!({}))?;
        require(
            world.response(&client, id)?["error"]["code"] == -32602,
            "environment confirmation exposed remotely",
        )?;
        id += 1;
        let (phase, completed) = if cancel {
            client.call(id, "factory_offline_cancel", json!({}))?;
            require(
                world.response(&client, id)?["result"]["structuredContent"]
                    == json!({
                        "synthetic":true,"phase":"cancelled","total":6,"completed":5,"passed":5,"failed":0,"errors":0,"cleanupComplete":true
                    }),
                "cancel did not clean up the owned run",
            )?;
            id += 1;
            world
                .desktop
                .confirm_factory_environment(generation, Instant::now());
            ("cancelled", 5)
        } else {
            world
                .desktop
                .confirm_factory_environment(generation, Instant::now());
            tick(|| {
                world.poll();
                Ok(world
                    .desktop
                    .factory_status()
                    .is_some_and(|status| status.phase() == wire::FactoryPhase::Pass))
            })?;
            ("pass", 6)
        };
        client.call(id, "factory_offline_report", json!({}))?;
        require(
            world.response(&client, id)?["result"]["structuredContent"]
                == json!({
                    "synthetic":true,"phase":phase,"total":6,"completed":completed,"passed":completed,"failed":0,"errors":0,"cleanupComplete":true
                }),
            "factory report disclosed extra fields or omitted terminal cleanup",
        )?;
        id += 1;
        world.check_chart(false, 0)?;
        world.desktop.stop(generation);
        client.call(id, "factory_offline_report", json!({}))?;
        let revoked = world.response(&client, id)?;
        require(
            revoked["result"]["structuredContent"]
                .get("phase")
                .is_none(),
            "revoked scope disclosed old factory report",
        )?;
        staged(client.finish(), "waiting for factory adapter stdio EOF")?;
        io::stderr().write_all(PASS)
    }

    #[test]
    fn desktop_fixture_entry() -> io::Result<()> {
        // Only the launcher creates this exact own-test executable in scratch.
        // No production binary, runtime flag or secret in argv is involved.
        if std::env::args()
            .skip(1)
            .ne(["--exact", ENTRY, "--nocapture"])
        {
            return Ok(());
        }
        let path = staged(std::env::current_exe(), "name owned desktop")?;
        if path.file_name() != Some(std::ffi::OsStr::new("janus-ui.exe")) {
            println!("owned fixture desktop had an unexpected name");
            return Err(denied());
        }
        let target = crate::mcp_live::tests::target(7, 11, 13);
        let (view, trace) =
            crate::pages::plot::PlotWorkspace::private_mcp_fixture_with_trace(target);
        let mut world = FixtureWorld {
            target,
            view,
            desktop: Desktop::default(),
        };
        world.desktop.enable(true);
        world.poll();
        world.desktop.select(target);
        world
            .desktop
            .refresh_traces(vec![(trace, "private-channel".into())]);
        world.desktop.select_trace(target, Some(trace));
        world.desktop.start(target, Instant::now(), &world.view);
        staged(
            world.phase(Phase::Invite),
            "waiting for actual desktop listener",
        )?;
        let task = world.desktop.task.as_ref().ok_or_else(denied)?;
        let mut client = staged(
            Client::open(&path.with_file_name("janus-mcp.exe"), &task.host),
            "starting test adapter through inherited handles",
        )?;
        staged(
            world.phase(Phase::Confirm),
            "waiting for exact installed peer proof",
        )?;

        client.send(1, "server/discover", json!({}))?;
        let discover = world.response(&client, 1)?;
        require(
            discover["result"]["supportedVersions"] == json!([PROTOCOL, "2025-11-25"])
                && discover["result"]["cacheScope"] == "private",
            "wrong MCP version",
        )?;
        client.send(2, "tools/list", json!({}))?;
        let tools = world.response(&client, 2)?;
        require(
            tools["result"]["tools"].as_array().is_some_and(|tools| {
                tools.len() == 2
                    && tools[0]["name"] == "chart_summary"
                    && tools[1]["name"] == "chart_pause"
            }),
            "wrong live MCP tool list",
        )?;
        client.call(3, "chart_summary", json!({}))?;
        refusal(&world.response(&client, 3)?, Some("notPaired"))?;

        client.call(
            4,
            "chart_pause",
            json!({"expectedRevision":0,"target":"other-view"}),
        )?;
        require(
            world.response(&client, 4)?["error"]["code"] == -32602,
            "MCP client must not pick another target",
        )?;

        world.desktop.confirm(world.desktop.generation());
        staged(
            world.phase(Phase::Connected),
            "finishing reciprocal approval",
        )?;
        let mut id = 10u64;
        tick(|| {
            client.call(id, "chart_summary", json!({}))?;
            let answer = world.response(&client, id)?;
            id += 1;
            if answer["result"]["isError"] == true {
                refusal(&answer, Some("notPaired"))?;
                return Ok(false);
            }
            chart(&answer, false, 0)?;
            Ok(true)
        })?;

        client.send(id, "tools/list", json!({}))?;
        let tools = world.response(&client, id)?;
        require(
            tools["result"]["tools"]
                .as_array()
                .is_some_and(|tools| tools.len() == 3 && tools[2]["name"] == "chart_statistics"),
            "roster did not expose approved statistics",
        )?;
        id += 1;
        client.call(id, "chart_statistics", json!({}))?;
        let snapshot = world.response(&client, id)?;
        require(
            snapshot["result"]["structuredContent"]
                == json!({
                    "count":6, "min":0.0, "max":10.0, "mean":5.0, "diff":10.0
                }),
            "approved frozen stats changed shape or value",
        )?;
        id += 1;
        client.call(
            id,
            "chart_statistics",
            json!({"trace":"other","range":[0,1]}),
        )?;
        require(
            world.response(&client, id)?["error"]["code"] == -32602,
            "MCP statistics accepted caller supplied trace/range",
        )?;
        id += 1;

        client.call(id, "chart_pause", json!({"expectedRevision":0}))?;
        let ticket = world.wait_pause()?;
        world.check_chart(false, 0)?;
        require(
            client.responses.try_recv().is_err(),
            "premature wire reply before operator selection",
        )?;
        world.locally_respond(ticket, false);
        refusal(&world.response(&client, id)?, Some("cancelled"))?;
        world.check_chart(false, 0)?;
        id += 1;

        client.call(id, "chart_pause", json!({"expectedRevision":0}))?;
        let ticket = world.wait_pause()?;
        world.check_chart(false, 0)?;
        world.locally_respond(ticket, true);
        chart(&world.response(&client, id)?, true, 1)?;
        world.check_chart(true, 1)?;
        id += 1;
        client.call(id, "chart_statistics", json!({}))?;
        require(
            world.response(&client, id)?["result"]["structuredContent"]
                == snapshot["result"]["structuredContent"],
            "statistics snapshot changed within the grant",
        )?;
        id += 1;

        client.call(id, "chart_pause", json!({"expectedRevision":0}))?;
        refusal(&world.response(&client, id)?, Some("stale"))?;
        id += 1;
        world.desktop.stop(world.desktop.generation());
        client.call(id, "chart_summary", json!({}))?;
        let revoked = world.response(&client, id)?;
        refusal(&revoked, None)?;
        require(
            matches!(
                revoked["result"]["structuredContent"]["code"].as_str(),
                Some("notPaired" | "connectionLost" | "unauthorized")
            ),
            "revocation did not deny the active channel",
        )?;
        world.check_chart(true, 1)?;
        staged(client.finish(), "waiting for adapter stdio EOF")?;
        io::stderr().write_all(PASS)
    }
}
