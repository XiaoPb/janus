//! Bounded, privacy-safe diagnostic metadata shared across layers.
//!
//! Never pass device text, payloads, addresses, credentials, user paths or debug
//! formatting to this module. The terminal owner reports one incident, reusing
//! its ID for the visible failure and persisted log. An ID does not prove disk I/O.
use crate::SessionKey;
use std::{
    fmt, io,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

macro_rules! labels {
    ($name:ident {$($variant:ident => $label:literal),+ $(,)?}) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }
        impl $name { pub const fn label(self) -> &'static str { match self { $(Self::$variant => $label),+ } } }
    };
}
labels!(Domain { App=>"app", Uart=>"uart", Ble=>"ble", Tcp=>"tcp", Rfc2217=>"rfc2217", Udp=>"udp", Rtt=>"rtt", RttBridge=>"rtt_bridge", Mqtt=>"mqtt", CsvReplay=>"csv_replay", Protocol=>"protocol", Modbus=>"modbus", Capture=>"capture", Plot=>"plot", Automation=>"automation", Lua=>"lua", Mcp=>"mcp", Ota=>"ota", Update=>"update", Install=>"install", Other=>"other" });
labels!(Operation { Start=>"start", Stop=>"stop", Open=>"open", Close=>"close", Scan=>"scan", ProbeOpen=>"probe_open", Attach=>"attach", Inspect=>"inspect", Read=>"read", Write=>"write", Send=>"send", Receive=>"receive", Configure=>"configure", Command=>"command", Request=>"request", Validate=>"validate", Save=>"save", Launch=>"launch", Execute=>"execute", Check=>"check", Probe=>"probe", Upgrade=>"upgrade", Download=>"download", Restart=>"restart", Reset=>"reset", CaptureStart=>"capture_start", CaptureStop=>"capture_stop", CaptureWrite=>"capture_write", Decode=>"decode", Bind=>"bind", Poll=>"poll", Unknown=>"unknown" });
labels!(Reason { Invalid=>"invalid", Denied=>"denied", Unavailable=>"unavailable", Timeout=>"timeout", AwaitingReply=>"awaiting_reply", Failed=>"failed", Mismatch=>"mismatch", Integrity=>"integrity", Network=>"network", Io=>"io", Cancelled=>"cancelled", NotFound=>"not_found", PermissionDenied=>"permission_denied", Unsupported=>"unsupported", Busy=>"busy", NotOpen=>"not_open", AlreadyOpen=>"already_open", QueueFull=>"queue_full", Disconnected=>"disconnected", UsbCommunication=>"usb_communication", DriverMissing=>"driver_missing", DriverIncompatible=>"driver_incompatible", ProtocolException=>"protocol_exception", InvalidResponse=>"invalid_response", WorkerMismatch=>"worker_mismatch", ResourceLimit=>"resource_limit", Conflict=>"conflict", NeedsRestart=>"needs_restart", RecoveryRequired=>"recovery_required", Unknown=>"unknown" });
labels!(DriverStatus { Missing=>"missing", Incompatible=>"incompatible", Compatible=>"compatible", Busy=>"busy", Unknown=>"unknown", NotApplicable=>"not_applicable" });
labels!(ProbeKind { JLink=>"jlink", CmsisDap=>"cmsis_dap", StLink=>"stlink", Other=>"other" });
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    Warn,
    Error,
}

/// Process-local sequence correlated with a unique log-run prefix/timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiagnosticId {
    process: u32,
    sequence: u64,
}
impl DiagnosticId {
    pub const fn parts(self) -> (u32, u64) {
        (self.process, self.sequence)
    }
    /// Restore only a validated receipt's process/sequence. IDs are not credentials.
    pub const fn from_parts(process: u32, sequence: u64) -> Option<Self> {
        if process == 0 || sequence == 0 {
            None
        } else {
            Some(Self { process, sequence })
        }
    }
}
impl fmt::Display for DiagnosticId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "J{}-{}", self.process, self.sequence)
    }
}
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DriverDiagnostic {
    pub status: DriverStatus,
    pub problem: Option<u32>,
    pub node_status: Option<u32>,
}
impl DriverDiagnostic {
    pub const fn new(status: DriverStatus) -> Self {
        Self {
            status,
            problem: None,
            node_status: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Incident {
    pub id: DiagnosticId,
    pub domain: Domain,
    pub operation: Operation,
    pub reason: Reason,
    pub severity: Severity,
    pub session: Option<SessionKey>,
    pub request: Option<u64>,
    pub io_kind: Option<io::ErrorKind>,
    pub os_code: Option<i32>,
    pub driver: Option<DriverDiagnostic>,
    pub probe: Option<ProbeKind>,
}
impl Incident {
    pub fn new(domain: Domain, operation: Operation, reason: Reason, severity: Severity) -> Self {
        Self {
            id: DiagnosticId {
                process: std::process::id(),
                sequence: NEXT.fetch_add(1, Ordering::Relaxed),
            },
            domain,
            operation,
            reason,
            severity,
            session: None,
            request: None,
            io_kind: None,
            os_code: None,
            driver: None,
            probe: None,
        }
    }
    #[must_use]
    pub fn with_session(mut self, key: SessionKey) -> Self {
        self.session = Some(key);
        self
    }
    #[must_use]
    pub fn with_request(mut self, id: u64) -> Self {
        self.request = Some(id);
        self
    }
    #[must_use]
    pub fn with_io(mut self, kind: io::ErrorKind, code: Option<i32>) -> Self {
        self.io_kind = Some(kind);
        self.os_code = code;
        self
    }
    #[must_use]
    pub fn with_driver(mut self, driver: DriverDiagnostic) -> Self {
        self.driver = Some(driver);
        self
    }
    #[must_use]
    pub fn with_probe(mut self, probe: ProbeKind) -> Self {
        self.probe = Some(probe);
        self
    }
}
impl fmt::Display for Incident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "id={} domain={} operation={} reason={}",
            self.id,
            self.domain.label(),
            self.operation.label(),
            self.reason.label()
        )?;
        if let Some(key) = self.session {
            write!(f, " session={} epoch={}", key.session_id, key.epoch)?;
        }
        if let Some(request) = self.request {
            write!(f, " request={request}")?;
        }
        if let Some(kind) = self.io_kind {
            write!(f, " io_kind={kind:?}")?;
        }
        if let Some(code) = self.os_code {
            write!(f, " os_code={code}")?;
        }
        if let Some(probe) = self.probe {
            write!(f, " probe={}", probe.label())?;
        }
        if let Some(driver) = self.driver {
            write!(f, " driver={}", driver.status.label())?;
            if let Some(problem) = driver.problem {
                write!(f, " pnp_problem={problem}")?;
            }
            if let Some(status) = driver.node_status {
                write!(f, " pnp_status=0x{status:08X}")?;
            }
        }
        Ok(())
    }
}
static SINK: OnceLock<fn(Incident)> = OnceLock::new();
/// Install once, only by the real desktop logger (fixtures remain isolated).
pub fn install_sink(sink: fn(Incident)) -> bool {
    SINK.set(sink).is_ok()
}
/// Report once at the terminal owner; no synchronous I/O.
pub fn report(incident: Incident) -> DiagnosticId {
    if let Some(sink) = SINK.get() {
        sink(incident);
    }
    incident.id
}
pub fn reason_from_io(kind: io::ErrorKind) -> Reason {
    match kind {
        io::ErrorKind::PermissionDenied => Reason::PermissionDenied,
        io::ErrorKind::TimedOut => Reason::Timeout,
        io::ErrorKind::NotFound => Reason::NotFound,
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => Reason::Invalid,
        io::ErrorKind::Unsupported => Reason::Unsupported,
        io::ErrorKind::AlreadyExists | io::ErrorKind::AddrInUse => Reason::Conflict,
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::NotConnected
        | io::ErrorKind::BrokenPipe => Reason::Network,
        _ => Reason::Io,
    }
}
/// Internal wrapper: preserve the original I/O error for UI display/source,
/// while attaching only finite safe metadata to the diagnostic sink.
#[derive(Debug)]
pub struct ReportedError {
    pub incident: Incident,
    source: io::Error,
}
impl fmt::Display for ReportedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]", self.source, self.incident.id)
    }
}
impl std::error::Error for ReportedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}
pub fn incident_from_io(error: &io::Error) -> Option<Incident> {
    error
        .get_ref()?
        .downcast_ref::<ReportedError>()
        .map(|e| e.incident)
}
/// Idempotent at service boundaries, no duplicate reports when forwarding.
pub fn reported_io(incident: Incident, source: io::Error) -> io::Error {
    if incident_from_io(&source).is_some() {
        return source;
    }
    report(incident);
    io::Error::new(source.kind(), ReportedError { incident, source })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_fields_are_finite_and_never_render_io_error_text() {
        let underlying = io::Error::new(
            io::ErrorKind::PermissionDenied,
            "BEARER_secret\r\nC:\\private\\payload",
        );
        let diag = Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::UsbCommunication,
            Severity::Error,
        )
        .with_io(underlying.kind(), underlying.raw_os_error())
        .with_probe(ProbeKind::JLink)
        .with_driver(DriverDiagnostic {
            status: DriverStatus::Missing,
            problem: Some(28),
            node_status: Some(0x400),
        });
        let line = diag.to_string();
        assert!(line.contains("domain=rtt operation=probe_open reason=usb_communication"));
        assert!(line.contains("io_kind=PermissionDenied probe=jlink driver=missing pnp_problem=28 pnp_status=0x00000400"));
        assert!(!line.contains("secret") && !line.contains("private") && !line.contains('\n'));
        assert_eq!(report(diag), diag.id);
        let error = reported_io(diag, underlying);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(incident_from_io(&error), Some(diag));
        let other = Incident::new(Domain::App, Operation::Open, Reason::Io, Severity::Error);
        let forwarded = reported_io(other, error);
        assert_eq!(incident_from_io(&forwarded), Some(diag));
        assert!(forwarded.to_string().ends_with(&format!(" [{}]", diag.id)));
        assert_ne!(
            Incident::new(
                Domain::Rtt,
                Operation::ProbeOpen,
                Reason::UsbCommunication,
                Severity::Error
            )
            .id,
            diag.id
        );
    }
}
