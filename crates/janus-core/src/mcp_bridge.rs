//! Versioned, bounded framing for a private local chart bridge.
//!
//! No endpoint creation, peer authentication, grants, or dispatch lives here.
//! The owning process must provide deadlines/cancellation for blocking I/O,
//! authenticate independently, and close a channel on any framing error.
//! An application must authorize every action independently of this framing.
use std::io::{self, Read, Write};

pub mod pairing;
#[cfg(windows)]
pub mod windows;

const MAGIC: [u8; 2] = *b"JM";
const VERSION: u8 = 1;
const HEADER: usize = 9;
const MAX_BODY: usize = 28;
pub const CHART_STATISTICS_MAX_SAMPLES: u32 = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestBody {
    ChartSummary,
    ChartStatistics,
    ChartPause { expected_revision: u64 },
    FactoryOfflineOpen,
    FactoryOfflineRun,
    FactoryOfflineReport,
    FactoryOfflineCancel,
    UartCaptureStart,
    UartCaptureStatus,
    UartCaptureStop,
    GhRpcRequestLinkStatus,
    UartRequestClose,
    UartRehearsalStart,
    UartRehearsalStatus,
    UartRehearsalStop,
    UartRequestOpen,
    UartOpenStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub id: u32,
    pub body: RequestBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartTransport {
    Uart,
    Ble,
    Tcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartState {
    pub transport: ChartTransport,
    pub paused: bool,
    pub revision: u64,
}

/// One immutable aggregate of a locally selected waveform viewport.
/// Store validated IEEE bits so typed replies retain exact wire equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartStatistics {
    count: u32,
    min: u64,
    max: u64,
    mean: u64,
}

impl ChartStatistics {
    pub fn from_aggregates(count: u32, min: f64, max: f64, mean: f64) -> Option<Self> {
        if !(5..=CHART_STATISTICS_MAX_SAMPLES).contains(&count)
            || !min.is_finite()
            || !max.is_finite()
            || !mean.is_finite()
            || !(min..=max).contains(&mean)
            || !(max - min).is_finite()
        {
            return None;
        }
        Some(Self {
            count,
            min: min.to_bits(),
            max: max.to_bits(),
            mean: mean.to_bits(),
        })
    }
    pub fn count(self) -> u32 {
        self.count
    }
    pub fn min(self) -> f64 {
        f64::from_bits(self.min)
    }
    pub fn max(self) -> f64 {
        f64::from_bits(self.max)
    }
    pub fn mean(self) -> f64 {
        f64::from_bits(self.mean)
    }
    pub fn diff(self) -> f64 {
        self.max() - self.min()
    }
}

/// Deliberately limited roster for the chart preview. It never grants a
/// target; the native desktop chooses the scope before publishing this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartRoster(bool);
impl ChartRoster {
    pub const fn with_statistics(allowed: bool) -> Self {
        Self(allowed)
    }
    pub const fn has_statistics(self) -> bool {
        self.0
    }
}
/// Authenticated native grants are exclusive, not accumulated capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRoster {
    Chart(ChartRoster),
    FactoryOffline,
    UartCapture,
    GhRpcLinkStatus,
    UartIdleClose,
    UartWaitOnlyRehearsal,
    UartDraftOpen,
}
impl From<ChartRoster> for GrantRoster {
    fn from(value: ChartRoster) -> Self {
        Self::Chart(value)
    }
}
impl GrantRoster {
    pub const fn has_statistics(self) -> bool {
        matches!(self, Self::Chart(chart) if chart.has_statistics())
    }
    pub const fn is_factory(self) -> bool {
        matches!(self, Self::FactoryOffline)
    }
    pub const fn is_uart_capture(self) -> bool {
        matches!(self, Self::UartCapture)
    }
    pub const fn is_gh_rpc_link_status(self) -> bool {
        matches!(self, Self::GhRpcLinkStatus)
    }
    pub const fn is_uart_idle_close(self) -> bool {
        matches!(self, Self::UartIdleClose)
    }
    pub const fn is_uart_wait_only_rehearsal(self) -> bool {
        matches!(self, Self::UartWaitOnlyRehearsal)
    }
    pub const fn is_uart_draft_open(self) -> bool {
        matches!(self, Self::UartDraftOpen)
    }
    pub const fn allows(self, body: RequestBody) -> bool {
        match (self, body) {
            (Self::Chart(_), RequestBody::ChartSummary | RequestBody::ChartPause { .. }) => true,
            (Self::Chart(chart), RequestBody::ChartStatistics) => chart.has_statistics(),
            (
                Self::FactoryOffline,
                RequestBody::FactoryOfflineOpen
                | RequestBody::FactoryOfflineRun
                | RequestBody::FactoryOfflineReport
                | RequestBody::FactoryOfflineCancel,
            ) => true,
            (
                Self::UartCapture,
                RequestBody::UartCaptureStart
                | RequestBody::UartCaptureStatus
                | RequestBody::UartCaptureStop,
            ) => true,
            (Self::GhRpcLinkStatus, RequestBody::GhRpcRequestLinkStatus)
            | (Self::UartIdleClose, RequestBody::UartRequestClose)
            | (
                Self::UartWaitOnlyRehearsal,
                RequestBody::UartRehearsalStart
                | RequestBody::UartRehearsalStatus
                | RequestBody::UartRehearsalStop,
            )
            | (Self::UartDraftOpen, RequestBody::UartRequestOpen | RequestBody::UartOpenStatus) => {
                true
            }
            _ => false,
        }
    }

    #[cfg(windows)]
    fn wire(self) -> u8 {
        match self {
            Self::Chart(chart) => u8::from(chart.has_statistics()),
            Self::FactoryOffline => 2,
            Self::UartCapture => 4,
            Self::GhRpcLinkStatus => 5,
            Self::UartIdleClose => 6,
            Self::UartWaitOnlyRehearsal => 7,
            Self::UartDraftOpen => 8,
        }
    }

    #[cfg(windows)]
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 | 1 => Some(Self::Chart(ChartRoster::with_statistics(value == 1))),
            2 => Some(Self::FactoryOffline),
            4 => Some(Self::UartCapture),
            5 => Some(Self::GhRpcLinkStatus),
            6 => Some(Self::UartIdleClose),
            7 => Some(Self::UartWaitOnlyRehearsal),
            8 => Some(Self::UartDraftOpen),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FactoryPhase {
    NotOpen = 0,
    Ready = 1,
    Running = 2,
    AwaitingEnvironment = 3,
    Pass = 4,
    Fail = 5,
    Error = 6,
    Cancelled = 7,
}

impl FactoryPhase {
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::NotOpen),
            1 => Some(Self::Ready),
            2 => Some(Self::Running),
            3 => Some(Self::AwaitingEnvironment),
            4 => Some(Self::Pass),
            5 => Some(Self::Fail),
            6 => Some(Self::Error),
            7 => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Coarse status of the single bundled synthetic fixture, never of hardware.
/// Only measured-step counts; preparation/environment/cleanup are not readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactoryOfflineStatus {
    phase: FactoryPhase,
    total: u8,
    passed: u8,
    failed: u8,
    errors: u8,
    cleanup_complete: bool,
}
impl FactoryOfflineStatus {
    pub const BUNDLED_MEASUREMENTS: u8 = 6;

    pub fn new(
        phase: FactoryPhase,
        total: u8,
        passed: u8,
        failed: u8,
        errors: u8,
        cleanup_complete: bool,
    ) -> Option<Self> {
        use FactoryPhase::*;
        let completed = passed.checked_add(failed)?.checked_add(errors)?;
        if total
            != if phase == NotOpen {
                0
            } else {
                Self::BUNDLED_MEASUREMENTS
            }
            || completed > total
            || cleanup_complete != matches!(phase, Pass | Fail | Error | Cancelled)
            || !match phase {
                NotOpen | Ready => completed == 0,
                Running | AwaitingEnvironment => completed < total && failed == 0 && errors == 0,
                Pass => passed == total,
                Fail => failed > 0 && errors == 0,
                Error | Cancelled => true,
            }
        {
            return None;
        }
        Some(Self {
            phase,
            total,
            passed,
            failed,
            errors,
            cleanup_complete,
        })
    }
    pub fn phase(self) -> FactoryPhase {
        self.phase
    }
    pub fn total(self) -> u8 {
        self.total
    }
    pub fn completed(self) -> u8 {
        self.passed + self.failed + self.errors
    }
    pub fn passed(self) -> u8 {
        self.passed
    }
    pub fn failed(self) -> u8 {
        self.failed
    }
    pub fn errors(self) -> u8 {
        self.errors
    }
    pub fn cleanup_complete(self) -> bool {
        self.cleanup_complete
    }
}
/// Existing service capture lifecycle only. No file, packet or source metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UartCaptureStatus {
    Idle = 0,
    Starting = 1,
    Active = 2,
    Draining = 3,
    Finished = 4,
    Failed = 5,
}
impl UartCaptureStatus {
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Idle),
            1 => Some(Self::Starting),
            2 => Some(Self::Active),
            3 => Some(Self::Draining),
            4 => Some(Self::Finished),
            5 => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Stable coarse failures, never peer names, policy details or local paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Unauthorized,
    Stale,
    Cancelled,
    Busy,
}

/// Status of the one desktop-approved, device-bound, fixed wait-only run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UartRehearsalStatus {
    Idle,
    Running,
    Paused,
    Stopping,
    Completed,
    Stopped,
    Failed,
}

impl UartRehearsalStatus {
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Idle),
            1 => Some(Self::Running),
            2 => Some(Self::Paused),
            3 => Some(Self::Stopping),
            4 => Some(Self::Completed),
            5 => Some(Self::Stopped),
            6 => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The status of the exact locally selected UART draft's one open attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UartOpenStatus {
    Idle,
    Opening,
    Opened,
    Failed,
    Cancelled,
    TimedOut,
}

impl UartOpenStatus {
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Idle),
            1 => Some(Self::Opening),
            2 => Some(Self::Opened),
            3 => Some(Self::Failed),
            4 => Some(Self::Cancelled),
            5 => Some(Self::TimedOut),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyBody {
    ChartSummary(ChartState),
    ChartStatistics(ChartStatistics),
    ChartPaused(ChartState),
    FactoryOffline(FactoryOfflineStatus),
    UartCapture(UartCaptureStatus),
    GhRpcLinkStatusQueued,
    /// The exact transport accepted a close request, not shut down yet.
    CloseRequested,
    UartRehearsal(UartRehearsalStatus),
    OpenRequested,
    UartOpen(UartOpenStatus),
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    pub id: u32,
    pub body: ReplyBody,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid local MCP frame")
}

fn body_len(kind: u8) -> Option<usize> {
    match kind {
        1 | 3..=17 | 0x87 | 0x88 | 0x8a => Some(0),
        2 => Some(8),
        0x81 | 0x82 => Some(10),
        0x83 => Some(1),
        0x84 => Some(28),
        0x85 => Some(6),
        0x86 | 0x89 | 0x8b => Some(1),
        _ => None,
    }
}

fn write_frame(out: &mut impl Write, kind: u8, id: u32, body: &[u8]) -> io::Result<()> {
    if id == 0 || body_len(kind) != Some(body.len()) {
        return Err(invalid());
    }
    let mut frame = [0; HEADER + MAX_BODY];
    frame[..2].copy_from_slice(&MAGIC);
    frame[2] = VERSION;
    frame[3] = kind;
    frame[4] = body.len() as u8;
    frame[5..9].copy_from_slice(&id.to_le_bytes());
    frame[HEADER..HEADER + body.len()].copy_from_slice(body);
    out.write_all(&frame[..HEADER + body.len()])?;
    out.flush()
}

struct Frame {
    id: u32,
    kind: u8,
    body: [u8; MAX_BODY],
}

fn read_frame(input: &mut impl Read, reply: bool) -> io::Result<Option<Frame>> {
    let mut header = [0; HEADER];
    loop {
        match input.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    input.read_exact(&mut header[1..])?;
    let kind = header[3];
    let count = usize::from(header[4]);
    let id = u32::from_le_bytes(header[5..9].try_into().unwrap());
    if header[..2] != MAGIC
        || header[2] != VERSION
        || (kind & 0x80 != 0) != reply
        || body_len(kind) != Some(count)
        || id == 0
    {
        return Err(invalid());
    }
    let mut body = [0; MAX_BODY];
    input.read_exact(&mut body[..count])?;
    Ok(Some(Frame { id, kind, body }))
}

/// Clean EOF between frames returns None; partial EOF is always an error.
pub fn read_request(input: &mut impl Read) -> io::Result<Option<Request>> {
    Ok(read_frame(input, false)?.map(|frame| Request {
        id: frame.id,
        body: match frame.kind {
            1 => RequestBody::ChartSummary,
            3 => RequestBody::ChartStatistics,
            4 => RequestBody::FactoryOfflineOpen,
            5 => RequestBody::FactoryOfflineRun,
            6 => RequestBody::FactoryOfflineReport,
            7 => RequestBody::FactoryOfflineCancel,
            8 => RequestBody::UartCaptureStart,
            9 => RequestBody::UartCaptureStatus,
            10 => RequestBody::UartCaptureStop,
            11 => RequestBody::GhRpcRequestLinkStatus,
            12 => RequestBody::UartRequestClose,
            13 => RequestBody::UartRehearsalStart,
            14 => RequestBody::UartRehearsalStatus,
            15 => RequestBody::UartRehearsalStop,
            16 => RequestBody::UartRequestOpen,
            17 => RequestBody::UartOpenStatus,
            _ => RequestBody::ChartPause {
                expected_revision: u64::from_le_bytes(frame.body[..8].try_into().unwrap()),
            },
        },
    }))
}

pub fn write_request(out: &mut impl Write, request: Request) -> io::Result<()> {
    match request.body {
        RequestBody::ChartSummary => write_frame(out, 1, request.id, &[]),
        RequestBody::ChartStatistics => write_frame(out, 3, request.id, &[]),
        RequestBody::FactoryOfflineOpen => write_frame(out, 4, request.id, &[]),
        RequestBody::FactoryOfflineRun => write_frame(out, 5, request.id, &[]),
        RequestBody::FactoryOfflineReport => write_frame(out, 6, request.id, &[]),
        RequestBody::FactoryOfflineCancel => write_frame(out, 7, request.id, &[]),
        RequestBody::UartCaptureStart => write_frame(out, 8, request.id, &[]),
        RequestBody::UartCaptureStatus => write_frame(out, 9, request.id, &[]),
        RequestBody::UartCaptureStop => write_frame(out, 10, request.id, &[]),
        RequestBody::GhRpcRequestLinkStatus => write_frame(out, 11, request.id, &[]),
        RequestBody::UartRequestClose => write_frame(out, 12, request.id, &[]),
        RequestBody::UartRehearsalStart => write_frame(out, 13, request.id, &[]),
        RequestBody::UartRehearsalStatus => write_frame(out, 14, request.id, &[]),
        RequestBody::UartRehearsalStop => write_frame(out, 15, request.id, &[]),
        RequestBody::UartRequestOpen => write_frame(out, 16, request.id, &[]),
        RequestBody::UartOpenStatus => write_frame(out, 17, request.id, &[]),
        RequestBody::ChartPause { expected_revision } => {
            write_frame(out, 2, request.id, &expected_revision.to_le_bytes())
        }
    }
}

pub fn read_reply(input: &mut impl Read) -> io::Result<Option<Reply>> {
    let Some(frame) = read_frame(input, true)? else {
        return Ok(None);
    };
    let body = match frame.kind {
        0x81 | 0x82 => {
            let transport = match frame.body[0] {
                1 => ChartTransport::Uart,
                2 => ChartTransport::Ble,
                3 => ChartTransport::Tcp,
                _ => return Err(invalid()),
            };
            let paused = match frame.body[1] {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            let revision = u64::from_le_bytes(frame.body[2..10].try_into().unwrap());
            let state = ChartState {
                transport,
                paused,
                revision,
            };
            if frame.kind == 0x81 {
                ReplyBody::ChartSummary(state)
            } else if state.paused {
                ReplyBody::ChartPaused(state)
            } else {
                return Err(invalid());
            }
        }
        0x84 => ReplyBody::ChartStatistics(
            ChartStatistics::from_aggregates(
                u32::from_le_bytes(frame.body[..4].try_into().unwrap()),
                f64::from_le_bytes(frame.body[4..12].try_into().unwrap()),
                f64::from_le_bytes(frame.body[12..20].try_into().unwrap()),
                f64::from_le_bytes(frame.body[20..28].try_into().unwrap()),
            )
            .ok_or_else(invalid)?,
        ),
        0x85 => ReplyBody::FactoryOffline(
            FactoryOfflineStatus::new(
                FactoryPhase::from_wire(frame.body[0]).ok_or_else(invalid)?,
                frame.body[1],
                frame.body[2],
                frame.body[3],
                frame.body[4],
                match frame.body[5] {
                    0 => false,
                    1 => true,
                    _ => return Err(invalid()),
                },
            )
            .ok_or_else(invalid)?,
        ),
        0x87 => ReplyBody::GhRpcLinkStatusQueued,
        0x88 => ReplyBody::CloseRequested,
        0x8a => ReplyBody::OpenRequested,
        0x8b => ReplyBody::UartOpen(UartOpenStatus::from_wire(frame.body[0]).ok_or_else(invalid)?),
        0x89 => ReplyBody::UartRehearsal(
            UartRehearsalStatus::from_wire(frame.body[0]).ok_or_else(invalid)?,
        ),
        0x86 => {
            ReplyBody::UartCapture(UartCaptureStatus::from_wire(frame.body[0]).ok_or_else(invalid)?)
        }
        0x83 => ReplyBody::Refused(match frame.body[0] {
            1 => Refusal::Unauthorized,
            2 => Refusal::Stale,
            3 => Refusal::Cancelled,
            4 => Refusal::Busy,
            _ => return Err(invalid()),
        }),
        _ => return Err(invalid()),
    };
    Ok(Some(Reply { id: frame.id, body }))
}

pub fn write_reply(out: &mut impl Write, reply: Reply) -> io::Result<()> {
    match reply.body {
        ReplyBody::ChartSummary(state) | ReplyBody::ChartPaused(state) => {
            let is_pause = matches!(reply.body, ReplyBody::ChartPaused(_));
            if is_pause && !state.paused {
                return Err(invalid());
            }
            let mut body = [0; 10];
            body[0] = match state.transport {
                ChartTransport::Uart => 1,
                ChartTransport::Ble => 2,
                ChartTransport::Tcp => 3,
            };
            body[1] = u8::from(state.paused);
            body[2..].copy_from_slice(&state.revision.to_le_bytes());
            write_frame(out, if is_pause { 0x82 } else { 0x81 }, reply.id, &body)
        }
        ReplyBody::ChartStatistics(stats) => {
            let mut body = [0; MAX_BODY];
            body[..4].copy_from_slice(&stats.count.to_le_bytes());
            body[4..12].copy_from_slice(&stats.min.to_le_bytes());
            body[12..20].copy_from_slice(&stats.max.to_le_bytes());
            body[20..].copy_from_slice(&stats.mean.to_le_bytes());
            write_frame(out, 0x84, reply.id, &body)
        }
        ReplyBody::FactoryOffline(status) => write_frame(
            out,
            0x85,
            reply.id,
            &[
                status.phase as u8,
                status.total,
                status.passed,
                status.failed,
                status.errors,
                u8::from(status.cleanup_complete),
            ],
        ),
        ReplyBody::UartCapture(state) => write_frame(out, 0x86, reply.id, &[state as u8]),
        ReplyBody::GhRpcLinkStatusQueued => write_frame(out, 0x87, reply.id, &[]),
        ReplyBody::CloseRequested => write_frame(out, 0x88, reply.id, &[]),
        ReplyBody::UartRehearsal(state) => write_frame(out, 0x89, reply.id, &[state as u8]),
        ReplyBody::OpenRequested => write_frame(out, 0x8a, reply.id, &[]),
        ReplyBody::UartOpen(state) => write_frame(out, 0x8b, reply.id, &[state as u8]),
        ReplyBody::Refused(reason) => write_frame(
            out,
            0x83,
            reply.id,
            &[match reason {
                Refusal::Unauthorized => 1,
                Refusal::Stale => 2,
                Refusal::Cancelled => 3,
                Refusal::Busy => 4,
            }],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_wire_v1_fragmentation_back_to_back_and_partial_eof() -> io::Result<()> {
        struct Fragment<'a>(&'a [u8]);
        impl Read for Fragment<'_> {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                let limit = dst.len().min(1);
                self.0.read(&mut dst[..limit])
            }
        }
        let mut bytes = Vec::new();
        let request = Request {
            id: 23,
            body: RequestBody::ChartPause {
                expected_revision: 42,
            },
        };
        write_request(&mut bytes, request)?;
        assert_eq!(&bytes[..9], b"JM\x01\x02\x08\x17\x00\x00\x00");
        for end in 1..bytes.len() {
            assert_eq!(
                read_request(&mut Fragment(&bytes[..end]))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        write_request(
            &mut bytes,
            Request {
                id: 24,
                body: RequestBody::ChartSummary,
            },
        )?;
        let mut input = Fragment(&bytes);
        assert_eq!(read_request(&mut input)?, Some(request));
        assert_eq!(read_request(&mut input)?.unwrap().id, 24);
        assert_eq!(read_request(&mut input)?, None);
        Ok(())
    }

    #[test]
    fn invalid_headers_are_rejected_without_consuming_body_or_next_frame() -> io::Result<()> {
        let mut good = Vec::new();
        write_request(
            &mut good,
            Request {
                id: 1,
                body: RequestBody::ChartSummary,
            },
        )?;
        for (offset, value) in [(0, 0), (2, 0), (3, 0x81), (4, 255), (5, 0)] {
            let mut bad = good.clone();
            bad[offset] = value;
            bad.extend_from_slice(&good);
            let mut input = &bad[..];
            assert_eq!(
                read_request(&mut input).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            // Caller must close on error, not scan for another frame.
            assert_eq!(input, &good);
        }
        Ok(())
    }

    #[test]
    fn uart_draft_open_is_empty_exclusive_and_pollable() -> io::Result<()> {
        let scope = GrantRoster::UartDraftOpen;
        let mut frame = Vec::new();
        for (tag, body) in [
            (16, RequestBody::UartRequestOpen),
            (17, RequestBody::UartOpenStatus),
        ] {
            let request = Request { id: 5, body };
            assert!(scope.allows(body));
            assert!(!GrantRoster::UartIdleClose.allows(body));
            frame.clear();
            write_request(&mut frame, request)?;
            assert_eq!(&frame[3..5], &[tag, 0]);
            assert_eq!(read_request(&mut frame.as_slice())?, Some(request));
            frame[4] = 1;
            frame.push(0);
            assert!(read_request(&mut frame.as_slice()).is_err());
        }
        #[cfg(windows)]
        {
            assert_eq!(scope.wire(), 8);
            assert_eq!(GrantRoster::from_wire(8), Some(scope));
            assert_eq!(GrantRoster::from_wire(3), None);
        }
        assert!(!scope.allows(RequestBody::UartRequestClose));
        for (tag, size, body) in [
            (0x8a, 0, ReplyBody::OpenRequested),
            (0x8b, 1, ReplyBody::UartOpen(UartOpenStatus::Opening)),
        ] {
            frame.clear();
            let reply = Reply { id: 5, body };
            write_reply(&mut frame, reply)?;
            assert_eq!(&frame[3..5], &[tag, size]);
            assert_eq!(read_reply(&mut frame.as_slice())?, Some(reply));
        }
        *frame.last_mut().unwrap() = 6;
        assert!(read_reply(&mut frame.as_slice()).is_err());
        Ok(())
    }

    #[test]
    fn uart_rehearsal_scope_has_three_empty_requests_and_bounded_status() -> io::Result<()> {
        let scope = GrantRoster::UartWaitOnlyRehearsal;
        let mut frame = Vec::new();
        for (tag, body) in [
            (13, RequestBody::UartRehearsalStart),
            (14, RequestBody::UartRehearsalStatus),
            (15, RequestBody::UartRehearsalStop),
        ] {
            assert!(scope.allows(body));
            assert!(!GrantRoster::UartIdleClose.allows(body));
            frame.clear();
            let request = Request { id: 5, body };
            write_request(&mut frame, request)?;
            assert_eq!(&frame[3..5], &[tag, 0]);
            assert_eq!(read_request(&mut frame.as_slice())?, Some(request));
            frame[4] = 1;
            frame.push(0);
            assert!(read_request(&mut frame.as_slice()).is_err());
        }
        assert!(!scope.allows(RequestBody::GhRpcRequestLinkStatus));
        assert!(!scope.allows(RequestBody::UartCaptureStart));
        #[cfg(windows)]
        {
            assert_eq!(scope.wire(), 7);
            assert_eq!(GrantRoster::from_wire(7), Some(scope));
            assert_eq!(GrantRoster::from_wire(3), None);
        }
        frame.clear();
        let reply = Reply {
            id: 5,
            body: ReplyBody::UartRehearsal(UartRehearsalStatus::Paused),
        };
        write_reply(&mut frame, reply)?;
        assert_eq!(&frame[3..5], &[0x89, 1]);
        assert_eq!(read_reply(&mut frame.as_slice())?, Some(reply));
        *frame.last_mut().unwrap() = 7;
        assert!(read_reply(&mut frame.as_slice()).is_err());
        Ok(())
    }

    #[test]
    fn uart_close_wire_is_empty_exclusive_and_advisory() -> io::Result<()> {
        let request = Request {
            id: 7,
            body: RequestBody::UartRequestClose,
        };
        let reply = Reply {
            id: 7,
            body: ReplyBody::CloseRequested,
        };
        let mut frame = Vec::new();
        write_request(&mut frame, request)?;
        assert_eq!(&frame[3..5], &[12, 0]);
        assert_eq!(read_request(&mut frame.as_slice())?, Some(request));
        frame[4] = 1;
        frame.push(0);
        assert!(read_request(&mut frame.as_slice()).is_err());
        frame.clear();
        write_reply(&mut frame, reply)?;
        assert_eq!(&frame[3..5], &[0x88, 0]);
        assert_eq!(read_reply(&mut frame.as_slice())?, Some(reply));
        let close = GrantRoster::UartIdleClose;
        assert!(close.allows(request.body));
        assert!(!close.allows(RequestBody::ChartSummary));
        assert!(!close.allows(RequestBody::UartCaptureStatus));
        assert!(!close.allows(RequestBody::GhRpcRequestLinkStatus));
        assert!(!GrantRoster::GhRpcLinkStatus.allows(request.body));
        #[cfg(windows)]
        {
            assert_eq!(close.wire(), 6);
            assert_eq!(GrantRoster::from_wire(6), Some(close));
            assert_eq!(GrantRoster::from_wire(3), None);
        }
        Ok(())
    }

    #[test]
    fn gh_rpc_link_status_wire_is_empty_and_exclusive() -> io::Result<()> {
        let request = Request {
            id: 1,
            body: RequestBody::GhRpcRequestLinkStatus,
        };
        let reply = Reply {
            id: 1,
            body: ReplyBody::GhRpcLinkStatusQueued,
        };
        let mut bytes = Vec::new();
        write_request(&mut bytes, request)?;
        assert_eq!(&bytes[3..5], &[11, 0]);
        assert_eq!(read_request(&mut bytes.as_slice())?, Some(request));
        bytes[4] = 1;
        bytes.push(0);
        assert!(read_request(&mut bytes.as_slice()).is_err());
        bytes.clear();
        write_reply(&mut bytes, reply)?;
        assert_eq!(&bytes[3..5], &[0x87, 0]);
        assert_eq!(read_reply(&mut bytes.as_slice())?, Some(reply));
        #[cfg(windows)]
        {
            assert_eq!(GrantRoster::GhRpcLinkStatus.wire(), 5);
            assert_eq!(
                GrantRoster::from_wire(5),
                Some(GrantRoster::GhRpcLinkStatus)
            );
            assert_eq!(GrantRoster::from_wire(3), None);
        }
        assert!(GrantRoster::GhRpcLinkStatus.allows(request.body));
        assert!(!GrantRoster::GhRpcLinkStatus.allows(RequestBody::UartCaptureStatus));
        assert!(!GrantRoster::UartCapture.allows(request.body));
        assert!(!GrantRoster::FactoryOffline.allows(request.body));
        Ok(())
    }

    #[test]
    fn uart_capture_wire_limits_to_three_empty_calls_and_one_status_byte() -> io::Result<()> {
        let mut bytes = Vec::new();
        for body in [
            RequestBody::UartCaptureStart,
            RequestBody::UartCaptureStatus,
            RequestBody::UartCaptureStop,
        ] {
            let req = Request { id: 1, body };
            write_request(&mut bytes, req)?;
            assert_eq!(bytes.len(), HEADER);
            assert_eq!(read_request(&mut bytes.as_slice())?, Some(req));
            bytes[4] = 1;
            assert_eq!(
                read_request(&mut bytes.as_slice()).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            bytes.clear();
            assert!(GrantRoster::UartCapture.allows(body));
            assert!(!GrantRoster::Chart(ChartRoster::with_statistics(true)).allows(body));
            assert!(!GrantRoster::FactoryOffline.allows(body));
        }
        assert!(!GrantRoster::UartCapture.allows(RequestBody::FactoryOfflineOpen));
        assert!(!GrantRoster::UartCapture.allows(RequestBody::ChartSummary));
        assert!(!GrantRoster::UartCapture.allows(RequestBody::ChartStatistics));
        #[cfg(windows)]
        {
            assert_eq!(GrantRoster::from_wire(3), None);
            assert_eq!(GrantRoster::from_wire(4), Some(GrantRoster::UartCapture));
            assert_eq!(GrantRoster::FactoryOffline.wire(), 2);
            assert_eq!(
                GrantRoster::Chart(ChartRoster::with_statistics(true)).wire(),
                1
            );
        }
        let reply = Reply {
            id: 2,
            body: ReplyBody::UartCapture(UartCaptureStatus::Draining),
        };
        write_reply(&mut bytes, reply)?;
        assert_eq!(bytes.len(), HEADER + 1);
        assert_eq!(read_reply(&mut bytes.as_slice())?, Some(reply));
        bytes[HEADER] = 99;
        assert_eq!(
            read_reply(&mut bytes.as_slice()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }
    #[test]
    fn factory_wire_rejects_inconsistent_status_and_scope() -> io::Result<()> {
        use FactoryPhase::*;
        assert!(FactoryOfflineStatus::new(Pass, 6, 5, 0, 0, true).is_none());
        assert!(FactoryOfflineStatus::new(Cancelled, 6, 5, 0, 0, false).is_none());
        assert!(FactoryOfflineStatus::new(Ready, 6, 0, 1, 0, false).is_none());
        assert!(FactoryOfflineStatus::new(Error, 6, 3, 4, 0, true).is_none());
        assert!(FactoryOfflineStatus::new(NotOpen, 6, 0, 0, 0, false).is_none());
        let valid = FactoryOfflineStatus::new(Cancelled, 6, 5, 0, 0, true).unwrap();
        let reply = Reply {
            id: 8,
            body: ReplyBody::FactoryOffline(valid),
        };
        let mut frame = Vec::new();
        write_reply(&mut frame, reply)?;
        assert_eq!(read_reply(&mut &frame[..])?, Some(reply));
        frame[HEADER + 5] = 2;
        assert_eq!(
            read_reply(&mut &frame[..]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(GrantRoster::FactoryOffline.allows(RequestBody::FactoryOfflineReport));
        assert!(!GrantRoster::FactoryOffline.allows(RequestBody::ChartSummary));
        assert!(
            !GrantRoster::Chart(ChartRoster::with_statistics(true))
                .allows(RequestBody::FactoryOfflineRun)
        );
        Ok(())
    }
    #[test]
    fn chart_statistics_are_bounded_finite_and_round_trip() -> io::Result<()> {
        for (count, min, max, mean) in [
            (4, 0.0, 2.0, 1.0),
            (65_537, 0.0, 2.0, 1.0),
            (5, 0.0, 2.0, f64::NAN),
            (5, 0.0, 2.0, 3.0),
            (5, -f64::MAX, f64::MAX, 0.0),
        ] {
            assert!(ChartStatistics::from_aggregates(count, min, max, mean).is_none());
        }
        let stats = ChartStatistics::from_aggregates(5, 1.0, 4.0, 2.0).unwrap();
        let mut frame = Vec::new();
        let reply = Reply {
            id: 1,
            body: ReplyBody::ChartStatistics(stats),
        };
        write_reply(&mut frame, reply)?;
        assert_eq!(read_reply(&mut &frame[..])?, Some(reply));
        assert_eq!(stats.diff(), 3.0);
        frame[HEADER..HEADER + 4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            read_reply(&mut &frame[..]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }
    #[test]
    fn reply_round_trip_validates_transport_bool_and_pause_postcondition() -> io::Result<()> {
        let status = ChartState {
            transport: ChartTransport::Ble,
            paused: true,
            revision: 99,
        };
        let reply = Reply {
            id: 1,
            body: ReplyBody::ChartPaused(status),
        };
        let mut bytes = Vec::new();
        write_reply(&mut bytes, reply)?;
        assert_eq!(read_reply(&mut &bytes[..])?, Some(reply));
        for (offset, value) in [(HEADER, 4), (HEADER + 1, 2), (HEADER + 1, 0)] {
            let mut invalid = bytes.clone();
            invalid[offset] = value;
            assert_eq!(
                read_reply(&mut &invalid[..]).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        Ok(())
    }
}
