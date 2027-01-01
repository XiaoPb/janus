//! Native RTT owns a single probe and never exposes general memory operations.

#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_contract.rs"]
mod rtt_vendor_contract;
#[cfg(all(windows, feature = "rtt-vendor-native"))]
#[path = "rtt_vendor_discovery.rs"]
mod rtt_vendor_discovery;
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_host.rs"]
mod rtt_vendor_host;
#[cfg(all(target_os = "linux", feature = "rtt-vendor-native"))]
#[path = "rtt_vendor_linux.rs"]
mod rtt_vendor_linux;
#[cfg(all(target_os = "macos", feature = "rtt-vendor-native"))]
#[path = "rtt_vendor_macos.rs"]
mod rtt_vendor_macos;
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_native.rs"]
mod rtt_vendor_native;
#[cfg(all(windows, feature = "rtt-vendor-native"))]
#[path = "rtt_vendor_parent.rs"]
mod rtt_vendor_parent;
#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_parent_unix.rs"]
mod rtt_vendor_parent;
#[cfg(any(test, all(windows, feature = "rtt-vendor-native")))]
#[path = "rtt_vendor_policy.rs"]
mod rtt_vendor_policy;
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_process.rs"]
mod rtt_vendor_process;
#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_unix.rs"]
mod rtt_vendor_unix;
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[path = "rtt_vendor_worker.rs"]
mod rtt_vendor_worker;
#[cfg(any(windows, test))]
#[path = "rtt_windows_driver.rs"]
mod windows_driver;
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, Route, RttResetMethod, Session},
};
use probe_rs::{
    Permissions,
    architecture::arm::{ArmError, DapError},
    config::MemoryRegion,
    probe::{DebugProbeError, DebugProbeInfo, WireProtocol, list::Lister},
    rtt::Rtt,
};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::PathBuf,
    sync::{
        Arc, LazyLock, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, TransportError>;
const IDLE: Duration = Duration::from_millis(10);
const MAX_ACTIVE_POLLS: usize = 16;
// Descriptor directory is separate from the set of explicitly polled Up
// channels. 255 is reserved by the private wire format for absent selection.
pub const MAX_CATALOG_CHANNELS: usize = 255;
pub const MAX_SELECTED_UP: usize = 16;
pub const DEFAULT_SPEED_KHZ: u32 = 0; // Auto; manual input must be nonzero.
const OTHER_AUTO_SPEED_KHZ: u32 = 1_000;
const AUTO_STABLE_CAP_KHZ: u32 = 4_000;
pub const MIN_SPEED_KHZ: u32 = 1;
pub const MAX_SPEED_KHZ: u32 = 50_000;
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_FIRMWARE: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProbeId {
    vendor: u16,
    product: u16,
    serial: Option<String>,
    interface: Option<u8>,
    kind: String,
}
impl ProbeId {
    /// Local, explicitly requested recording filename identity; never use
    /// this in diagnostics, discovery output, or remote access grants.
    pub fn recording_serial(&self) -> Option<&str> {
        self.serial.as_deref().filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    }

    /// Exact, nonempty serial match for a locally selected probe. Does not
    /// enumerate hardware, expose the identifier, or confer access.
    pub fn matches_serial(&self, serial: &str) -> bool {
        !serial.trim().is_empty() && self.serial.as_deref() == Some(serial)
    }

    /// Local-only human confirmation label. The opaque witness still binds the
    /// entire ProbeId; this intentionally cannot identify a probe by suffix.
    pub fn reset_preview_label(&self) -> String {
        let suffix = self.serial.as_deref().and_then(|serial| {
            let bytes = serial.as_bytes();
            if bytes.len() <= 4 {
                return None;
            }
            let tail = &bytes[bytes.len() - 4..];
            tail.iter()
                .all(u8::is_ascii_alphanumeric)
                .then(|| std::str::from_utf8(tail).ok())
                .flatten()
        });
        let interface = self
            .interface
            .map_or_else(|| "--".to_owned(), |mi| format!("{mi:02X}"));
        format!(
            "{} {:04X}:{:04X} MI {} / S/N ...{}",
            self.kind,
            self.vendor,
            self.product,
            interface,
            suffix.unwrap_or("****")
        )
    }

    /// A native SEGGER selection needs one exact numeric J-Link USB identity.
    /// Runtime enumeration/driver and Worker ownership still validate it.
    pub fn supports_vendor_native(&self) -> bool {
        self.vendor == 0x1366
            && self.product != 0
            && self.kind == "J-Link"
            && self.serial.as_ref().is_some_and(|s| {
                !s.is_empty()
                    && s.len() <= 16
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && s.parse::<u32>().is_ok_and(|n| n != 0)
            })
    }
}
impl From<&DebugProbeInfo> for ProbeId {
    fn from(info: &DebugProbeInfo) -> Self {
        Self {
            vendor: info.vendor_id,
            product: info.product_id,
            serial: info.serial_number.clone(),
            interface: info.interface,
            kind: info.probe_type(),
        }
    }
}

use janus_core::diagnostic::{Domain, Incident, Operation, ProbeKind, Reason, Severity};
pub use janus_core::diagnostic::{DriverDiagnostic, DriverStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorStage {
    Fallback,
    Discover,
    DiscoverCheck(u8, u8),
    Launch,
    Open,
    Catalog,
    Read,
    Write,
    Close,
    CloseReceipt,
    WorkerExit,
    Phase(u8),
    Address,
    Channels,
}
impl VendorStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fallback => "fallback",
            Self::Discover => "discover",
            Self::DiscoverCheck(..) => "discover_check",
            Self::Launch => "launch",
            Self::Open => "open",
            Self::Catalog => "catalog",
            Self::Read => "read",
            Self::Write => "write",
            Self::Close => "close",
            Self::CloseReceipt => "close_receipt",
            Self::WorkerExit => "worker_exit",
            Self::Phase(n) => match n {
                0 => "resolve",
                1 => "disable_fw_update",
                2 => "select_probe",
                3 => "open_probe",
                4 => "force_attach",
                5 => "inhibit_retries",
                6 => "disable_stop_mode",
                7 => "preserve_run_state",
                8 => "verify_firmware",
                9 => "interface_rate",
                10 => "select_device",
                11 => "connect",
                12 => "set_address",
                13 => "start_rtt",
                14 => "catalog",
                15 => "stop_rtt",
                16 => "close_probe",
                _ => "unknown_phase",
            },
            Self::Address => "address",
            Self::Channels => "channels",
        }
    }
}
fn discovery_cause(n: u8) -> &'static str {
    match n {
        1 => "install_missing",
        2 => "path_rejected",
        3 => "acl_rejected",
        4 => "install_io",
        5 => "pe_invalid",
        6 => "version_metadata_mismatch",
        7 => "unsigned_dll",
        8 => "authenticode_failed",
        9 => "authenticode_close_failed",
        10 => "publisher_unverified",
        11 => "file_identity_changed",
        12 => "ambiguous_install",
        13 => "required_export_missing_or_invalid",
        14 => "invalid_imports",
        _ => "no_eligible_install",
    }
}
fn discovery_source(n: u8) -> &'static str {
    match n {
        1 => "standard",
        2 => "registry_official",
        3 => "registry_uninstall",
        4 => "registry_user_hint",
        5 => "protected_install",
        _ => "none",
    }
}
#[derive(Clone, Copy, Debug)]
pub struct VendorReport {
    pub id: janus_core::diagnostic::DiagnosticId,
    pub stage: VendorStage,
    pub success: bool,
    pub elapsed_ms: u32,
    pub version: u32,
    pub detail: u32,
    pub source: Option<Incident>,
}
impl std::fmt::Display for VendorReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "id={} backend={} stage={} result={} elapsed_ms={} dll_version=",
            self.id,
            if cfg!(target_os = "linux") {
                "segger_so"
            } else if cfg!(target_os = "macos") {
                "segger_dylib"
            } else {
                "segger_dll"
            },
            self.stage.label(),
            if self.success { "ok" } else { "failed" },
            self.elapsed_ms,
        )?;
        if self.version == 0 {
            f.write_str("unknown")?;
        } else {
            write!(f, "{}", self.version)?;
        }
        match self.stage {
            VendorStage::Address => write!(f, " rtt_address=0x{:08X}", self.detail)?,
            VendorStage::Discover if !self.success => write!(
                f,
                " cause={}",
                match self.detail {
                    10 => "install_missing",
                    11 => "install_rejected",
                    12 => "verification_timeout",
                    13 => "install_io",
                    n @ 21..=34 => discovery_cause((n - 20) as u8),
                    _ => "no_eligible_install",
                }
            )?,
            VendorStage::Discover => write!(f, " source={}", discovery_source(self.detail as u8))?,
            VendorStage::DiscoverCheck(cause, source) => write!(
                f,
                " cause={} source={} code=0x{:08X}",
                discovery_cause(cause),
                discovery_source(source),
                self.detail
            )?,
            VendorStage::CloseReceipt if !self.success => write!(
                f,
                " cause={}",
                match self.detail {
                    1 => "timeout",
                    2 => "invalid_receipt",
                    3 => "broken_pipe",
                    _ => "io_error",
                }
            )?,
            VendorStage::WorkerExit if !self.success => write!(
                f,
                " cause={}",
                match self.detail {
                    1 => "forced_exit",
                    2 => "nonzero_exit",
                    3 => "unclean_pipe",
                    4 => "wait_failed",
                    _ => "unknown",
                }
            )?,
            VendorStage::Channels => write!(
                f,
                " up_count={} down_count={}",
                self.detail >> 16,
                self.detail & 65535
            )?,
            _ if self.detail != 0 => write!(f, " code={}", self.detail as i32)?,
            _ => {}
        }
        if let Some(source) = self.source {
            write!(f, " original_probe_open={{ {source} }}")?;
        }
        Ok(())
    }
}
static VENDOR_REPORTER: OnceLock<fn(VendorReport)> = OnceLock::new();
pub fn set_vendor_reporter(reporter: fn(VendorReport)) {
    let _ = VENDOR_REPORTER.set(reporter);
}
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
fn vendor_report(report: VendorReport) {
    if let Some(sink) = VENDOR_REPORTER.get() {
        sink(report);
    }
}
/// Worker entry is checked before normal UI startup. Never run a worker on a
/// target without its independently validated installed profile and IPC config.
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
pub fn vendor_worker_entry() -> std::io::Result<()> {
    rtt_vendor_parent::verify()?;
    rtt_vendor_worker::serve(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        rtt_vendor_native::NativeVendor::verified,
    )
}

fn probe_kind(id: &ProbeId) -> ProbeKind {
    match id.kind.as_str() {
        "J-Link" => ProbeKind::JLink,
        "CMSIS-DAP" => ProbeKind::CmsisDap,
        "ST-Link" => ProbeKind::StLink,
        _ => ProbeKind::Other,
    }
}

fn observe_driver(id: &ProbeId) -> DriverDiagnostic {
    if probe_kind(id) != ProbeKind::JLink || id.vendor != 0x1366 {
        return DriverDiagnostic::new(DriverStatus::NotApplicable);
    }
    #[cfg(windows)]
    {
        windows_driver::query(id.vendor, id.product, id.serial.as_deref(), id.interface)
    }
    #[cfg(not(windows))]
    {
        DriverDiagnostic::new(DriverStatus::NotApplicable)
    }
}

/// Reports selected-probe driver metadata without opening the probe, selecting
/// a target, or modifying the OS. Compatible is not proof of access.
pub fn probe_driver_status(id: &ProbeId) -> DriverDiagnostic {
    #[cfg(windows)]
    if probe_kind(id) == ProbeKind::JLink && id.vendor == 0x1366 && OPEN.lock().contains_key(id) {
        return DriverDiagnostic::new(DriverStatus::Busy);
    }
    observe_driver(id)
}

// probe-rs 0.32 JLinkFactory::open_error erases nusb 0.2.9's typed source
// into io::Error::other. Qualify only its exact claim-interface incompatibility
// message and known help suffix; generic Other, permission or busy errors must
// never select a different backend. This text is not retained or logged.
fn jlink_binding_rejected(source: &std::io::Error) -> bool {
    if source.kind() != std::io::ErrorKind::Other || source.raw_os_error().is_some() {
        return false;
    }
    let text = source.to_string();
    let prefix =
        "error while taking control over USB device: incompatible driver is installed for this ";
    let suffix = "(this error may be caused by not having the WinUSB driver installed; use Zadig (https://zadig.akeo.ie/) to install it for the J-Link device; this will replace the SEGGER J-Link driver)";
    text.strip_prefix(prefix)
        .and_then(|v| v.strip_suffix(suffix))
        .is_some_and(|v| matches!(v, "device" | "interface"))
}
fn probe_incident(operation: Operation, error: &(dyn std::error::Error + 'static)) -> Incident {
    // Read the typed source chain before any Display/Debug conversion.
    // Only a bounded kind and the real numeric OS error are retained.
    let mut reason = Reason::Failed;
    let mut usb = false;
    let mut exact_incompatible = false;
    let mut io = None;
    let mut current = Some(error);
    for _ in 0..16 {
        let Some(error) = current else { break };
        if let Some(probe) = error.downcast_ref::<DebugProbeError>() {
            match probe {
                DebugProbeError::Usb(source) => {
                    usb = true;
                    exact_incompatible =
                        operation == Operation::ProbeOpen && jlink_binding_rejected(source);
                    io = Some((source.kind(), source.raw_os_error()));
                }
                DebugProbeError::Timeout => reason = Reason::Timeout,
                DebugProbeError::TargetNotFound => reason = Reason::NotFound,
                DebugProbeError::ProbeCouldNotBeCreated(_) => reason = Reason::Unavailable,
                DebugProbeError::UnsupportedProtocol(_)
                | DebugProbeError::UnsupportedSpeed(_)
                | DebugProbeError::InterfaceNotAvailable { .. }
                | DebugProbeError::NotImplemented { .. }
                | DebugProbeError::CommandNotSupportedByProbe { .. } => {
                    reason = Reason::Unsupported
                }
                DebugProbeError::NotAttached => reason = Reason::NotOpen,
                DebugProbeError::Attached => reason = Reason::Busy,
                _ => {}
            }
        }
        if let Some(probe) = error.downcast_ref::<probe_rs::Error>() {
            match probe {
                probe_rs::Error::Timeout => reason = Reason::Timeout,
                probe_rs::Error::CoreNotFound(_) | probe_rs::Error::ChipNotFound(_) => {
                    reason = Reason::NotFound
                }
                probe_rs::Error::MissingPermissions(_) => reason = Reason::PermissionDenied,
                _ => {}
            }
        }
        if let Some(source) = error.downcast_ref::<std::io::Error>() {
            if io.is_none() {
                io = Some((source.kind(), source.raw_os_error()));
            }
            if reason == Reason::Failed {
                reason = janus_core::diagnostic::reason_from_io(source.kind());
            }
        }
        current = error.source();
    }
    if usb {
        reason = if exact_incompatible {
            Reason::DriverIncompatible
        } else {
            Reason::UsbCommunication
        };
    }
    let incident = Incident::new(Domain::Rtt, operation, reason, Severity::Error);
    match io {
        Some((kind, code)) => incident.with_io(kind, code),
        None => incident,
    }
}

// Only Windows J-Link gets a driver observation. This is a non-blocking
// decision with respect to access: no outcome (even Missing) blocks an open.
fn preflight_driver(id: &ProbeId, uniquely_selected: bool) -> Option<DriverDiagnostic> {
    if cfg!(windows) && probe_kind(id) == ProbeKind::JLink && id.vendor == 0x1366 {
        Some(if uniquely_selected {
            // This invocation owns Claim; do not misclassify our own local
            // reservation as another user. Only PnP metadata is read here.
            observe_driver(id)
        } else {
            DriverDiagnostic::new(DriverStatus::Unknown)
        })
    } else {
        None
    }
}

fn failed_probe_selection(id: &ProbeId, reason: Reason, message: &'static str) -> TransportError {
    let incident = Incident::new(Domain::Rtt, Operation::ProbeOpen, reason, Severity::Error)
        .with_probe(probe_kind(id));
    let incident = match preflight_driver(id, false) {
        Some(driver) => incident.with_driver(driver),
        None => incident,
    };
    TransportError::Diagnosed {
        incident,
        message: format!("open failed: {message}"),
    }
}

fn typed_probe_error(
    id: &ProbeId,
    operation: Operation,
    error: &(dyn std::error::Error + 'static),
    original_message: String,
    driver: Option<DriverDiagnostic>,
) -> TransportError {
    let mut incident = probe_incident(operation, error).with_probe(probe_kind(id));
    if operation == Operation::ProbeOpen
        && let Some(driver) = driver
    {
        incident = incident.with_driver(driver);
    }
    TransportError::Diagnosed {
        incident,
        message: original_message,
    }
}
#[derive(Clone, Debug)]
pub struct ProbeChoice {
    pub id: ProbeId,
    pub name: String,
}

/// Ignore indistinguishable entries rather than opening a different unit.
pub fn list_probes() -> Vec<ProbeChoice> {
    let probes = Lister::new().list_all();
    let ids: Vec<_> = probes.iter().map(ProbeId::from).collect();
    probes
        .into_iter()
        .zip(&ids)
        .filter(|(_, id)| ids.iter().filter(|other| *other == *id).count() == 1)
        .map(|(probe, id)| ProbeChoice {
            id: id.clone(),
            name: probe.to_string(),
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Location {
    Auto,
    Quick,
    Address(u64),
    Elf(PathBuf),
}

/// USB backend selection, independent of user/local admission.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Backend {
    #[default]
    Auto,
    ProbeRs,
    SeggerNative,
}
impl Backend {
    pub const fn auto_fallback(self, windows: bool, local: bool) -> bool {
        matches!(self, Self::Auto) && windows && local
    }
    pub const fn explicit_native(self, local: bool) -> bool {
        matches!(self, Self::SeggerNative) && local
    }
}
/// The executable has an approved native platform/ABI profile. The installed
/// library and exact selected probe are independently checked on connection.
pub fn vendor_backend_available() -> bool {
    #[cfg(all(windows, target_arch = "x86_64", feature = "rtt-vendor-native"))]
    return true;
    #[cfg(all(
        any(target_os = "linux", target_os = "macos"),
        feature = "rtt-vendor-native"
    ))]
    return rtt_vendor_unix::backend_supported();
    #[allow(unreachable_code)]
    false
}

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos"),
    feature = "rtt-vendor-native"
))]
#[test]
fn unix_vendor_availability_matches_actual_loader_architecture_without_installation() {
    assert_eq!(
        vendor_backend_available(),
        cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
    );
    assert_eq!(
        vendor_backend_available(),
        rtt_vendor_unix::backend_supported()
    );
}

#[derive(Clone, Debug)]
pub struct Config {
    pub backend: Backend,
    pub probe: ProbeId,
    pub chip: String,
    pub core: usize,
    /// Requested debug interface rate in kHz; zero selects Auto.
    pub speed_khz: u32,
    pub location: Location,
    pub up: Option<u8>,
    pub additional_up: Vec<u8>,
    pub down: Option<u8>,
    /// Only an explicitly local UI connection permits installed vendor execution.
    pub allow_vendor_fallback: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelInfo {
    pub number: usize,
    pub name: Option<String>,
    pub capacity: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RateInfo {
    /// Zero selects Auto.
    pub requested_khz: u32,
    /// Probe-reported configured rate used for RTT.
    pub actual_khz: u32,
    /// Highest accepted J-Link rate within application limits, only in Auto.
    pub maximum_khz: Option<u32>,
    pub maximum_at_ceiling: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub address: u64,
    pub up: Vec<ChannelInfo>,
    pub down: Vec<ChannelInfo>,
    pub rate: RateInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaimState {
    Active,
    Quarantined,
}
static OPEN: LazyLock<parking_lot::Mutex<HashMap<ProbeId, ClaimState>>> =
    LazyLock::new(Default::default);

struct Claim(ProbeId, bool);
impl Claim {
    fn take(id: &ProbeId) -> Result<Self> {
        use std::collections::hash_map::Entry;
        match OPEN.lock().entry(id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(ClaimState::Active);
                Ok(Self(id.clone(), true))
            }
            Entry::Occupied(entry) if *entry.get() == ClaimState::Quarantined => {
                Err(TransportError::Diagnosed {
                    incident: Incident::new(
                        Domain::Rtt, Operation::ProbeOpen, Reason::RecoveryRequired, Severity::Error,
                    ).with_probe(probe_kind(id)),
                    message: "SEGGER RTT: previous probe release was not confirmed. Close Janus completely, check probe and target state, then reconnect.".into(),
                })
            }
            Entry::Occupied(_) => Err(TransportError::AlreadyOpen),
        }
    }
    #[cfg(all(
        any(windows, target_os = "linux", target_os = "macos"),
        feature = "rtt-vendor-native"
    ))]
    fn quarantine(mut self) {
        OPEN.lock().insert(self.0.clone(), ClaimState::Quarantined);
        self.1 = false;
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        if self.1 {
            OPEN.lock().remove(&self.0);
        }
    }
}

/// Resolve an actual ELF/AXF RTT symbol without opening any hardware.
pub fn resolve_elf_address(path: &std::path::Path) -> Result<u64> {
    address(&Location::Elf(path.to_owned()))
}
fn address(location: &Location) -> Result<u64> {
    let addr = match location {
        Location::Auto | Location::Quick => {
            return Err(invalid("RTT discovery requires a connected target"));
        }
        Location::Address(addr) => *addr,
        Location::Elf(path) => {
            let file = std::fs::File::open(path).map_err(open_error)?;
            let mut data = Vec::new();
            file.take(MAX_FIRMWARE + 1)
                .read_to_end(&mut data)
                .map_err(open_error)?;
            if data.len() as u64 > MAX_FIRMWARE || !data.starts_with(b"\x7fELF") {
                return Err(invalid("expected an ELF file of at most 128 MiB"));
            }
            probe_rs::rtt::find_rtt_control_block_in_raw_file(&data)
                .map_err(open_error)?
                .ok_or_else(|| invalid("ELF has no _SEGGER_RTT symbol"))?
        }
    };
    if addr == 0 || addr % 4 != 0 || addr.checked_add(Rtt::control_block_size() as u64).is_none() {
        return Err(invalid("invalid RTT control block address"));
    }
    Ok(addr)
}

/// Find useful completion choices without rendering thousands of items.
pub fn chip_choices(query: &str) -> Vec<String> {
    static CHIPS: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
        let registry = probe_rs::config::Registry::from_builtin_families();
        let mut chips = registry
            .families()
            .iter()
            .flat_map(|family| &family.variants)
            .flat_map(|chip| std::iter::once(&chip.name).chain(chip.package_variants.iter()))
            .map(|name| (name.to_ascii_lowercase(), name.clone()))
            .collect::<Vec<_>>();
        chips.sort_unstable();
        chips.dedup_by(|a, b| a.0 == b.0);
        chips
    });
    let query = query.trim().to_ascii_lowercase();
    CHIPS
        .iter()
        .filter(|(key, _)| key == &query)
        .chain(
            CHIPS
                .iter()
                .filter(|(key, _)| key != &query && key.starts_with(&query)),
        )
        .chain(
            CHIPS
                .iter()
                .filter(|(key, _)| !key.starts_with(&query) && key.contains(&query)),
        )
        .take(48)
        .map(|(_, name)| name.clone())
        .collect()
}

fn invalid(message: &str) -> TransportError {
    TransportError::InvalidConfiguration(message.into())
}
fn open_error(e: impl std::fmt::Display) -> TransportError {
    TransportError::OpenFailed(e.to_string())
}
fn io_error(e: impl std::fmt::Display) -> TransportError {
    TransportError::Operation(e.to_string())
}

pub fn into_session(config: Config) -> (Session, Arc<OnceLock<Catalog>>) {
    into_session_inner(config, None)
}

/// Internal local reset reconnect path only. It does not initiate a reset.
pub fn into_reconnect_session(
    config: Config,
    cancelled: Arc<AtomicBool>,
) -> (Session, Arc<OnceLock<Catalog>>) {
    into_session_inner(config, Some(Arc::downgrade(&cancelled)))
}

fn into_session_inner(
    config: Config,
    reconnect_cancel: Option<Weak<AtomicBool>>,
) -> (Session, Arc<OnceLock<Catalog>>) {
    let cache = Arc::new(OnceLock::new());
    let worker_cache = Arc::clone(&cache);
    let session = Session::new(
        Capabilities {
            boundary: Boundary::Stream,
            rx: Route::Default,
            tx: Route::Default,
            topics: false,
        },
        move |commands, out| {
            run(
                &config,
                &worker_cache,
                commands,
                out,
                reconnect_cancel.clone(),
            )
        },
    );
    (session, cache)
}

struct Native<'a> {
    core: probe_rs::Core<'a>,
    rtt: Rtt,
    up: Vec<(usize, Route)>,
    next_up: usize,
    down: Option<usize>,
}

trait ChannelIo {
    fn can_write(&self) -> bool;
    fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)>;
    fn write(&mut self, buf: &[u8]) -> Result<usize>;
    fn reset_target_once(&mut self) -> Result<()> {
        Err(TransportError::Unsupported)
    }
}

impl ChannelIo for Native<'_> {
    fn can_write(&self) -> bool {
        self.down.is_some()
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
        // Give each enabled ring one turn before consulting it again.
        for _ in 0..self.up.len().min(4) {
            let (index, route) = &self.up[self.next_up];
            self.next_up = (self.next_up + 1) % self.up.len();
            let n = self.rtt.up_channels()[*index]
                .read(&mut self.core, buf)
                .map_err(io_error)?;
            if n != 0 {
                return Ok((route.clone(), n));
            }
        }
        Ok((Route::Default, 0))
    }
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let i = self.down.ok_or(TransportError::Unsupported)?;
        self.rtt.down_channels()[i]
            .write(&mut self.core, buf)
            .map_err(io_error)
    }
    fn reset_target_once(&mut self) -> Result<()> {
        self.core.reset().map_err(io_error)
    }
}

fn channel_index(channels: &[ChannelInfo], requested: Option<u8>) -> Result<Option<usize>> {
    requested
        .map(|number| {
            channels
                .iter()
                .position(|c| c.number == usize::from(number))
                .ok_or_else(|| invalid("selected RTT channel is not available"))
        })
        .transpose()
}

fn validate_selection(primary: Option<u8>, extra: &[u8], down: Option<u8>) -> Result<()> {
    if extra.len().saturating_add(usize::from(primary.is_some())) > MAX_SELECTED_UP {
        return Err(invalid("too many selected RTT Up channels (maximum 16)"));
    }
    let mut used = HashSet::new();
    if primary
        .into_iter()
        .chain(extra.iter().copied())
        .any(|n| usize::from(n) >= MAX_CATALOG_CHANNELS || !used.insert(n))
        || down.is_some_and(|n| usize::from(n) >= MAX_CATALOG_CHANNELS)
    {
        return Err(invalid("invalid or duplicate RTT channel"));
    }
    Ok(())
}

fn selected_ups(
    channels: &[ChannelInfo],
    primary: Option<u8>,
    extra: &[u8],
) -> Result<Vec<(usize, Route)>> {
    validate_selection(primary, extra, None)?;
    let mut result = Vec::new();
    for (n, route) in primary
        .into_iter()
        .map(|n| (n, Route::Default))
        .chain(extra.iter().copied().map(|n| (n, Route::RttUp(n))))
    {
        let index =
            channel_index(channels, Some(n))?.ok_or_else(|| invalid("missing Up channel"))?;
        result.push((index, route));
    }
    Ok(result)
}

// Firmware can expose the RTT identifier before its selected rings are initialized.
/// A successful sample is complete and stable across two metadata-only reads.
const RECONNECT_CATALOG_TIMEOUT: Duration = Duration::from_secs(5);
const RECONNECT_CATALOG_INTERVAL: Duration = Duration::from_millis(20);

fn wait_reconnect_catalog<T>(
    primary: Option<u8>,
    extra: &[u8],
    down: Option<u8>,
    mut cancelled: impl FnMut() -> bool,
    mut expired: impl FnMut() -> bool,
    mut pause: impl FnMut(),
    mut read: impl FnMut() -> std::result::Result<Option<(T, Catalog)>, MetadataFailure>,
) -> std::result::Result<(T, Catalog), MetadataFailure> {
    let mut previous: Option<Catalog> = None;
    let cancelled_error = || {
        MetadataFailure::Fatal(TransportError::Io(
            std::io::ErrorKind::Interrupted,
            "RTT reconnect cancelled".into(),
        ))
    };
    let timeout_error = || {
        MetadataFailure::Fatal(TransportError::Io(
            std::io::ErrorKind::TimedOut,
            "RTT control block or selected channels did not become ready after reset".into(),
        ))
    };
    loop {
        if cancelled() {
            return Err(cancelled_error());
        }
        if expired() {
            return Err(timeout_error());
        }
        let sample = read();
        if cancelled() {
            return Err(cancelled_error());
        }
        if expired() {
            return Err(timeout_error());
        }
        if let Some((value, catalog)) = sample?
            && selected_ups(&catalog.up, primary, extra).is_ok()
            && channel_index(&catalog.down, down).is_ok()
        {
            if previous.as_ref().is_some_and(|old| {
                old.address == catalog.address && old.up == catalog.up && old.down == catalog.down
            }) {
                return Ok((value, catalog));
            }
            previous = Some(catalog);
        } else {
            previous = None;
        }
        pause();
    }
}

fn reconnect_open_guard(cancel: &Weak<AtomicBool>, closing: bool) -> Result<Arc<AtomicBool>> {
    cancel
        .upgrade()
        .filter(|flag| !closing && !flag.load(Ordering::Acquire))
        .ok_or_else(|| {
            TransportError::Io(
                std::io::ErrorKind::Interrupted,
                "RTT reconnect cancelled".into(),
            )
        })
}

fn run(
    config: &Config,
    cache: &OnceLock<Catalog>,
    commands: flume::Receiver<Command>,
    out: Output,
    reconnect_cancel: Option<Weak<AtomicBool>>,
) -> Result<()> {
    if let Some(cancelled) = &reconnect_cancel {
        // The reconnect intent must stay on the exact resolved probe-rs target.
        if config.backend != Backend::ProbeRs
            || config.allow_vendor_fallback
            || !matches!(config.location, Location::Address(_))
            || config
                .probe
                .serial
                .as_ref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(TransportError::Unsupported);
        }
        // A dead owner must not open anything; ownership is held only while
        // establishing this connection, never in the long-running driver.
        drop(reconnect_open_guard(cancelled, out.is_closing())?);
    }
    if config.up.is_none() && config.additional_up.is_empty() && config.down.is_none() {
        return Err(invalid("at least one RTT channel is required"));
    }
    validate_selection(config.up, &config.additional_up, config.down)?;
    if config.backend == Backend::SeggerNative {
        if !config.backend.explicit_native(config.allow_vendor_fallback)
            || !vendor_backend_available()
        {
            return Err(TransportError::Unsupported);
        }
        #[cfg(all(
            any(windows, target_os = "linux", target_os = "macos"),
            feature = "rtt-vendor-native"
        ))]
        return rtt_vendor_host::run(config, None, cache, commands, out);
        #[allow(unreachable_code)]
        return Err(TransportError::Unsupported);
    }
    let reset_out = out.clone();
    let mut transfer = Some((commands, out));
    let result = (|| {
        let addr = validated_rtt_address(config)?;
        let owner = claim_probe(config)?;
        let (exit, hardware) = with_rtt_claimed(
            config,
            addr,
            &owner,
            reconnect_cancel.as_ref().map(|c| (c, &reset_out)),
            |core, rtt, catalog, hardware| {
                let (commands, out) = transfer.take().expect("single RTT connection");
                if let Some(cancelled) = &reconnect_cancel {
                    drop(reconnect_open_guard(cancelled, out.is_closing())?);
                }
                let up = selected_ups(&catalog.up, config.up, &config.additional_up)?;
                let down = channel_index(&catalog.down, config.down)?;
                // Only an actual probe-rs attachment with exact serial identity
                // supplies capability. Native/Bridge never use this path.
                let reconnect = config
                    .probe
                    .serial
                    .as_ref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|_| {
                        let mut reconnect = config.clone();
                        reconnect.backend = Backend::ProbeRs;
                        reconnect.allow_vendor_fallback = false;
                        reconnect.location = Location::Address(catalog.address);
                        reconnect
                    });
                let _ = cache.set(catalog);
                if let Some(reconnect) = reconnect {
                    out.opened_rtt_reset_capable(reconnect, hardware.is_some());
                } else {
                    out.opened();
                }
                let exit = pump_control(
                    &mut Native {
                        core,
                        rtt,
                        up,
                        next_up: 0,
                        down,
                    },
                    commands,
                    out,
                    true,
                )?;
                Ok((exit, hardware))
            },
        )?;
        // The old Native, RTT metadata and probe-rs SDK Session have been
        // dropped on return from with_rtt_claimed. Keep the exact Janus Claim
        // until the separately opened probe-reset request has also closed.
        if let PumpExit::HardwareReset { id, deadline } = exit {
            hardware_reset_after_drop(
                &reset_out,
                id,
                deadline,
                || {
                    open_hardware_reset_probe(
                        config,
                        &owner,
                        hardware.ok_or(TransportError::Unsupported)?,
                    )
                },
                |probe| probe.target_reset().map_err(|error| io_error(error)),
            )?;
        }
        Ok(())
    })();
    #[cfg(all(windows, feature = "rtt-vendor-native"))]
    if let (Err(error), Some((commands, out))) = (&result, transfer) {
        if out.is_closing() {
            return Ok(());
        }
        if config
            .backend
            .auto_fallback(true, config.allow_vendor_fallback)
        {
            return rtt_vendor_host::run(config, Some(error), cache, commands, out);
        }
    }
    result
}

/// Enumerates channel metadata without consuming Up bytes or writing Down data.
pub fn inspect(config: &Config) -> Result<Catalog> {
    if config.backend == Backend::SeggerNative {
        return Err(TransportError::Unsupported);
    }
    // Vendor START may internally consume Up data. Do not auto-fallback
    // from this metadata-only operation; the user may explicitly connect instead.
    with_rtt(config, |_, _, catalog| Ok(catalog))
}

enum SpeedTrial {
    Unsupported(u32),
    Fatal(TransportError),
}
impl SpeedTrial {
    fn into_error(self) -> TransportError {
        match self {
            Self::Unsupported(rate) => {
                open_error(format!("probe does not support debug speed {rate} kHz"))
            }
            Self::Fatal(error) => error,
        }
    }
}

fn trial_result(
    requested: u32,
    result: std::result::Result<u32, DebugProbeError>,
) -> std::result::Result<u32, SpeedTrial> {
    result.map_err(|error| match error {
        DebugProbeError::UnsupportedSpeed(_) => SpeedTrial::Unsupported(requested),
        error => SpeedTrial::Fatal(open_error(format!(
            "set debug speed {requested} kHz: {error}"
        ))),
    })
}

fn require_exact(requested: u32, actual: u32) -> Result<u32> {
    if requested == actual {
        Ok(actual)
    } else {
        Err(open_error(format!(
            "probe selected {actual} kHz instead of {requested} kHz; enter a supported rate"
        )))
    }
}

fn manual_rate(
    rate: u32,
    mut set: impl FnMut(u32) -> std::result::Result<u32, SpeedTrial>,
) -> Result<u32> {
    require_exact(rate, set(rate).map_err(SpeedTrial::into_error)?)
}

/// probe-rs J-Link SWD exposes a monotonic UnsupportedSpeed check based on
/// GET_SPEEDS. This search sets the probe clock only, never reads target data.
/// The application cap is not a claim about a probe's unrestricted maximum.
fn detect_jlink_max(
    mut set: impl FnMut(u32) -> std::result::Result<u32, SpeedTrial>,
) -> Result<u32> {
    let (mut low, mut high, mut best) = (MIN_SPEED_KHZ, MAX_SPEED_KHZ, None);
    while low <= high {
        let mid = low + (high - low) / 2;
        match set(mid) {
            Ok(actual) => {
                require_exact(mid, actual)?;
                best = Some(mid);
                low = mid + 1;
            }
            Err(SpeedTrial::Unsupported(_)) => high = mid - 1,
            Err(error) => return Err(error.into_error()),
        }
    }
    best.ok_or_else(|| invalid("no J-Link debug rate supported within 1..50000 kHz"))
}

fn preferred_auto_rate(maximum: u32) -> u32 {
    (maximum / 2).clamp(MIN_SPEED_KHZ, AUTO_STABLE_CAP_KHZ)
}

/// Other probes have no common maximum-query API. Start conservatively and
/// try lower rates only when the probe explicitly rejects a request.
fn other_auto_rate(
    mut set: impl FnMut(u32) -> std::result::Result<u32, SpeedTrial>,
) -> Result<u32> {
    for rate in [
        OTHER_AUTO_SPEED_KHZ,
        400,
        200,
        100,
        50,
        25,
        10,
        5,
        2,
        MIN_SPEED_KHZ,
    ] {
        match set(rate) {
            Ok(actual) if (MIN_SPEED_KHZ..=rate).contains(&actual) => return Ok(actual),
            Ok(actual) => {
                return Err(open_error(format!(
                    "invalid negotiated debug rate {actual} kHz for {rate} kHz request"
                )));
            }
            Err(SpeedTrial::Unsupported(_)) => {}
            Err(error) => return Err(error.into_error()),
        }
    }
    Err(invalid("no supported conservative automatic debug rate"))
}

#[derive(Debug)]
enum MetadataFailure {
    Retry(TransportError),
    Fatal(TransportError),
}
impl MetadataFailure {
    fn into_error(self) -> TransportError {
        match self {
            Self::Retry(error) | Self::Fatal(error) => error,
        }
    }
}

fn stable_auto_rate<T>(
    maximum: u32,
    mut attempt: impl FnMut(u32) -> std::result::Result<T, MetadataFailure>,
) -> Result<(u32, T)> {
    let mut rate = preferred_auto_rate(maximum);
    loop {
        match attempt(rate) {
            Ok(value) => return Ok((rate, value)),
            Err(MetadataFailure::Retry(_)) if rate > MIN_SPEED_KHZ => {
                rate = if rate > 100 {
                    (rate / 2).max(100)
                } else {
                    // Retain the former high-rate path, then step down only
                    // for explicitly recoverable communication failures.
                    [50, 25, 10, 5, 2, MIN_SPEED_KHZ]
                        .into_iter()
                        .find(|&candidate| candidate < rate)
                        .unwrap_or(MIN_SPEED_KHZ)
                }
            }
            Err(error) => return Err(error.into_error()),
        }
    }
}

/// Recognize only explicit transport/wait/parity/timeout errors as recoverable.
/// Never retry an inaccessible target, permission denial, malformed block, or
/// address/configuration error by changing the debug clock.
fn recoverable_probe_read(error: &probe_rs::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    let mut retry = false;
    while let Some(e) = current {
        if let Some(e) = e.downcast_ref::<probe_rs::Error>() {
            match e {
                probe_rs::Error::MissingPermissions(_) => return false,
                probe_rs::Error::Timeout => retry = true,
                _ => {}
            }
        }
        if let Some(e) = e.downcast_ref::<ArmError>() {
            match e {
                ArmError::MissingPermissions(_) => return false,
                ArmError::Timeout => retry = true,
                _ => {}
            }
        }
        if let Some(e) = e.downcast_ref::<DebugProbeError>() {
            match e {
                DebugProbeError::Timeout => retry = true,
                DebugProbeError::TargetNotFound | DebugProbeError::ProbeCouldNotBeCreated(_) => {
                    return false;
                }
                _ => {}
            }
        }
        if let Some(e) = e.downcast_ref::<DapError>() {
            match e {
                DapError::Protocol(_)
                | DapError::NoAcknowledge
                | DapError::WaitResponse
                | DapError::IncorrectParity => retry = true,
                DapError::FaultResponse => return false,
            }
        }
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            match io.kind() {
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound => {
                    return false;
                }
                std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::Interrupted
                | std::io::ErrorKind::WouldBlock => retry = true,
                _ => {}
            }
        }
        current = e.source();
    }
    retry
}

fn metadata_error(addr: u64, error: probe_rs::rtt::Error) -> MetadataFailure {
    let retry = match &error {
        probe_rs::rtt::Error::Probe(error) => recoverable_probe_read(error),
        probe_rs::rtt::Error::MemoryRead(_) => true,
        _ => false,
    };
    let message = open_error(format!("attach RTT control block {addr:#x}: {error}"));
    if retry {
        MetadataFailure::Retry(message)
    } else {
        MetadataFailure::Fatal(message)
    }
}

fn channel_catalog(rtt: &mut Rtt) -> Catalog {
    Catalog {
        address: rtt.ptr(),
        up: rtt
            .up_channels()
            .iter()
            .map(|c| ChannelInfo {
                number: c.number(),
                name: c.name().map(str::to_owned),
                capacity: c.buffer_size(),
            })
            .collect(),
        down: rtt
            .down_channels()
            .iter()
            .map(|c| ChannelInfo {
                number: c.number(),
                name: c.name().map(str::to_owned),
                capacity: c.buffer_size(),
            })
            .collect(),
        rate: RateInfo::default(),
    }
}

/// attach_at reads the already validated control block and channel descriptors.
/// It neither drains a ring nor writes Down data. Compare static metadata only.
fn read_metadata(
    core: &mut probe_rs::Core<'_>,
    addr: u64,
    twice: bool,
) -> std::result::Result<(Rtt, Catalog), MetadataFailure> {
    let mut rtt = Rtt::attach_at(core, addr).map_err(|e| metadata_error(addr, e))?;
    let catalog = channel_catalog(&mut rtt);
    if twice {
        let mut second = Rtt::attach_at(core, addr).map_err(|e| metadata_error(addr, e))?;
        let other = channel_catalog(&mut second);
        if catalog.up != other.up || catalog.down != other.down {
            return Err(MetadataFailure::Fatal(invalid(
                "RTT channel metadata changed during validation; inspect again",
            )));
        }
        rtt = second;
    }
    Ok((rtt, catalog))
}

// The probe-rs RTT layout uses a 24-byte header plus one descriptor per
// advertised channel. Check the length before allowing descriptor reads.
fn validate_rtt_extent(
    core: &mut probe_rs::Core<'_>,
    addr: u64,
    limit: u64,
) -> std::result::Result<(), MetadataFailure> {
    use probe_rs::MemoryInterface;
    let mut counts = [0u32; 2];
    core.read_32(addr + 16, &mut counts)
        .map_err(|e| metadata_error(addr, e.into()))?;
    let descriptor_size = if core.is_64_bit() { 32 } else { 24 };
    if counts
        .into_iter()
        .any(|n| n as usize > MAX_CATALOG_CHANNELS)
        || limit - addr < 24 + descriptor_size * (u64::from(counts[0]) + u64::from(counts[1]))
    {
        return Err(MetadataFailure::Fatal(invalid(
            "RTT channel descriptors exceed the valid RAM range",
        )));
    }
    Ok(())
}

const MAX_AUTO_CANDIDATES: usize = 8;
const MAX_ADDRESS_HINTS: usize = 32;
const RTT_HEADER_BYTES: u64 = 24;
const VTOR_ADDRESS: u64 = 0xE000_ED08;
const RTT_VECTOR_OFFSET: u64 = 0x20;

type AddressHint = (ProbeId, String, usize, u64);
static ADDRESS_HINTS: LazyLock<parking_lot::Mutex<Vec<AddressHint>>> =
    LazyLock::new(Default::default);

fn remembered_address(config: &Config) -> Option<u64> {
    config.probe.serial.as_ref()?;
    ADDRESS_HINTS
        .lock()
        .iter()
        .find(|(probe, chip, core, _)| {
            probe == &config.probe
                && chip.eq_ignore_ascii_case(config.chip.trim())
                && *core == config.core
        })
        .map(|(_, _, _, addr)| *addr)
}

fn remember_address(config: &Config, addr: u64) {
    if config.probe.serial.is_none() {
        return;
    }
    let mut hints = ADDRESS_HINTS.lock();
    hints.retain(|(probe, chip, core, _)| {
        probe != &config.probe
            || !chip.eq_ignore_ascii_case(config.chip.trim())
            || *core != config.core
    });
    hints.truncate(MAX_ADDRESS_HINTS - 1);
    hints.insert(
        0,
        (
            config.probe.clone(),
            config.chip.trim().to_owned(),
            config.core,
            addr,
        ),
    );
}

fn rtt_ram_end(ram: &[std::ops::Range<u64>], addr: u64) -> Option<u64> {
    if addr == 0 || !addr.is_multiple_of(4) {
        return None;
    }
    let end = addr.checked_add(RTT_HEADER_BYTES)?;
    ram.iter()
        .filter(|r| r.start <= addr && end <= r.end)
        .map(|r| r.end)
        .max()
}

fn decode_rtt_vector(value: u32) -> Option<u64> {
    (value & 3 == 2).then(|| u64::from(value - 2))
}

fn vtor_slot(vtor: u32) -> Option<u64> {
    // VTOR is aligned to at least 128 bytes on supported Cortex-M cores.
    vtor.is_multiple_of(128)
        .then(|| u64::from(vtor) + RTT_VECTOR_OFFSET)
}

fn auto_candidates(
    ram: &[std::ops::Range<u64>],
    hints: [Option<u64>; 3],
    starts: impl IntoIterator<Item = u64>,
) -> Vec<(u64, u64)> {
    let mut result = Vec::with_capacity(MAX_AUTO_CANDIDATES);
    for addr in hints.into_iter().flatten().chain(starts) {
        if let Some(end) = rtt_ram_end(ram, addr)
            && !result.iter().any(|(prior, _)| *prior == addr)
        {
            result.push((addr, end));
            if result.len() == MAX_AUTO_CANDIDATES {
                break;
            }
        }
    }
    result
}

/// The SEGGER vector-table hint is optional. Do not infer a hint from an
/// unmarked reserved slot or dereference a vector address outside this core's
/// mapped RAM/flash. This reads at most two words and never modifies VTOR.
fn rtt_vector_hint(core: &mut probe_rs::Core<'_>, index: usize) -> Option<u64> {
    use probe_rs::{CoreType, MemoryInterface};
    if !matches!(
        core.core_type(),
        CoreType::Armv7m | CoreType::Armv7em | CoreType::Armv8m
    ) {
        return None;
    }
    let slot = vtor_slot(core.read_word_32(VTOR_ADDRESS).ok()?)?;
    let target = core.target();
    let name = &target.cores[index].name;
    let aligned_mapped = target.memory_map.iter().any(|r| match r {
        MemoryRegion::Ram(r) => {
            !r.is_alias
                && r.cores.contains(name)
                && r.range.start <= slot
                && slot + 4 <= r.range.end
        }
        MemoryRegion::Nvm(r) => {
            !r.is_alias
                && r.cores.contains(name)
                && r.range.start <= slot
                && slot + 4 <= r.range.end
        }
        _ => false,
    });
    if !aligned_mapped {
        return None;
    }
    decode_rtt_vector(core.read_word_32(slot).ok()?)
}

fn confirm_auto_candidates<T>(
    candidates: Vec<(u64, u64)>,
    mut confirm: impl FnMut(u64, u64) -> std::result::Result<Option<T>, MetadataFailure>,
) -> std::result::Result<Option<T>, MetadataFailure> {
    let mut found = None;
    for (addr, end) in candidates {
        if let Some(candidate) = confirm(addr, end)? {
            if found.is_some() {
                return Err(MetadataFailure::Fatal(invalid(
                    "Multiple Auto RTT candidates matched; select ELF/AXF or enter the address",
                )));
            }
            found = Some(candidate);
        }
    }
    Ok(found)
}

const RTT_SCAN_FIRST_CHUNK: usize = 4 * 1024;
const RTT_SCAN_FIRST_CHUNKS: usize = 2;
const RTT_SCAN_CHUNK: usize = 16 * 1024;
const RTT_SCAN_OVERLAP: usize = Rtt::RTT_ID.len() - 1;

/// The scan reads each eligible byte once. Keep the last fifteen bytes in the
/// host buffer so subsequent USB reads start at the natural chunk boundary.
struct ScanWindow {
    bytes: Vec<u8>,
    prefix: usize,
}

impl ScanWindow {
    fn new() -> Self {
        Self {
            bytes: vec![0; RTT_SCAN_CHUNK + RTT_SCAN_OVERLAP],
            prefix: 0,
        }
    }

    fn input(&mut self, len: usize) -> &mut [u8] {
        &mut self.bytes[self.prefix..self.prefix + len]
    }

    fn view(&self, pos: u64, len: usize) -> (u64, &[u8]) {
        (pos - self.prefix as u64, &self.bytes[..self.prefix + len])
    }

    fn advance(&mut self, len: usize) {
        let end = self.prefix + len;
        self.prefix = end.min(RTT_SCAN_OVERLAP);
        self.bytes.copy_within(end - self.prefix..end, 0);
    }

    fn reset(&mut self) {
        self.prefix = 0;
    }
}

fn auto_search_ranges(
    ram: &[std::ops::Range<u64>],
    scan: &probe_rs::rtt::ScanRegion,
) -> Vec<std::ops::Range<u64>> {
    use probe_rs::rtt::ScanRegion;
    let mut eligible = Vec::new();
    for r in ram {
        let mut region = Vec::<std::ops::Range<u64>>::new();
        let mut add = |start: u64, end: u64| {
            // Core::read can round transfers to 32-bit words. Restrict reads
            // to complete words strictly inside the applicable memory map.
            let Some(start) = start.checked_next_multiple_of(4) else {
                return;
            };
            let end = end - end % 4;
            if start < end {
                region.push(start..end);
            }
        };
        match scan {
            ScanRegion::Ram => add(r.start, r.end),
            ScanRegion::Ranges(ranges) => {
                for s in ranges {
                    add(r.start.max(s.start), r.end.min(s.end));
                }
            }
            ScanRegion::Exact(_) => {}
        }
        region.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<std::ops::Range<u64>> = Vec::new();
        for range in region {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        eligible.extend(
            merged
                .into_iter()
                .filter(|r| r.end - r.start >= RTT_HEADER_BYTES),
        );
    }
    eligible.sort_by_key(|r| (r.start, r.end));
    eligible.dedup();
    eligible
}

fn use_address_fallback<T>(
    mode: &Location,
    confirmed: std::result::Result<Option<T>, MetadataFailure>,
    fallback: impl FnOnce() -> std::result::Result<T, MetadataFailure>,
) -> std::result::Result<T, MetadataFailure> {
    match confirmed? {
        Some(value) => Ok(value),
        None if *mode == Location::Auto => fallback(),
        None => Err(MetadataFailure::Fatal(invalid(
            "No Quick locate RTT address candidate matched; use Auto, select a matching ELF/AXF, or enter the control block address",
        ))),
    }
}

/// Try validated hints first; only default Auto may search known mapped RAM.
fn resolve_metadata(
    core: &mut probe_rs::Core<'_>,
    config: &Config,
    exact: Option<u64>,
    twice: bool,
) -> std::result::Result<(Rtt, Catalog), MetadataFailure> {
    use probe_rs::{MemoryInterface, rtt::ScanRegion};
    let fail = |message| MetadataFailure::Fatal(invalid(message));
    let target = core.target();
    let name = &target.cores[config.core].name;
    let mut ram = target
        .memory_map
        .iter()
        .filter_map(|region| match region {
            MemoryRegion::Ram(r) if !r.is_alias && r.cores.contains(name) => Some(r.range.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if let Some(addr) = exact {
        let end = rtt_ram_end(&ram, addr)
            .ok_or_else(|| fail("RTT address is outside the selected core's RAM"))?;
        validate_rtt_extent(core, addr, end)?;
        return read_metadata(core, addr, twice);
    }
    let region = target.rtt_scan_regions.clone();
    ram.sort_by_key(|r| r.start);
    let exact_hint = match region {
        ScanRegion::Exact(addr) => Some(addr),
        _ => None,
    };
    let starts = ram.iter().filter_map(|r| match &region {
        ScanRegion::Ram => Some(r.start),
        ScanRegion::Ranges(ranges)
            if ranges.iter().any(|s| {
                s.start <= r.start
                    && r.start
                        .checked_add(RTT_HEADER_BYTES)
                        .is_some_and(|end| end <= s.end)
            }) =>
        {
            Some(r.start)
        }
        _ => None,
    });
    #[cfg(test)]
    let started = Instant::now();
    let hints = [
        exact_hint,
        rtt_vector_hint(core, config.core),
        remembered_address(config),
    ];
    let candidates = auto_candidates(&ram, hints, starts);
    #[cfg(test)]
    let total = candidates.len();
    let result = confirm_auto_candidates(candidates, |addr, limit| {
        let mut magic = [0; Rtt::RTT_ID.len()];
        core.read(addr, &mut magic)
            .map_err(|e| metadata_error(addr, e.into()))?;
        if magic != Rtt::RTT_ID {
            return Ok(None);
        }
        validate_rtt_extent(core, addr, limit)?;
        read_metadata(core, addr, true).map(Some)
    });
    #[cfg(test)]
    eprintln!(
        "RTT address candidates: {total} checked in {:.3} ms",
        started.elapsed().as_secs_f64() * 1000.
    );
    use_address_fallback(&config.location, result, || {
        search_rtt_ram(core, auto_search_ranges(&ram, &region))
    })
}

fn search_rtt_ram(
    core: &mut probe_rs::Core<'_>,
    ranges: Vec<std::ops::Range<u64>>,
) -> std::result::Result<(Rtt, Catalog), MetadataFailure> {
    use probe_rs::MemoryInterface;
    scan_rtt_ram(
        core,
        ranges,
        |core, pos, bytes| {
            core.read(pos, bytes)
                .map_err(|e| MetadataFailure::Fatal(open_error(e)))
        },
        |core, addr, end| {
            validate_rtt_extent(core, addr, end)?;
            read_metadata(core, addr, true)
        },
    )
}

fn scan_rtt_ram<S, T>(
    state: &mut S,
    ranges: Vec<std::ops::Range<u64>>,
    mut read: impl FnMut(&mut S, u64, &mut [u8]) -> std::result::Result<(), MetadataFailure>,
    mut validate: impl FnMut(&mut S, u64, u64) -> std::result::Result<T, MetadataFailure>,
) -> std::result::Result<T, MetadataFailure> {
    let fail = |message| MetadataFailure::Fatal(invalid(message));
    #[cfg(test)]
    let scan_start = std::time::Instant::now();
    #[cfg(test)]
    let (mut read_time, mut metadata_time, mut scanned) =
        (std::time::Duration::ZERO, std::time::Duration::ZERO, 0usize);
    let mut budget = 4 * 1024 * 1024;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut found = None;
    let mut window = ScanWindow::new();
    let magic = &Rtt::RTT_ID;
    'ranges: for range in ranges {
        if range.end.saturating_sub(range.start) < magic.len() as u64 {
            continue;
        }
        window.reset();
        let mut pos = range.start;
        let mut short_reads = RTT_SCAN_FIRST_CHUNKS;
        while pos < range.end {
            let chunk = if short_reads > 0 {
                short_reads -= 1;
                RTT_SCAN_FIRST_CHUNK
            } else {
                RTT_SCAN_CHUNK
            };
            let len = (range.end - pos).min(chunk as u64) as usize;
            if len > budget || std::time::Instant::now() >= deadline {
                return Err(fail(
                    "Auto RTT scan limit reached; select ELF/AXF or enter the address",
                ));
            }
            budget -= len;
            #[cfg(test)]
            let read_start = std::time::Instant::now();
            read(state, pos, window.input(len))?;
            #[cfg(test)]
            {
                read_time += read_start.elapsed();
                scanned += len;
            }
            let (start, bytes) = window.view(pos, len);
            // RTT headers are word aligned. Check only candidate positions;
            // the overlap retains every possible cross-chunk header.
            let first_aligned = ((4 - start % 4) % 4) as usize;
            for (i, bytes) in bytes
                .windows(magic.len())
                .enumerate()
                .skip(first_aligned)
                .step_by(4)
            {
                let addr = start + i as u64;
                if bytes != magic || range.end - addr < RTT_HEADER_BYTES {
                    continue;
                }
                #[cfg(test)]
                let metadata_start = std::time::Instant::now();
                let candidate = validate(state, addr, range.end)?;
                #[cfg(test)]
                {
                    metadata_time += metadata_start.elapsed();
                }
                // Do not read more RAM solely to prove uniqueness. Users who
                // know they have multiple blocks should specify ELF/address.
                found = Some(candidate);
                break 'ranges;
            }
            window.advance(len);
            pos += len as u64;
        }
    }
    #[cfg(test)]
    eprintln!(
        "RTT scan: {} bytes, total {:.3} ms, reads {:.3} ms, descriptors {:.3} ms",
        scanned,
        scan_start.elapsed().as_secs_f64() * 1000.,
        read_time.as_secs_f64() * 1000.,
        metadata_time.as_secs_f64() * 1000.
    );
    found.ok_or_else(|| {
        fail("Auto found no RTT block in the permitted selected-core RAM ranges; select ELF/AXF or enter the address")
    })
}

fn set_jlink_attached_rate(
    session: &mut probe_rs::Session,
    requested: u32,
) -> std::result::Result<u32, SpeedTrial> {
    let arm = session
        .get_arm_interface()
        .map_err(|e| SpeedTrial::Fatal(open_error(e)))?;
    let dap = arm.try_dap_probe_mut().ok_or_else(|| {
        SpeedTrial::Fatal(invalid(
            "attached J-Link SWD does not expose debug speed control",
        ))
    })?;
    let configured = trial_result(requested, dap.set_speed(requested))?;
    let reported = dap.speed_khz();
    if reported != configured {
        return Err(SpeedTrial::Fatal(open_error(format!(
            "debug rate mismatch: requested {requested} kHz, configured {configured} kHz, reported {reported} kHz"
        ))));
    }
    Ok(reported)
}

fn validated_rtt_address(config: &Config) -> Result<Option<u64>> {
    if config.chip.trim().is_empty() {
        return Err(invalid("target chip is required"));
    }
    if config.speed_khz != 0 && !(MIN_SPEED_KHZ..=MAX_SPEED_KHZ).contains(&config.speed_khz) {
        return Err(invalid("RTT debug speed must be Auto or 1..50000 kHz"));
    }
    let addr = match config.location {
        Location::Auto | Location::Quick => None,
        _ => Some(address(&config.location)?),
    };
    #[cfg(test)]
    eprintln!(
        "RTT resolved control block {addr:x?}, target {}, core {}",
        config.chip, config.core
    );
    Ok(addr)
}

fn claim_probe(config: &Config) -> Result<Claim> {
    Claim::take(&config.probe).map_err(|error| {
        if matches!(&error, TransportError::Diagnosed { .. }) {
            return error;
        }
        let incident = Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::Busy,
            Severity::Error,
        )
        .with_probe(probe_kind(&config.probe));
        #[cfg(windows)]
        let incident =
            if probe_kind(&config.probe) == ProbeKind::JLink && config.probe.vendor == 0x1366 {
                incident.with_driver(DriverDiagnostic::new(DriverStatus::Busy))
            } else {
                incident
            };
        TransportError::Diagnosed {
            incident,
            message: error.to_string(),
        }
    })
}

fn exact_probe<'a>(config: &Config, probes: &'a [DebugProbeInfo]) -> Result<&'a DebugProbeInfo> {
    let mut matches = probes.iter().filter(|p| ProbeId::from(*p) == config.probe);
    let Some(info) = matches.next() else {
        return Err(failed_probe_selection(
            &config.probe,
            Reason::NotFound,
            "selected USB probe is no longer available",
        ));
    };
    if matches.next().is_some() {
        return Err(failed_probe_selection(
            &config.probe,
            Reason::Conflict,
            "selected USB probe identity is ambiguous",
        ));
    }
    Ok(info)
}

fn open_selected_probe(config: &Config, info: &DebugProbeInfo) -> Result<probe_rs::probe::Probe> {
    let driver = preflight_driver(&config.probe, true);
    info.open().map_err(|e| {
        typed_probe_error(
            &config.probe,
            Operation::ProbeOpen,
            &e,
            format!("open failed: open probe: {e}"),
            driver,
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HardwareResetProbe {
    JLink,
    StLink,
}

/// Positive concrete factory proof from the successful probe-rs selection.
/// The API does not establish reset-wire continuity or actual target reboot.
/// CMSIS-DAP's ResetResponse status/execute are discarded by probe-rs 0.32.0
/// and can represent a vendor-specific sequence; do not offer it as pin reset.
fn hardware_reset_probe(info: &DebugProbeInfo) -> Option<HardwareResetProbe> {
    if info.is_probe_type::<probe_rs::probe::jlink::JLinkFactory>() {
        Some(HardwareResetProbe::JLink)
    } else if info.is_probe_type::<probe_rs::probe::stlink::StLinkFactory>() {
        Some(HardwareResetProbe::StLink)
    } else {
        None
    }
}

fn open_hardware_reset_probe(
    config: &Config,
    owner: &Claim,
    expected: HardwareResetProbe,
) -> Result<probe_rs::probe::Probe> {
    if owner.0 != config.probe
        || !config
            .probe
            .serial
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return Err(TransportError::Unsupported);
    }
    let probes = Lister::new().list_all();
    let info = exact_probe(config, &probes)?;
    if hardware_reset_probe(info) != Some(expected) {
        return Err(TransportError::Unsupported);
    }
    // Raw probe open only. No attach, no target writes except the one explicit
    // reset request, no alternate device or backend, and no erase permissions.
    open_selected_probe(config, info)
}

fn hardware_reset_after_drop<P>(
    out: &Output,
    id: crate::session::RequestId,
    deadline: Instant,
    prepare: impl FnOnce() -> Result<P>,
    reset: impl FnOnce(&mut P) -> Result<()>,
) -> Result<()> {
    if !out.rtt_reset_can_issue(id, RttResetMethod::HardwarePin, deadline) {
        return Ok(());
    }
    let mut probe = match prepare() {
        Ok(probe) => probe,
        Err(error) => {
            out.fail_rtt_reset_before_issue(id, RttResetMethod::HardwarePin, error);
            return Ok(());
        }
    };
    if out.begin_rtt_reset(id, RttResetMethod::HardwarePin, deadline) {
        out.finish_rtt_reset_call(id, reset(&mut probe));
    }
    Ok(())
}

/// Only a previously acknowledged and retired reset session uses this path.
/// On the same ordinary fresh attach, validate and resample the pinned block,
/// never scan or consume data. Fatal metadata and permission errors are not
/// interpreted as firmware startup progress.
fn resolve_reconnect_metadata(
    core: &mut probe_rs::Core<'_>,
    config: &Config,
    addr: Option<u64>,
    deadline: Instant,
    cancel: &AtomicBool,
    out: &Output,
) -> std::result::Result<(Rtt, Catalog), MetadataFailure> {
    use probe_rs::MemoryInterface;
    let address = addr.ok_or_else(|| {
        MetadataFailure::Fatal(invalid(
            "RTT reconnect requires the original control block address",
        ))
    })?;
    let target = core.target();
    let name = &target.cores[config.core].name;
    let ram: Vec<_> = target
        .memory_map
        .iter()
        .filter_map(|region| match region {
            MemoryRegion::Ram(r) if !r.is_alias && r.cores.contains(name) => Some(r.range.clone()),
            _ => None,
        })
        .collect();
    let end = rtt_ram_end(&ram, address).ok_or_else(|| {
        MetadataFailure::Fatal(invalid("RTT address is outside the selected core's RAM"))
    })?;
    wait_reconnect_catalog(
        config.up,
        &config.additional_up,
        config.down,
        || cancel.load(Ordering::Acquire) || out.is_closing(),
        || Instant::now() >= deadline,
        || {
            std::thread::sleep(
                RECONNECT_CATALOG_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            )
        },
        || {
            let mut magic = [0; Rtt::RTT_ID.len()];
            core.read(address, &mut magic)
                .map_err(|error| metadata_error(address, error.into()))?;
            if magic != Rtt::RTT_ID {
                return Ok(None);
            }
            validate_rtt_extent(core, address, end)?;
            let mut rtt = match Rtt::attach_at(core, address) {
                Ok(rtt) => rtt,
                Err(probe_rs::rtt::Error::ControlBlockNotFound) => return Ok(None),
                Err(error) => return Err(metadata_error(address, error)),
            };
            let catalog = channel_catalog(&mut rtt);
            Ok(Some((rtt, catalog)))
        },
    )
}

fn with_rtt<T>(
    config: &Config,
    run: impl FnOnce(probe_rs::Core<'_>, Rtt, Catalog) -> Result<T>,
) -> Result<T> {
    let addr = validated_rtt_address(config)?;
    let owner = claim_probe(config)?;
    with_rtt_claimed(config, addr, &owner, None, |core, rtt, catalog, _| {
        run(core, rtt, catalog)
    })
}

fn with_rtt_claimed<T>(
    config: &Config,
    addr: Option<u64>,
    owner: &Claim,
    reconnect: Option<(&Weak<AtomicBool>, &Output)>,
    run: impl FnOnce(probe_rs::Core<'_>, Rtt, Catalog, Option<HardwareResetProbe>) -> Result<T>,
) -> Result<T> {
    debug_assert_eq!(owner.0, config.probe);
    let reconnect = reconnect
        .map(|(weak, out)| reconnect_open_guard(weak, out.is_closing()).map(|flag| (flag, out)))
        .transpose()?;
    let probes = Lister::new().list_all();
    let info = exact_probe(config, &probes)?;
    let hardware = hardware_reset_probe(info);
    let verify_reconnect_open = || {
        if reconnect
            .as_ref()
            .is_some_and(|(flag, out)| flag.load(Ordering::Acquire) || out.is_closing())
        {
            Err(TransportError::Io(
                std::io::ErrorKind::Interrupted,
                "RTT reconnect cancelled".into(),
            ))
        } else {
            Ok(())
        }
    };
    verify_reconnect_open()?;
    let mut probe = open_selected_probe(config, info)?;
    // The actual physical interface is selected only during normal attach.
    let jlink_swd = probe.get_name() == "J-Link" && probe.protocol() == Some(WireProtocol::Swd);
    let auto = config.speed_khz == 0;
    let initial_speed = if jlink_swd {
        None
    } else if auto {
        Some(other_auto_rate(|rate| {
            trial_result(rate, probe.set_speed(rate))
        })?)
    } else {
        Some(manual_rate(config.speed_khz, |rate| {
            trial_result(rate, probe.set_speed(rate))
        })?)
    };
    #[cfg(test)]
    let attach_start = std::time::Instant::now();
    verify_reconnect_open()?;
    let mut session = probe
        .attach(config.chip.trim(), Permissions::default())
        .map_err(|e| {
            typed_probe_error(
                &config.probe,
                Operation::Attach,
                &e,
                format!("open failed: attach target: {e:#?}"),
                None,
            )
        })?;
    #[cfg(test)]
    eprintln!(
        "RTT target attach {:.3} ms",
        attach_start.elapsed().as_secs_f64() * 1000.
    );
    // One shared deadline after the fresh ordinary attach, even if an Auto
    // rate trial is retried for a genuine recoverable communication error.
    let ready_deadline = Instant::now() + RECONNECT_CATALOG_TIMEOUT;
    let resolve = |core: &mut probe_rs::Core<'_>, twice| {
        if let Some((cancel, out)) = &reconnect {
            resolve_reconnect_metadata(core, config, addr, ready_deadline, cancel, out)
        } else {
            resolve_metadata(core, config, addr, twice)
        }
    };
    let mut maximum = None;
    let (actual_speed_khz, (rtt, mut catalog)) = if jlink_swd && auto {
        #[cfg(test)]
        let rate_start = std::time::Instant::now();
        let max = detect_jlink_max(|rate| set_jlink_attached_rate(&mut session, rate))?;
        maximum = Some(max);
        #[cfg(test)]
        eprintln!(
            "RTT rate negotiation {:.3} ms",
            rate_start.elapsed().as_secs_f64() * 1000.
        );
        stable_auto_rate(max, |rate| {
            let configured = set_jlink_attached_rate(&mut session, rate)
                .map_err(|e| MetadataFailure::Fatal(e.into_error()))?;
            require_exact(rate, configured).map_err(MetadataFailure::Fatal)?;
            let mut core = session
                .core(config.core)
                .map_err(|e| MetadataFailure::Fatal(open_error(e)))?;
            resolve(&mut core, true)
        })?
    } else {
        let actual = if let Some(rate) = initial_speed {
            rate
        } else {
            manual_rate(config.speed_khz, |rate| {
                set_jlink_attached_rate(&mut session, rate)
            })?
        };
        let mut core = session.core(config.core).map_err(open_error)?;
        (
            actual,
            resolve(&mut core, auto).map_err(MetadataFailure::into_error)?,
        )
    };
    remember_address(config, catalog.address);
    catalog.rate = RateInfo {
        requested_khz: config.speed_khz,
        actual_khz: actual_speed_khz,
        maximum_khz: maximum,
        maximum_at_ceiling: maximum == Some(MAX_SPEED_KHZ),
    };
    #[cfg(test)]
    eprintln!("RTT rate {:?} (post-attach={jlink_swd})", catalog.rate);
    // Release the transient readiness owner before entering the live pump.
    // The driver's closure retains only Weak, so a finished reset ticket can
    // free its slot even while this fresh session remains connected.
    drop(reconnect);
    let core = session.core(config.core).map_err(open_error)?;
    run(core, rtt, catalog, hardware)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PumpExit {
    Closed,
    HardwareReset {
        id: crate::session::RequestId,
        deadline: Instant,
    },
}

fn pump(io: &mut impl ChannelIo, commands: flume::Receiver<Command>, out: Output) -> Result<()> {
    pump_inner(io, commands, out, true)
}

// The legacy policy is used only by the explicitly gated physical A/B test.
// Normal sessions always use adaptive polling.
fn pump_inner(
    io: &mut impl ChannelIo,
    commands: flume::Receiver<Command>,
    out: Output,
    adaptive: bool,
) -> Result<()> {
    // Non-reset-capable callers (including SEGGER Native and the physical A/B
    // fixture) must never acquire a deferred hardware reset request.
    match pump_control(io, commands, out, adaptive)? {
        PumpExit::Closed => Ok(()),
        PumpExit::HardwareReset { .. } => Err(TransportError::Unsupported),
    }
}

fn pump_control(
    io: &mut impl ChannelIo,
    commands: flume::Receiver<Command>,
    out: Output,
    adaptive: bool,
) -> Result<PumpExit> {
    let mut buf = [0; 4096];
    let mut active = false;
    let mut active_polls = 0;
    let mut pending: Option<(
        crate::session::RequestId,
        crate::session::SendRequest,
        usize,
        Instant,
    )> = None;
    loop {
        // Never drain an unbounded RX backlog ahead of a write or close.
        if out.is_closing() {
            return Ok(PumpExit::Closed);
        }
        let command = if pending.is_some() {
            Ok(None)
        } else if adaptive && active {
            match commands.try_recv() {
                Ok(command) => Ok(Some(command)),
                Err(flume::TryRecvError::Empty) => Ok(None),
                Err(flume::TryRecvError::Disconnected) => {
                    Err(flume::RecvTimeoutError::Disconnected)
                }
            }
        } else {
            commands.recv_timeout(IDLE).map(Some)
        };
        match command {
            Ok(Some(Command::Close)) | Err(flume::RecvTimeoutError::Disconnected) => {
                return Ok(PumpExit::Closed);
            }
            Ok(Some(Command::ResetRtt(id, RttResetMethod::HardwarePin, deadline))) => {
                return Ok(PumpExit::HardwareReset { id, deadline });
            }
            Ok(Some(Command::ResetRtt(id, RttResetMethod::System, deadline))) => {
                if out.begin_rtt_reset(id, RttResetMethod::System, deadline) {
                    // A reset invalidates RTT metadata even if the API reports
                    // an error. Execute once and terminate old IO immediately.
                    let result = io.reset_target_once();
                    out.finish_rtt_reset_call(id, result);
                }
                return Ok(PumpExit::Closed);
            }
            Ok(Some(Command::Send(id, request))) => {
                if !io.can_write() {
                    out.sent(id, request, Err(TransportError::Unsupported));
                } else {
                    pending = Some((id, request, 0, Instant::now() + WRITE_TIMEOUT));
                }
            }
            #[cfg(feature = "ble-native")]
            Ok(Some(Command::BleMonitorRead(id, _))) => {
                out.completed(id, Err(TransportError::Unsupported))
            }
            Ok(Some(Command::MqttPublish(id, request, _))) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            #[cfg(feature = "ble-native")]
            Ok(Some(Command::GattWrite(id, request, _))) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            Ok(Some(
                Command::Subscribe(id, _, _)
                | Command::Mqtt5Subscribe(id, _, _)
                | Command::Unsubscribe(id, _)
                | Command::ConfigureSerial(id, _)
                | Command::ConfigureSerialFraming(id, _)
                | Command::SetSerialLine(id, _)
                | Command::ReadSerialLines(id),
            )) => {
                out.completed(id, Err(TransportError::Unsupported));
            }
            Ok(None) | Err(flume::RecvTimeoutError::Timeout) => {}
        }
        let mut write_progress = false;
        if let Some((id, request, offset, deadline)) = pending.take() {
            let length = request.payload.len();
            if adaptive && Instant::now() >= deadline {
                out.sent(
                    id,
                    request,
                    Err(io_error(format!(
                        "RTT write timed out ({offset}/{length} bytes)"
                    ))),
                );
            } else {
                let written = io.write(&request.payload[offset..]);
                write_progress = written.as_ref().is_ok_and(|n| *n > 0);
                match written {
                    Ok(n) if offset + n == length => out.sent(id, request, Ok(())),
                    Ok(n) if Instant::now() < deadline => {
                        pending = Some((id, request, offset + n, deadline))
                    }
                    Ok(n) => out.sent(
                        id,
                        request,
                        Err(io_error(format!(
                            "RTT write timed out ({}/{} bytes)",
                            offset + n,
                            length
                        ))),
                    ),
                    Err(error) => {
                        let error = error.diagnosed(Domain::Rtt, Operation::Send);
                        out.sent(id, request, Err(error.clone()));
                        return Err(error);
                    }
                }
            }
        }
        let (route, n) = io.read(&mut buf)?;
        if n > 0 {
            out.rx(route, buf[..n].to_vec(), false);
        }
        active = n > 0 || write_progress;
        if adaptive && active {
            active_polls += 1;
            if active_polls >= MAX_ACTIVE_POLLS {
                // Probe operations perform actual I/O; periodically yield for
                // fair scheduling even when a ring never becomes empty.
                active_polls = 0;
                std::thread::yield_now();
            }
        } else {
            active_polls = 0;
            if n == 0 && pending.is_some() {
                std::thread::sleep(IDLE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unknown_vendor_version_is_not_a_measured_zero() {
        let report = super::VendorReport {
            id: janus_core::diagnostic::DiagnosticId::from_parts(1, 2).unwrap(),
            stage: super::VendorStage::Discover,
            success: true,
            elapsed_ms: 0,
            version: 0,
            detail: 5,
            source: None,
        };
        assert!(report.to_string().contains("dll_version=unknown"));
        let report = super::VendorReport {
            version: 79409,
            ..report
        };
        assert!(report.to_string().contains("dll_version=79409"));
    }

    #[test]
    fn backend_selection_never_broadens_automatic_driver_fallback() {
        assert!(Backend::Auto.auto_fallback(true, true));
        assert!(!Backend::Auto.auto_fallback(false, true));
        assert!(!Backend::Auto.auto_fallback(true, false));
        assert!(!Backend::ProbeRs.auto_fallback(true, true));
        assert!(!Backend::SeggerNative.auto_fallback(true, true));
        assert!(Backend::SeggerNative.explicit_native(true));
        assert!(!Backend::SeggerNative.explicit_native(false));
        assert!(!Backend::Auto.explicit_native(true));
        assert!(!Backend::ProbeRs.explicit_native(true));
        let mut p = ProbeId {
            vendor: 0x1366,
            product: 1,
            serial: Some("000123".into()),
            interface: None,
            kind: "J-Link".into(),
        };
        assert!(p.supports_vendor_native());
        p.serial = Some("abc".into());
        assert!(!p.supports_vendor_native());
        p.serial = Some("123".into());
        p.vendor = 0x1234;
        assert!(!p.supports_vendor_native());
    }
    use super::*;
    use crate::session::{Event, SendRequest, Transport};
    use janus_core::Direction;

    #[test]
    fn only_pinned_nusb_claim_incompatibility_is_classified_for_fallback() {
        let suffix = "(this error may be caused by not having the WinUSB driver installed; use Zadig (https://zadig.akeo.ie/) to install it for the J-Link device; this will replace the SEGGER J-Link driver)";
        for detail in [
            "incompatible driver is installed for this device",
            "incompatible driver is installed for this interface",
        ] {
            let e = DebugProbeError::Usb(std::io::Error::other(format!(
                "error while taking control over USB device: {detail}{suffix}"
            )));
            assert_eq!(
                probe_incident(Operation::ProbeOpen, &e).reason,
                Reason::DriverIncompatible
            );
            assert_eq!(
                probe_incident(Operation::Attach, &e).reason,
                Reason::UsbCommunication
            );
        }
        for text in [
            "access denied",
            "error while taking control over USB device: access denied",
            "incompatible driver is installed for this device",
            "error while taking control over USB device: incompatible driver is installed for this device but busy",
        ] {
            let e = DebugProbeError::Usb(std::io::Error::other(format!("{text}{suffix}")));
            assert_eq!(
                probe_incident(Operation::ProbeOpen, &e).reason,
                Reason::UsbCommunication
            );
        }
    }
    #[test]
    fn probe_error_metadata_uses_typed_usb_source_and_redacts_display() {
        let error = probe_rs::Error::Probe(DebugProbeError::Usb(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "private path / token / serial 12345",
        )));
        let incident = probe_incident(Operation::ProbeOpen, &error);
        assert_eq!(incident.reason, Reason::UsbCommunication);
        assert_eq!(incident.operation, Operation::ProbeOpen);
        assert_eq!(incident.io_kind, Some(std::io::ErrorKind::PermissionDenied));
        assert!(!incident.to_string().contains("private"));
        let fake = DebugProbeError::Other("USB Communication Error".into());
        assert_eq!(
            probe_incident(Operation::ProbeOpen, &fake).reason,
            Reason::Failed
        );
        let timeout = DebugProbeError::Timeout;
        assert_eq!(
            probe_incident(Operation::Attach, &timeout).reason,
            Reason::Timeout
        );
    }

    #[test]
    fn preflight_observation_is_attached_only_to_probe_open_incident() {
        let id = ProbeId {
            vendor: 0x1366,
            product: 0x0101,
            serial: Some("private-serial".into()),
            interface: None,
            kind: "J-Link".into(),
        };
        let driver = DriverDiagnostic {
            status: DriverStatus::Missing,
            problem: Some(28),
            node_status: Some(1024),
        };
        let source = DebugProbeError::Timeout;
        let TransportError::Diagnosed { incident, message } = typed_probe_error(
            &id,
            Operation::ProbeOpen,
            &source,
            "open failed: open probe: timeout".into(),
            Some(driver),
        ) else {
            panic!("expected diagnosed failure")
        };
        assert_eq!(incident.reason, Reason::Timeout); // diagnosis never guesses cause
        assert_eq!(incident.driver, Some(driver));
        assert_eq!(message, "open failed: open probe: timeout");
        assert!(!incident.to_string().contains("private-serial"));
        let TransportError::Diagnosed { incident, .. } = typed_probe_error(
            &id,
            Operation::Attach,
            &source,
            "open failed: attach target: timeout".into(),
            Some(driver),
        ) else {
            panic!("expected diagnosed failure")
        };
        assert_eq!(incident.driver, None);
        let TransportError::Diagnosed { incident, .. } = failed_probe_selection(
            &id,
            Reason::NotFound,
            "selected USB probe is no longer available",
        ) else {
            panic!("expected diagnosed failure")
        };
        assert_eq!(incident.probe, Some(ProbeKind::JLink));
        if cfg!(windows) {
            assert_eq!(
                incident.driver,
                Some(DriverDiagnostic::new(DriverStatus::Unknown))
            );
        } else {
            assert_eq!(incident.driver, None);
        }
    }
    struct Fake {
        inbound: Option<Vec<u8>>,
        outbound: Arc<parking_lot::Mutex<Vec<u8>>>,
        writable: bool,
    }
    impl ChannelIo for Fake {
        fn can_write(&self) -> bool {
            self.writable
        }
        fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
            let packet = self.inbound.take().unwrap_or_default();
            buf[..packet.len()].copy_from_slice(&packet);
            Ok((Route::Default, packet.len()))
        }
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            let n = buf.len().min(2);
            self.outbound.lock().extend_from_slice(&buf[..n]);
            Ok(n)
        }
    }

    fn fake_session(writable: bool) -> (Session, Arc<parking_lot::Mutex<Vec<u8>>>) {
        let outbound = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured = Arc::clone(&outbound);
        let session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut Fake {
                        inbound: Some(vec![0, 255, 13]),
                        outbound: captured.clone(),
                        writable,
                    },
                    commands,
                    out,
                )
            },
        );
        (session, outbound)
    }

    #[test]
    fn reset_preview_redacts_full_probe_identity() {
        let mut probe = ProbeId {
            vendor: 0x1366,
            product: 0x1069,
            interface: Some(4),
            serial: Some("987654321".into()),
            kind: "J-Link".into(),
        };
        assert_eq!(
            probe.reset_preview_label(),
            "J-Link 1366:1069 MI 04 / S/N ...4321"
        );
        assert!(!probe.reset_preview_label().contains("987654321"));
        probe.serial = Some("1234".into());
        assert!(probe.reset_preview_label().ends_with("...****"));
        probe.serial = Some("abc私密".into());
        assert!(probe.reset_preview_label().ends_with("...****"));
        assert!(!probe.matches_serial("4321"));
    }

    #[derive(Clone, Copy)]
    enum ResetFixtureResult {
        Success,
        Failure,
        Panic,
    }

    struct ResetFixtureIo {
        calls: Arc<parking_lot::Mutex<Vec<&'static str>>>,
        entered: Option<flume::Sender<()>>,
        leave: flume::Receiver<()>,
        result: ResetFixtureResult,
    }
    impl Drop for ResetFixtureIo {
        fn drop(&mut self) {
            self.calls.lock().push("release");
        }
    }
    impl ChannelIo for ResetFixtureIo {
        fn can_write(&self) -> bool {
            true
        }
        fn read(&mut self, _: &mut [u8]) -> Result<(Route, usize)> {
            self.calls.lock().push("read");
            if let Some(entered) = self.entered.take() {
                entered.send(()).unwrap();
                self.leave.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            Ok((Route::Default, 0))
        }
        fn write(&mut self, data: &[u8]) -> Result<usize> {
            self.calls.lock().push("write");
            Ok(data.len())
        }
        fn reset_target_once(&mut self) -> Result<()> {
            self.calls.lock().push("reset");
            match self.result {
                ResetFixtureResult::Success => Ok(()),
                ResetFixtureResult::Failure => Err(io_error("reset failure after issue")),
                ResetFixtureResult::Panic => panic!("synthetic reset panic after issue"),
            }
        }
    }

    fn reset_fixture(
        result: ResetFixtureResult,
    ) -> (
        Session,
        Arc<parking_lot::Mutex<Vec<&'static str>>>,
        flume::Receiver<()>,
        flume::Sender<()>,
    ) {
        let calls = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured = calls.clone();
        let (entered_tx, entered_rx) = flume::bounded(1);
        let (leave_tx, leave_rx) = flume::bounded(1);
        let config = Config {
            backend: Backend::ProbeRs,
            probe: ProbeId {
                vendor: 0x1366,
                product: 1,
                serial: Some("synthetic".into()),
                interface: Some(2),
                kind: "J-Link".into(),
            },
            chip: "TEST_M4".into(),
            core: 0,
            speed_khz: 1000,
            location: Location::Address(0x20000100),
            up: Some(0),
            additional_up: vec![2],
            down: Some(1),
            allow_vendor_fallback: false,
        };
        let session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened_rtt_reset_capable(config.clone(), false);
                pump(
                    &mut ResetFixtureIo {
                        calls: captured.clone(),
                        entered: Some(entered_tx.clone()),
                        leave: leave_rx.clone(),
                        result,
                    },
                    commands,
                    out,
                )
            },
        );
        (session, calls, entered_rx, leave_tx)
    }

    #[test]
    fn hardware_reset_capability_uses_concrete_factory_not_display_name_or_firmware() {
        use probe_rs::probe::{
            cmsisdap::CmsisDapFactory, jlink::JLinkFactory, stlink::StLinkFactory,
        };
        let make = |factory: &'static dyn probe_rs::probe::ProbeFactory, serial: &str| {
            DebugProbeInfo::new(
                "arbitrary-fixture-label",
                0x1366,
                1,
                Some(serial.into()),
                factory,
                Some(2),
                false,
            )
        };
        let jlink = make(&JLinkFactory, "synthetic-one");
        assert_eq!(
            hardware_reset_probe(&jlink),
            Some(HardwareResetProbe::JLink)
        );
        let stlink = make(&StLinkFactory, "synthetic-one");
        assert_eq!(
            hardware_reset_probe(&stlink),
            Some(HardwareResetProbe::StLink)
        );
        let dap = make(&CmsisDapFactory, "synthetic-one");
        assert_eq!(hardware_reset_probe(&dap), None);
        let cfg = Config {
            backend: Backend::ProbeRs,
            probe: ProbeId::from(&jlink),
            chip: "fixture".into(),
            core: 0,
            speed_khz: 1000,
            location: Location::Address(0x20000100),
            up: Some(0),
            additional_up: vec![],
            down: None,
            allow_vendor_fallback: false,
        };
        let others = [make(&JLinkFactory, "other-serial"), stlink, dap];
        assert!(exact_probe(&cfg, &others).is_err());
        let only = [make(&JLinkFactory, "synthetic-one")];
        assert!(exact_probe(&cfg, &only).is_ok());
        let ambiguous = [
            make(&JLinkFactory, "synthetic-one"),
            make(&JLinkFactory, "synthetic-one"),
        ];
        assert!(exact_probe(&cfg, &ambiguous).is_err());
    }

    #[cfg(all(
        any(windows, target_os = "linux", target_os = "macos"),
        feature = "rtt-vendor-native"
    ))]
    #[test]
    fn native_claim_reopen_after_release_and_quarantine_reports_recovery() {
        let probe = ProbeId {
            vendor: 0x1366,
            product: 1,
            serial: Some("synthetic-close-claim".into()),
            interface: Some(1),
            kind: "J-Link".into(),
        };
        let claim = Claim::take(&probe).unwrap();
        assert!(matches!(
            Claim::take(&probe),
            Err(TransportError::AlreadyOpen)
        ));
        drop(claim);
        let claim = Claim::take(&probe).unwrap();
        claim.quarantine();
        for _ in 0..2 {
            assert!(
                matches!(Claim::take(&probe), Err(TransportError::Diagnosed {incident,..}) if incident.reason == Reason::RecoveryRequired)
            );
        }
        // Test-only cleanup of this exact synthetic key.
        OPEN.lock().remove(&probe);
    }

    #[derive(Clone, Copy)]
    enum PinFixture {
        Success,
        Failure,
        Cancel,
        Expire,
        OpenFailed,
    }

    struct FakeRawResetProbe(Arc<parking_lot::Mutex<Vec<&'static str>>>);
    impl Drop for FakeRawResetProbe {
        fn drop(&mut self) {
            self.0.lock().push("raw_release");
        }
    }

    #[test]
    fn hardware_reset_runs_after_old_sdk_drop_under_same_claim_and_rechecks_final_gate() {
        use crate::session::RttResetOutcome;
        for scenario in [
            PinFixture::Success,
            PinFixture::Failure,
            PinFixture::Cancel,
            PinFixture::Expire,
            PinFixture::OpenFailed,
        ] {
            let calls = Arc::new(parking_lot::Mutex::new(Vec::new()));
            let observed = calls.clone();
            let (read_enter, reading) = flume::bounded(1);
            let (release_read, read_release) = flume::bounded(1);
            let (preparing, prepared) = flume::bounded(1);
            let (release_prepare, prepare_release) = flume::bounded(1);
            let config = Config {
                backend: Backend::ProbeRs,
                probe: ProbeId {
                    vendor: 0x1366,
                    product: 1,
                    serial: Some("synthetic-pin-claim".into()),
                    interface: Some(2),
                    kind: "J-Link".into(),
                },
                chip: "fixture".into(),
                core: 0,
                speed_khz: 1000,
                location: Location::Address(0x20000100),
                up: Some(0),
                additional_up: vec![],
                down: None,
                allow_vendor_fallback: false,
            };
            let exact = config.probe.clone();
            let mut session = Session::new(
                Capabilities {
                    boundary: Boundary::Stream,
                    rx: Route::Default,
                    tx: Route::Default,
                    topics: false,
                },
                move |commands, out| {
                    let _claim = Claim::take(&config.probe)?;
                    out.opened_rtt_reset_capable(config.clone(), true);
                    let exit = pump_control(
                        &mut ResetFixtureIo {
                            calls: observed.clone(),
                            entered: Some(read_enter.clone()),
                            leave: read_release.clone(),
                            result: ResetFixtureResult::Success,
                        },
                        commands,
                        out.clone(),
                        true,
                    )?;
                    let PumpExit::HardwareReset { id, deadline } = exit else {
                        return Ok(());
                    };
                    // Old IO gone; exact claim still prevents another Janus owner.
                    assert_eq!(observed.lock().as_slice(), ["read", "release"]);
                    hardware_reset_after_drop(
                        &out,
                        id,
                        deadline,
                        || {
                            assert!(Claim::take(&config.probe).is_err());
                            observed.lock().push("raw_open");
                            preparing.send(()).unwrap();
                            prepare_release
                                .recv_timeout(Duration::from_secs(5))
                                .unwrap();
                            if matches!(scenario, PinFixture::OpenFailed) {
                                return Err(io_error("synthetic raw open failed"));
                            }
                            Ok(FakeRawResetProbe(observed.clone()))
                        },
                        |_| {
                            assert!(Claim::take(&config.probe).is_err());
                            observed.lock().push("hardware_pin");
                            if matches!(scenario, PinFixture::Failure) {
                                Err(io_error("synthetic reset USB failure"))
                            } else {
                                Ok(())
                            }
                        },
                    )
                },
            );
            let events = session.take_events().unwrap();
            let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
            session.open().unwrap();
            assert_eq!(next(), Event::Opening);
            assert_eq!(next(), Event::Opened);
            reading.recv_timeout(Duration::from_secs(5)).unwrap();
            let system = session
                .rtt_reset_witness_for(RttResetMethod::System)
                .unwrap();
            let hardware = session
                .rtt_reset_witness_for(RttResetMethod::HardwarePin)
                .unwrap();
            assert_eq!(system.method(), RttResetMethod::System);
            assert_eq!(hardware.method(), RttResetMethod::HardwarePin);
            let deadline = Instant::now()
                + if matches!(scenario, PinFixture::Expire) {
                    Duration::from_secs(2)
                } else {
                    Duration::from_secs(5)
                };
            let id = session.reset_rtt_if_idle(hardware, deadline).unwrap();
            assert!(
                session.reset_rtt_if_idle(system, deadline).is_err(),
                "cannot replace an admitted method"
            );
            release_read.send(()).unwrap();
            prepared.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(
                Claim::take(&exact).is_err(),
                "claim covers raw re-open window"
            );
            if matches!(scenario, PinFixture::Cancel) {
                session.close().unwrap();
            }
            if matches!(scenario, PinFixture::Expire) {
                while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                    std::thread::park_timeout(remaining);
                }
            }
            release_prepare.send(()).unwrap();
            assert_eq!(next(), Event::Closing);
            let Event::RttResetFinished {
                request_id,
                outcome,
            } = next()
            else {
                panic!("expected typed reset receipt")
            };
            assert_eq!(request_id, id);
            let expected_calls = match scenario {
                PinFixture::Success => {
                    assert_eq!(outcome, RttResetOutcome::Confirmed);
                    vec!["read", "release", "raw_open", "hardware_pin", "raw_release"]
                }
                PinFixture::Failure => {
                    assert!(matches!(outcome, RttResetOutcome::Unknown(_)));
                    vec!["read", "release", "raw_open", "hardware_pin", "raw_release"]
                }
                PinFixture::Cancel | PinFixture::Expire => {
                    assert_eq!(outcome, RttResetOutcome::NotIssued);
                    vec!["read", "release", "raw_open", "raw_release"]
                }
                PinFixture::OpenFailed => {
                    let RttResetOutcome::NotIssuedWithError(error) = outcome else {
                        panic!("actual raw-open error must be in the reset receipt")
                    };
                    assert!(error.to_string().contains("synthetic raw open failed"));
                    // No second generic Error; the next event must be Closed.
                    vec!["read", "release", "raw_open"]
                }
            };
            assert!(matches!(next(), Event::Closed { .. }));
            assert_eq!(calls.lock().as_slice(), expected_calls.as_slice());
            assert!(
                Claim::take(&exact).is_ok(),
                "old and raw probe claim release precedes terminal event"
            );
        }
    }

    #[test]
    fn reset_command_is_one_shot_and_closes_before_receipt_on_success_failure_or_panic() {
        use crate::session::{Control, RttResetOutcome};
        for result in [
            ResetFixtureResult::Success,
            ResetFixtureResult::Failure,
            ResetFixtureResult::Panic,
        ] {
            let (mut session, calls, entered, leave) = reset_fixture(result);
            let events = session.take_events().unwrap();
            session.open().unwrap();
            let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(next(), Event::Opening);
            assert_eq!(next(), Event::Opened);
            entered.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(!session.rtt_reset_capable_for(RttResetMethod::HardwarePin));
            assert!(
                session
                    .rtt_reset_witness_for(RttResetMethod::HardwarePin)
                    .is_none()
            );
            let witness = session.rtt_reset_witness().unwrap();
            let duplicate = session.rtt_reset_witness().unwrap();
            assert_eq!(witness.reconnect_config().backend, Backend::ProbeRs);
            assert_eq!(
                witness.reconnect_config().location,
                Location::Address(0x20000100)
            );
            assert_eq!(witness.reconnect_config().additional_up, vec![2]);
            assert!(!witness.reconnect_config().allow_vendor_fallback);
            assert_eq!(
                calls.lock().as_slice(),
                ["read"],
                "ordinary attach does not reset"
            );
            let id = session
                .reset_rtt_if_idle(witness, Instant::now() + Duration::from_secs(3))
                .unwrap();
            assert!(!session.rtt_reset_capable());
            assert!(
                session
                    .reset_rtt_if_idle(duplicate, Instant::now() + Duration::from_secs(3))
                    .is_err()
            );
            assert!(session.send(SendRequest::bytes(&b"old"[..])).is_err());
            assert!(
                session
                    .execute(Control::ConfigureSerial(
                        janus_core::ConnectParams::default()
                    ))
                    .is_err()
            );
            leave.send(()).unwrap();
            assert_eq!(next(), Event::Closing);
            let Event::RttResetFinished {
                request_id,
                outcome,
            } = next()
            else {
                panic!("typed reset receipt")
            };
            assert_eq!(request_id, id);
            assert_eq!(
                calls.lock().as_slice(),
                ["read", "reset", "release"],
                "no stale IO after reset, old resource released before receipt"
            );
            match result {
                ResetFixtureResult::Success => assert_eq!(outcome, RttResetOutcome::Confirmed),
                _ => assert!(matches!(outcome, RttResetOutcome::Unknown(_))),
            }
            assert!(matches!(next(), Event::Closed { .. }));
        }
    }

    #[test]
    fn reset_admission_rejects_busy_expired_foreign_and_close_before_issue_is_not_issued() {
        use crate::session::RttResetOutcome;
        let (mut session, calls, entered, leave) = reset_fixture(ResetFixtureResult::Success);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        let expiry = Instant::now() + Duration::from_secs(3);
        let (mut foreign, _, foreign_entered, foreign_leave) =
            reset_fixture(ResetFixtureResult::Success);
        let foreign_events = foreign.take_events().unwrap();
        foreign.open().unwrap();
        assert_eq!(
            foreign_events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Opening
        );
        assert_eq!(
            foreign_events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Opened
        );
        foreign_entered
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert!(
            session
                .reset_rtt_if_idle(foreign.rtt_reset_witness().unwrap(), expiry)
                .is_err()
        );
        foreign.close().unwrap();
        foreign_leave.send(()).unwrap();
        assert!(
            session
                .reset_rtt_if_idle(session.rtt_reset_witness().unwrap(), Instant::now())
                .is_err()
        );
        // An admitted send cannot be flushed or overtaken by a reset.
        session.send(SendRequest::bytes(&b"pending"[..])).unwrap();
        assert!(
            session
                .reset_rtt_if_idle(session.rtt_reset_witness().unwrap(), expiry)
                .is_err()
        );
        leave.send(()).unwrap();
        assert!(matches!(next(), Event::Data { .. }));
        let id = session
            .reset_rtt_if_idle(session.rtt_reset_witness().unwrap(), expiry)
            .unwrap();
        // Separate deterministic close-before-issue race below: this session
        // can legitimately issue before close, so do not assert cancellation.
        assert_eq!(next(), Event::Closing);
        assert!(
            matches!(next(),Event::RttResetFinished{request_id,outcome:RttResetOutcome::Confirmed} if request_id==id)
        );
        assert!(matches!(next(), Event::Closed { .. }));
        assert_eq!(calls.lock().iter().filter(|c| **c == "reset").count(), 1);

        let (mut session, calls, entered, leave) = reset_fixture(ResetFixtureResult::Success);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        let id = session
            .reset_rtt_if_idle(
                session.rtt_reset_witness().unwrap(),
                Instant::now() + Duration::from_secs(3),
            )
            .unwrap();
        session.close().unwrap();
        leave.send(()).unwrap();
        assert_eq!(next(), Event::Closing);
        assert_eq!(
            next(),
            Event::RttResetFinished {
                request_id: id,
                outcome: RttResetOutcome::NotIssued
            }
        );
        assert!(matches!(next(), Event::Closed { .. }));
        assert_eq!(calls.lock().as_slice(), ["read", "release"]);
        let (ordinary, _) = fake_session(true);
        assert!(ordinary.rtt_reset_witness().is_none());
    }

    #[test]
    fn reset_witness_does_not_authorize_a_new_open_cycle_or_unissued_deadline() {
        use crate::session::RttResetOutcome;
        let (mut session, calls, entered, leave) = reset_fixture(ResetFixtureResult::Success);
        let events = session.take_events().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
        session.open().unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        let stale = session.rtt_reset_witness().unwrap();
        session.close().unwrap();
        leave.send(()).unwrap();
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
        session.open().unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            session
                .reset_rtt_if_idle(stale, Instant::now() + Duration::from_secs(3))
                .is_err()
        );
        let deadline = Instant::now() + Duration::from_millis(250);
        let id = session
            .reset_rtt_if_idle(session.rtt_reset_witness().unwrap(), deadline)
            .unwrap();
        // Driver cannot issue until this real, monotonic deadline has elapsed;
        // the fixture's barrier fixes ordering without relying on scheduler sleeps.
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            std::thread::park_timeout(remaining);
        }
        leave.send(()).unwrap();
        assert_eq!(next(), Event::Closing);
        assert_eq!(
            next(),
            Event::RttResetFinished {
                request_id: id,
                outcome: RttResetOutcome::NotIssued
            }
        );
        assert!(matches!(next(), Event::Closed { .. }));
        assert_eq!(
            calls.lock().as_slice(),
            ["read", "release", "read", "release"]
        );
    }

    #[test]
    fn simulated_rtt_preserves_binary_and_partially_written_requests_in_order() {
        let (mut session, bytes) = fake_session(true);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let Event::Data { packet, .. } = next() else {
            panic!("expected incoming RTT bytes")
        };
        assert_eq!(packet.direction, Direction::Rx);
        assert_eq!(packet.payload.as_ref(), &[0, 255, 13]);
        let sent = [
            session
                .send(SendRequest::bytes(vec![1, 2, 3, 4, 5]))
                .unwrap(),
            session.send(SendRequest::bytes(vec![6, 7, 8])).unwrap(),
        ];
        for id in sent {
            assert!(
                matches!(next(), Event::Data { request_id: Some(request), .. } if request == id)
            );
        }
        assert_eq!(*bytes.lock(), [1, 2, 3, 4, 5, 6, 7, 8]);
        session.close().unwrap();
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
    }

    #[test]
    fn read_only_native_session_rejects_tx_without_writing() {
        let (mut session, bytes) = fake_session(false);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let id = session.send(SendRequest::bytes(vec![1])).unwrap();
        loop {
            if let Event::SendFailed { request_id, error } = next() {
                assert_eq!(request_id, id);
                assert_eq!(error, TransportError::Unsupported);
                break;
            }
        }
        assert!(bytes.lock().is_empty());
    }

    struct Backlog {
        next: usize,
        reads: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ChannelIo for Backlog {
        fn can_write(&self) -> bool {
            false
        }
        fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self.next >= 160 {
                return Ok((Route::Default, 0));
            }
            let route = if self.next % 2 == 0 {
                Route::Default
            } else {
                Route::RttUp(2)
            };
            buf[0] = self.next as u8;
            self.next += 1;
            Ok((route, 1))
        }
        fn write(&mut self, _: &[u8]) -> Result<usize> {
            Err(TransportError::Unsupported)
        }
    }

    #[test]
    fn continuous_rx_drains_without_waiting_for_commands() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let worker_reads = Arc::clone(&reads);
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut Backlog {
                        next: 0,
                        reads: worker_reads.clone(),
                    },
                    commands,
                    out,
                )
            },
        );
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opening
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opened
        );
        let start = Instant::now();
        let deadline = start + Duration::from_millis(800);
        let mut count = 0usize;
        while count < 160 {
            let wait = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(wait) {
                Ok(Event::Data { packet, .. }) => {
                    assert_eq!(packet.payload.as_ref(), &[count as u8]);
                    let expected = if count % 2 == 0 {
                        Route::Default
                    } else {
                        Route::RttUp(2)
                    };
                    assert_eq!(packet.route, expected);
                    count += 1;
                }
                _ => break,
            }
        }
        session.close().unwrap();
        while let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
            if matches!(event, Event::Closed { .. }) {
                break;
            }
        }
        assert_eq!(
            count,
            160,
            "received only {count} chunks in {:?}",
            start.elapsed()
        );
    }

    struct HotRx {
        writes: Arc<parking_lot::Mutex<Vec<u8>>>,
        stall: bool,
    }
    impl ChannelIo for HotRx {
        fn can_write(&self) -> bool {
            true
        }
        fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
            buf[0] = 0x5a;
            Ok((Route::Default, 1))
        }
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            if self.stall {
                return Ok(0);
            }
            let n = buf.len().min(2);
            self.writes.lock().extend_from_slice(&buf[..n]);
            Ok(n)
        }
    }
    #[test]
    fn hot_rx_does_not_starve_writes_or_close() {
        let writes = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let received = Arc::clone(&writes);
        let mut s = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut HotRx {
                        writes: received.clone(),
                        stall: false,
                    },
                    commands,
                    out,
                )
            },
        );
        let events = s.take_events().unwrap();
        s.open().unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opening
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opened
        );
        let id = s.send(SendRequest::bytes(vec![1, 2, 3, 4, 5])).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut confirmed = false;
        while Instant::now() < deadline {
            if matches!(events.recv_timeout(Duration::from_millis(20)),Ok(Event::Data{request_id:Some(i),..}) if i==id)
            {
                confirmed = true;
                break;
            }
        }
        s.close().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut closed = false;
        while Instant::now() < deadline {
            if matches!(
                events.recv_timeout(Duration::from_millis(20)),
                Ok(Event::Closed { .. })
            ) {
                closed = true;
                break;
            }
        }
        assert!(confirmed && closed);
        assert_eq!(*writes.lock(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn full_down_ring_times_out_even_while_rx_is_busy() {
        let writes = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let received = Arc::clone(&writes);
        let mut s = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut HotRx {
                        writes: received.clone(),
                        stall: true,
                    },
                    commands,
                    out,
                )
            },
        );
        let events = s.take_events().unwrap();
        s.open().unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opening
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opened
        );
        let id = s.send(SendRequest::bytes(vec![1, 2, 3])).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut error = None;
        while Instant::now() < deadline {
            if let Ok(Event::SendFailed {
                request_id,
                error: e,
            }) = events.recv_timeout(Duration::from_millis(20))
            {
                if request_id == id {
                    error = Some(e);
                    break;
                }
            }
        }
        s.close().unwrap();
        while let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
            if matches!(event, Event::Closed { .. }) {
                break;
            }
        }
        assert!(
            matches!(error,Some(TransportError::Operation(message)) if message.contains("0/3 bytes"))
        );
        assert!(writes.lock().is_empty());
    }

    #[test]
    fn empty_rtt_rings_do_not_busy_spin() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let mut s = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut Backlog {
                        next: 160,
                        reads: counted.clone(),
                    },
                    commands,
                    out,
                )
            },
        );
        let events = s.take_events().unwrap();
        s.open().unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opening
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Opened
        );
        std::thread::sleep(Duration::from_millis(100));
        s.close().unwrap();
        while let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
            if matches!(event, Event::Closed { .. }) {
                break;
            }
        }
        let polls = reads.load(std::sync::atomic::Ordering::Relaxed);
        assert!((1..=40).contains(&polls), "unexpected idle polls: {polls}");
    }

    #[test]
    fn sparse_channel_ids_are_not_array_indices() {
        let channels = [
            ChannelInfo {
                number: 2,
                name: None,
                capacity: 32,
            },
            ChannelInfo {
                number: 4,
                name: None,
                capacity: 32,
            },
        ];
        assert_eq!(channel_index(&channels, Some(4)).unwrap(), Some(1));
        assert!(channel_index(&channels, Some(0)).is_err());
        assert_eq!(channel_index(&channels, None).unwrap(), None);
        assert_eq!(
            selected_ups(&channels, Some(4), &[2]).unwrap(),
            [(1, Route::Default), (0, Route::RttUp(2))]
        );
        assert!(selected_ups(&channels, Some(4), &[4]).is_err());
    }

    #[test]
    fn reconnect_open_guard_is_transient_and_rejects_cancelled_abandoned_owner() {
        let owner = Arc::new(AtomicBool::new(false));
        let weak = Arc::downgrade(&owner);
        let opening = reconnect_open_guard(&weak, false).unwrap();
        assert_eq!(Arc::strong_count(&owner), 2);
        drop(opening);
        assert_eq!(Arc::strong_count(&owner), 1);
        assert!(reconnect_open_guard(&weak, true).is_err());
        owner.store(true, Ordering::Release);
        assert!(reconnect_open_guard(&weak, false).is_err());
        drop(owner);
        assert!(weak.upgrade().is_none());
        assert!(reconnect_open_guard(&weak, false).is_err());
    }

    fn reset_catalog(up: &[usize], down: &[usize]) -> Catalog {
        let channels = |indices: &[usize]| {
            indices
                .iter()
                .map(|&number| ChannelInfo {
                    number,
                    name: None,
                    capacity: 32,
                })
                .collect()
        };
        Catalog {
            address: 0x20001000,
            up: channels(up),
            down: channels(down),
            ..Default::default()
        }
    }

    #[test]
    fn reconnect_catalog_waits_for_selected_rings_without_reading_data() {
        let polls = std::cell::Cell::new(0);
        let pauses = std::cell::Cell::new(0);
        let (value, catalog) = wait_reconnect_catalog(
            Some(0),
            &[2],
            Some(1),
            || false,
            || polls.get() >= 8,
            || pauses.set(pauses.get() + 1),
            || {
                let count = polls.get() + 1;
                polls.set(count);
                Ok(match count {
                    1 => None,
                    2 => Some((count, reset_catalog(&[0], &[]))),
                    _ => Some((count, reset_catalog(&[0, 2, 42], &[1]))),
                })
            },
        )
        .expect("selected directory becomes ready");
        assert!(value >= 3 && value < 8);
        assert_eq!(catalog.up.len(), 3);
        assert_eq!(
            selected_ups(&catalog.up, Some(0), &[2]).unwrap(),
            [(0, Route::Default), (1, Route::RttUp(2))]
        );
        assert_eq!(pauses.get(), polls.get() - 1);
    }

    #[test]
    fn reconnect_catalog_stops_on_deadline_cancellation_or_fatal_metadata() {
        let calls = std::cell::Cell::new(0);
        let incomplete = || {
            calls.set(calls.get() + 1);
            Ok(Some(((), reset_catalog(&[0], &[]))))
        };
        let deadline = wait_reconnect_catalog(
            Some(0),
            &[2],
            Some(1),
            || false,
            || calls.get() >= 3,
            || {},
            incomplete,
        );
        assert!(matches!(
            deadline,
            Err(MetadataFailure::Fatal(TransportError::Io(
                std::io::ErrorKind::TimedOut,
                _
            )))
        ));
        assert_eq!(calls.get(), 3);
        calls.set(0);
        let cancelled = wait_reconnect_catalog(
            Some(0),
            &[2],
            Some(1),
            || calls.get() >= 1,
            || false,
            || {},
            incomplete,
        );
        assert!(matches!(
            cancelled,
            Err(MetadataFailure::Fatal(TransportError::Io(
                std::io::ErrorKind::Interrupted,
                _
            )))
        ));
        assert_eq!(calls.get(), 1);
        calls.set(0);
        let fatal = wait_reconnect_catalog::<()>(
            Some(0),
            &[2],
            Some(1),
            || false,
            || false,
            || {},
            || {
                calls.set(calls.get() + 1);
                Err(MetadataFailure::Fatal(invalid("malformed control block")))
            },
        );
        assert!(
            matches!(fatal, Err(MetadataFailure::Fatal(TransportError::InvalidConfiguration(ref message))) if message=="malformed control block")
        );
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn wide_sparse_directory_keeps_only_bounded_selected_channels() {
        let channels: Vec<_> = (0..MAX_CATALOG_CHANNELS)
            .filter(|n| *n != 1)
            .map(|number| ChannelInfo {
                number,
                name: None,
                capacity: 16,
            })
            .collect();
        let selected = selected_ups(&channels, Some(254), &[17, 200]).unwrap();
        assert_eq!(
            selected,
            [
                (253, Route::Default),
                (16, Route::RttUp(17)),
                (199, Route::RttUp(200))
            ]
        );
        assert!(selected_ups(&channels, Some(1), &[]).is_err());
        assert!(selected_ups(&channels, Some(255), &[]).is_err());
        let sixteen: Vec<_> = (2..18).collect();
        assert!(selected_ups(&channels, None, &sixteen).is_ok());
        assert!(selected_ups(&channels, Some(0), &sixteen).is_err());
        assert!(validate_selection(None, &[], Some(254)).is_ok());
        assert!(validate_selection(None, &[], Some(255)).is_err());
        assert!(validate_selection(Some(1), &[1], None).is_err());
    }

    #[derive(Debug)]
    struct FixtureStatus {
        ms: u32,
        counters: [(u32, u32); 3],
        missed: u32,
    }

    fn fixture_status(bytes: &[u8], event: &str) -> Option<FixtureStatus> {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter_map(|line| {
                let field = |key: &str| line.split_whitespace().find_map(|s| s.strip_prefix(key));
                if !line.starts_with("RTT0 ") || field("event=")? != event {
                    return None;
                }
                let counts = |key| {
                    let (ok, drop) = field(key)?.split_once('/')?;
                    Some((ok.parse().ok()?, drop.parse().ok()?))
                };
                Some(FixtureStatus {
                    ms: field("ms=")?.parse().ok()?,
                    counters: [counts("u0=")?, counts("u1=")?, counts("u2=")?],
                    missed: field("missed=")?.parse().ok()?,
                })
            })
            .last()
    }

    fn wave_records(bytes: &[u8]) -> Vec<(u32, u32)> {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter_map(|line| {
                let values = line.split(',').collect::<Vec<_>>();
                if values.len() != 7
                    || values[2..6].iter().any(|s| s.parse::<i32>().is_err())
                    || values[6].parse::<u32>().is_err()
                {
                    return None;
                }
                Some((values[0].parse().ok()?, values[1].parse().ok()?))
            })
            .collect()
    }

    fn binary_records(bytes: &[u8]) -> Vec<(u32, u32)> {
        let mut records = Vec::new();
        let mut i = 0;
        while i + 24 <= bytes.len() {
            if bytes[i..i + 4] != [0xff, 0, 0xa5, 0x5a] {
                i += 1;
                continue;
            }
            let len = usize::from(bytes[i + 5]);
            let end = i + 24 + len;
            if bytes[i + 4] != 1 || len != 8 || end > bytes.len() {
                i += 1;
                continue;
            }
            let checksum = bytes[i..end - 2]
                .iter()
                .fold(0u16, |sum, b| sum.wrapping_add(u16::from(*b)));
            if checksum != u16::from_le_bytes(bytes[end - 2..end].try_into().unwrap()) {
                i += 1;
                continue;
            }
            records.push((
                u32::from_le_bytes(bytes[i + 6..i + 10].try_into().unwrap()),
                u32::from_le_bytes(bytes[i + 10..i + 14].try_into().unwrap()),
            ));
            i = end;
        }
        records
    }

    fn sequence_gaps(records: &[(u32, u32)]) -> u64 {
        records
            .windows(2)
            .map(|w| u64::from(w[1].0.wrapping_sub(w[0].0).saturating_sub(1)))
            .sum()
    }

    #[test]
    fn fixture_frame_analysis_detects_sequence_gaps_and_bad_checksums() {
        let mut bytes = Vec::new();
        for seq in [1u32, 3] {
            let mut f = vec![0xff, 0, 0xa5, 0x5a, 1, 8];
            f.extend(seq.to_le_bytes());
            f.extend(100u32.to_le_bytes());
            f.extend([0; 8]);
            f.extend([0, 255, 1, 2, 3, 4, 5, 6]);
            let sum = f
                .iter()
                .fold(0u16, |sum, b| sum.wrapping_add(u16::from(*b)));
            f.extend(sum.to_le_bytes());
            bytes.extend(f);
        }
        assert_eq!(sequence_gaps(&binary_records(&bytes)), 1);
        bytes[31] ^= 1;
        assert_eq!(binary_records(&bytes), [(3, 100)]);
        assert_eq!(
            wave_records(
                b"1,100,-1,2,3,4,0
3,102,4,5,6,7,1
bad"
            ),
            [(1, 100), (3, 102)]
        );
        let s = fixture_status(
            b"RTT0 seq=1 ms=123 event=FAST u0=1/2 u1=3/4 u2=5/6 d0=0 d1=0 overflow=0 missed=7
",
            "FAST",
        )
        .unwrap();
        assert_eq!(
            (s.ms, s.counters, s.missed),
            (123, [(1, 2), (3, 4), (5, 6)], 7)
        );
    }

    fn fixture_collect(
        events: &flume::Receiver<Event>,
        raw: &mut [Vec<u8>; 3],
        duration: Duration,
        until: Option<&str>,
    ) -> std::result::Result<(), String> {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            match events.recv_timeout(
                end.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
            ) {
                Ok(Event::Data { packet, .. }) if packet.direction == Direction::Rx => {
                    let ch = match packet.route {
                        Route::Default => 0,
                        Route::RttUp(1) => 1,
                        Route::RttUp(2) => 2,
                        route => return Err(format!("unexpected route {route:?}")),
                    };
                    raw[ch].extend_from_slice(&packet.payload);
                    if ch == 0
                        && until.is_some_and(|event| fixture_status(&raw[0], event).is_some())
                    {
                        return Ok(());
                    }
                }
                Ok(Event::SendFailed { error, .. }) => return Err(error.to_string()),
                Ok(Event::Error(error)) => return Err(format!("RTT transport error: {error}")),
                Ok(Event::Closed { reason }) => {
                    return Err(format!("RTT session unexpectedly closed: {reason}"));
                }
                Ok(_) | Err(flume::RecvTimeoutError::Timeout) => {}
                Err(flume::RecvTimeoutError::Disconnected) => {
                    return Err("RTT receiver disconnected".into());
                }
            }
        }
        if let Some(event) = until {
            Err(format!("timed out waiting for fixture {event}"))
        } else {
            Ok(())
        }
    }

    // Explicitly gated: not part of CI and never automatically opens an arbitrary probe.
    // The approved Nordic fixture recognizes only benign mode/status commands.
    #[test]
    fn auto_candidates_are_bounded_aligned_and_inside_selected_ram() {
        let ram = vec![0x2000_0000..0x2000_1000, 0x2000_2000..0x2000_3000];
        let preferred = 0x2000_0100;
        let candidates = auto_candidates(
            &ram,
            [Some(0x0800_0040), Some(preferred), Some(preferred)],
            [0, 0x2000_1000, 0x2000_0ffc, 0x2000_0001, 0x2000_2000]
                .into_iter()
                .chain((0..10).map(|i| 0x2000_0000 + i * 4)),
        );
        assert_eq!(candidates.len(), MAX_AUTO_CANDIDATES);
        assert_eq!(candidates[0], (preferred, 0x2000_1000));
        assert_eq!(candidates[1], (0x2000_2000, 0x2000_3000));
        assert_eq!(rtt_ram_end(&ram, 0x2000_0fe8), Some(0x2000_1000));
        assert_eq!(rtt_ram_end(&ram, u64::MAX - 3), None);
    }

    #[test]
    fn auto_checks_beyond_first_hit_and_reports_ambiguity_or_miss() {
        let candidates = vec![(4, 80), (32, 80)];
        let mut seen = Vec::new();
        let ambiguity = confirm_auto_candidates(candidates.clone(), |a, _| {
            seen.push(a);
            Ok(Some(a))
        })
        .unwrap_err()
        .into_error()
        .to_string();
        assert_eq!(seen, vec![4, 32]);
        assert!(ambiguity.contains("Multiple Auto RTT candidates matched"));
        let absent = confirm_auto_candidates::<u64>(candidates, |_, _| Ok(None));
        assert_eq!(absent.unwrap(), None);
    }

    #[test]
    fn auto_fallback_only_runs_on_clean_auto_miss() {
        assert_eq!(
            use_address_fallback(&Location::Auto, Ok(None), || Ok(0x1100)).unwrap(),
            0x1100
        );
        assert_eq!(
            use_address_fallback(&Location::Auto, Ok(Some(0x1040)), || panic!(
                "already found"
            ))
            .unwrap(),
            0x1040
        );
        let miss =
            use_address_fallback::<u64>(&Location::Quick, Ok(None), || panic!("Quick cannot scan"))
                .unwrap_err()
                .into_error()
                .to_string();
        assert!(miss.contains("Quick locate") && miss.contains("ELF/AXF"));
        let error = use_address_fallback::<u64>(
            &Location::Auto,
            Err(MetadataFailure::Fatal(invalid("ambiguous"))),
            || panic!("failures cannot scan"),
        )
        .unwrap_err()
        .into_error()
        .to_string();
        assert!(error.contains("ambiguous"));
    }

    #[test]
    fn auto_fallback_only_reads_whole_words_in_permitted_ranges() {
        use probe_rs::rtt::ScanRegion;
        let ram = [0x1000..0x2000, 0x3000..0x4000];
        let explicit = ScanRegion::Ranges(vec![0x0f13..0x1205, 0x1158..0x1403, 0x2500..0x3102]);
        assert_eq!(
            auto_search_ranges(&ram, &explicit),
            [0x1000..0x1400, 0x3000..0x3100]
        );
        assert!(auto_search_ranges(&ram, &ScanRegion::Ranges(Vec::new())).is_empty());
        assert!(auto_search_ranges(&ram, &ScanRegion::Exact(0x1040)).is_empty());
        assert_eq!(auto_search_ranges(&ram, &ScanRegion::Ram), ram);
    }

    #[test]
    fn auto_ram_search_stops_after_first_validated_block() {
        let ram = 0x2000_0000..0x2004_0000;
        let first = ram.start + 0x1100;
        let later = ram.start + 0x9000;
        let mut reads = Vec::new();
        let mut validated = Vec::new();
        let resolved = scan_rtt_ram(
            &mut (),
            std::iter::once(ram.clone()).collect(),
            |_, addr, buf| {
                reads.push((addr, buf.len()));
                buf.fill(0);
                for (i, out) in buf.iter_mut().enumerate() {
                    let pos = addr + i as u64;
                    if let Some(offset) = [first, later]
                        .iter()
                        .filter_map(|candidate| pos.checked_sub(*candidate))
                        .find(|offset| *offset < Rtt::RTT_ID.len() as u64)
                    {
                        *out = Rtt::RTT_ID[offset as usize];
                    }
                }
                Ok(())
            },
            |_, addr, end| {
                assert_eq!(end, ram.end);
                validated.push(addr);
                Ok(addr)
            },
        );
        assert_eq!(resolved.unwrap(), first);
        assert_eq!(validated, [first]);
        assert_eq!(reads, [(ram.start, 4096), (ram.start + 4096, 4096)]);
    }

    #[test]
    fn auto_ram_search_handles_a_split_header_when_growing_reads() {
        let range = 0x2000_0000..0x2001_0000;
        let expected = range.start + 8192 - 8;
        let mut reads = Vec::new();
        let got = scan_rtt_ram(
            &mut (),
            std::iter::once(range.clone()).collect(),
            |_, addr, buf| {
                reads.push((addr, buf.len()));
                buf.fill(0);
                for (i, out) in buf.iter_mut().enumerate() {
                    if let Some(value) = (addr + i as u64)
                        .checked_sub(expected)
                        .and_then(|offset| Rtt::RTT_ID.get(offset as usize))
                    {
                        *out = *value;
                    }
                }
                Ok(())
            },
            |_, addr, end| {
                assert_eq!(end, range.end);
                Ok(addr)
            },
        );
        assert_eq!(got.unwrap(), expected);
        assert_eq!(
            reads,
            [
                (range.start, 4096),
                (range.start + 4096, 4096),
                (range.start + 8192, 16384),
            ]
        );
    }

    #[test]
    fn auto_ram_search_preserves_invalid_metadata_error() {
        let got = scan_rtt_ram(
            &mut (),
            std::iter::once(0x2000_0000..0x2004_0000).collect(),
            |_, addr, bytes| {
                assert_eq!(addr, 0x2000_0000, "must not read after validation failed");
                bytes.fill(0);
                bytes[..Rtt::RTT_ID.len()].copy_from_slice(&Rtt::RTT_ID);
                Ok(())
            },
            |_, _, _| Err::<(), _>(MetadataFailure::Fatal(invalid("malformed metadata"))),
        );
        assert!(
            got.unwrap_err()
                .into_error()
                .to_string()
                .contains("malformed metadata")
        );
    }

    #[test]
    fn scan_carries_fifteen_bytes_without_overlapping_usb_reads() {
        let mut scan = ScanWindow::new();
        let chunk = RTT_SCAN_CHUNK;
        let base = 0x2000_0000u64;
        let offset = chunk - 8;
        let mut ram = vec![0u8; 2 * chunk + 3];
        ram[offset..offset + Rtt::RTT_ID.len()].copy_from_slice(&Rtt::RTT_ID);
        let mut found = vec![];
        let mut reads = vec![];
        for (step, input) in ram.chunks(chunk).enumerate() {
            let pos = base + (step * chunk) as u64;
            reads.push((pos, input.len()));
            scan.input(input.len()).copy_from_slice(input);
            let (start, bytes) = scan.view(pos, input.len());
            found.extend(
                bytes
                    .windows(Rtt::RTT_ID.len())
                    .enumerate()
                    .filter(|(_, bytes)| *bytes == Rtt::RTT_ID)
                    .map(|(i, _)| start + i as u64),
            );
            scan.advance(input.len());
        }
        assert_eq!(found, vec![base + offset as u64]);
        assert_eq!(
            reads,
            vec![
                (base, chunk),
                (base + chunk as u64, chunk),
                (base + (2 * chunk) as u64, 3)
            ]
        );
        scan.reset();
        assert_eq!(scan.view(base, 0), (base, [].as_slice()));
    }

    #[test]
    fn segger_vector_hint_requires_tag_and_vtor_alignment() {
        assert_eq!(decode_rtt_vector(0x2000_1102), Some(0x2000_1100));
        assert_eq!(decode_rtt_vector(0x2000_1100), None);
        assert_eq!(decode_rtt_vector(0x2000_1103), None);
        assert_eq!(vtor_slot(0x100000), Some(0x100020));
        assert_eq!(vtor_slot(0x100040), None);
    }

    #[test]
    fn chip_completion_limits_suggestions_and_prioritizes_exact_matches() {
        let results = chip_choices(" nRf54L15 ");
        assert!(
            results
                .first()
                .is_some_and(|name| name.eq_ignore_ascii_case("nRF54L15"))
        );
        assert_eq!(chip_choices("").len(), 48);
        assert!(!chip_choices("54L15").is_empty());
        assert!(chip_choices("not_a_real_chip").is_empty());
    }

    #[test]
    #[ignore = "physical nRF54L15 RTT fixture; explicit probe/ELF/output/duration permission required"]
    fn physical_rtt_fixture_benchmark() {
        assert_eq!(
            std::env::var("JANUS_RTT_PHYSICAL").as_deref(),
            Ok("approved")
        );
        let serial = std::env::var("JANUS_RTT_SERIAL").expect("explicit probe serial");
        assert!(!serial.is_empty());
        let requested = std::env::var("JANUS_RTT_SPEED_KHZ").unwrap();
        let speed: u32 = if requested.eq_ignore_ascii_case("auto") {
            0
        } else {
            requested.parse().unwrap()
        };
        assert!(speed == 0 || (MIN_SPEED_KHZ..=MAX_SPEED_KHZ).contains(&speed));
        let seconds: u64 = std::env::var("JANUS_RTT_DURATION_SECS")
            .unwrap()
            .parse()
            .unwrap();
        assert!((5..=30).contains(&seconds));
        let mode = std::env::var("JANUS_RTT_PUMP").unwrap();
        assert!(matches!(mode.as_str(), "legacy" | "adaptive"));
        let waveform_fixture =
            PathBuf::from(std::env::var_os("JANUS_RTT_ELF").expect("matching ELF"));
        assert!(waveform_fixture.is_absolute());
        let expected_address = address(&Location::Elf(waveform_fixture.clone())).unwrap();
        let output =
            PathBuf::from(std::env::var_os("JANUS_RTT_OUTPUT").expect("new output directory"));
        assert!(output.is_absolute() && !output.exists());
        std::fs::create_dir(&output).unwrap();
        let matches = list_probes()
            .into_iter()
            .filter(|p| p.id.serial.as_deref() == Some(serial.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "exactly one matching probe required");
        let config = Config {
            backend: Backend::ProbeRs,
            probe: matches[0].id.clone(),
            chip: std::env::var("JANUS_RTT_CHIP").expect("exact target chip"),
            core: 0,
            speed_khz: speed,
            location: match std::env::var("JANUS_RTT_LOCATION").as_deref() {
                Ok("auto") => Location::Auto,
                Ok("quick") => Location::Quick,
                Ok("manual") => {
                    Location::Address(address(&Location::Elf(waveform_fixture)).unwrap())
                }
                _ => Location::Elf(waveform_fixture),
            },
            up: Some(0),
            additional_up: vec![1, 2],
            down: Some(0),
            allow_vendor_fallback: false,
        };
        let total_start = Instant::now();
        if config.location == Location::Auto {
            let started = Instant::now();
            assert_eq!(
                inspect(&config).expect("cold Auto").address,
                expected_address
            );
            eprintln!(
                "cold Auto inspect total {:.3} ms",
                started.elapsed().as_secs_f64() * 1000.
            );
            let started = Instant::now();
            let quick = Config {
                location: Location::Quick,
                ..config.clone()
            };
            assert_eq!(
                inspect(&quick).expect("warm Quick").address,
                expected_address
            );
            eprintln!(
                "warm Quick inspect total {:.3} ms",
                started.elapsed().as_secs_f64() * 1000.
            );
        }
        if config.location == Location::Quick {
            let started = Instant::now();
            let error = inspect(&config)
                .expect_err("fixture has no cold Quick hint")
                .to_string();
            assert!(
                error.contains("No Quick locate RTT address candidate matched"),
                "{error}"
            );
            eprintln!(
                "cold Quick explicit miss total {:.3} ms",
                started.elapsed().as_secs_f64() * 1000.
            );
            let elf = Config {
                location: Location::Elf(PathBuf::from(std::env::var_os("JANUS_RTT_ELF").unwrap())),
                ..config.clone()
            };
            assert_eq!(
                inspect(&elf).expect("seed with matching ELF").address,
                expected_address
            );
        }
        eprintln!(
            "RTT fixture setup total {:.3} ms",
            total_start.elapsed().as_secs_f64() * 1000.
        );
        let adaptive = mode == "adaptive";
        let (mut session, cache) = if adaptive {
            into_session(config)
        } else {
            let cache = Arc::new(OnceLock::new());
            let c = Arc::clone(&cache);
            let session = Session::new(
                Capabilities {
                    boundary: Boundary::Stream,
                    rx: Route::Default,
                    tx: Route::Default,
                    topics: false,
                },
                move |commands, out| {
                    with_rtt(&config, |core, rtt, catalog| {
                        let up = selected_ups(&catalog.up, config.up, &config.additional_up)?;
                        let down = channel_index(&catalog.down, config.down)?;
                        let _ = c.set(catalog);
                        out.opened();
                        pump_inner(
                            &mut Native {
                                core,
                                rtt,
                                up,
                                next_up: 0,
                                down,
                            },
                            commands,
                            out,
                            false,
                        )
                    })
                },
            );
            (session, cache)
        };
        let events = session.take_events().unwrap();
        session.open().unwrap();
        // Do not panic before the cleanup path; a failed benchmark must attempt normal.
        let mut raw: [Vec<u8>; 3] = Default::default();
        let mut fixture_confirmed = false;
        let mut rate_info = RateInfo::default();
        let result = (|| -> std::result::Result<(), String> {
            fixture_collect(&events, &mut raw, Duration::from_secs(20), Some("TICK"))?;
            let c = cache.get().ok_or("no native channel catalog")?;
            if c.address != expected_address {
                return Err(format!(
                    "resolved {:#x}, expected {expected_address:#x}",
                    c.address
                ));
            }
            eprintln!("RTT control block verified at {:#x}", c.address);
            let matches =
                |channels: &[ChannelInfo], expected: &[(&str, usize)]| {
                    channels.len() == expected.len()
                        && channels.iter().zip(expected).enumerate().all(
                            |(i, (ch, (name, size)))| {
                                ch.number == i
                                    && ch.name.as_deref() == Some(*name)
                                    && ch.capacity == *size
                            },
                        )
                };
            if !matches(
                &c.up,
                &[("Terminal", 4096), ("wave_csv", 8192), ("binary", 8192)],
            ) || !matches(&c.down, &[("Terminal", 256), ("binary_echo", 512)])
                || fixture_status(&raw[0], "TICK").is_none()
            {
                return Err(
                    "unexpected fixture channel layout or heartbeat; refusing to send".into(),
                );
            }
            fixture_confirmed = true;
            session
                .send(SendRequest::bytes(b"ping\n".to_vec()))
                .map_err(|e| e.to_string())?;
            fixture_collect(&events, &mut raw, Duration::from_secs(5), Some("PONG"))?;
            eprintln!("verified RTT PONG");
            rate_info = c.rate.clone();
            session
                .send(SendRequest::bytes(b"normal\nstats\n".to_vec()))
                .map_err(|e| e.to_string())?;
            fixture_collect(&events, &mut raw, Duration::from_secs(5), Some("NORMAL"))?;
            // Exclude the initial drain, including rings filled while disconnected.
            raw = Default::default();
            session
                .send(SendRequest::bytes(b"fast\n".to_vec()))
                .map_err(|e| e.to_string())?;
            fixture_collect(&events, &mut raw, Duration::from_secs(5), Some("FAST"))?;
            fixture_collect(&events, &mut raw, Duration::from_secs(seconds), None)
        })();
        // On failure restore normal only after verifying the known fixture.
        // Never send cleanup bytes to an unrecognized target.
        let cleanup = if fixture_confirmed {
            session
                .send(SendRequest::bytes(b"normal\nstats\n".to_vec()))
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    fixture_collect(&events, &mut raw, Duration::from_secs(5), Some("NORMAL"))
                })
                .and_then(|_| fixture_collect(&events, &mut raw, Duration::from_secs(1), None))
        } else {
            Ok(())
        };
        let _ = session.close();
        let close_deadline = Instant::now() + Duration::from_secs(5);
        let mut closed = false;
        while Instant::now() < close_deadline {
            if let Ok(Event::Closed { .. }) = events.recv_timeout(Duration::from_millis(100)) {
                closed = true;
                break;
            }
        }
        for (i, bytes) in raw.iter().enumerate() {
            std::fs::write(output.join(format!("up{i}.bin")), bytes).unwrap();
        }
        result.expect("fixture benchmark");
        cleanup.expect("restore normal mode");
        assert!(closed, "transport did not close");
        let first = fixture_status(&raw[0], "FAST").unwrap();
        let last = fixture_status(&raw[0], "NORMAL").unwrap();
        let duration = last.ms.wrapping_sub(first.ms);
        let in_window = |ms: u32| ms.wrapping_sub(first.ms) < duration;
        let wave = wave_records(&raw[1])
            .into_iter()
            .filter(|r| in_window(r.1))
            .collect::<Vec<_>>();
        let binary = binary_records(&raw[2])
            .into_iter()
            .filter(|r| in_window(r.1))
            .collect::<Vec<_>>();
        let delta = |i: usize, j: usize| {
            let a = first.counters[i];
            let b = last.counters[i];
            if j == 0 {
                b.0.wrapping_sub(a.0)
            } else {
                b.1.wrapping_sub(a.1)
            }
        };
        let accepted = [delta(1, 0), delta(2, 0)];
        let dropped = [delta(0, 1), delta(1, 1), delta(2, 1)];
        let gaps = [sequence_gaps(&wave), sequence_gaps(&binary)];
        let count = [wave.len(), binary.len()];
        let missed = last.missed.wrapping_sub(first.missed);
        let report=format!("mode={mode} requested_khz={speed} actual_khz={} maximum_khz={:?} target_duration_ms={duration} accepted={accepted:?} observed={count:?} firmware_drops={dropped:?} internal_sequence_gaps={gaps:?} scheduler_skips={missed}
",rate_info.actual_khz,rate_info.maximum_khz);
        std::fs::write(output.join("report.txt"), &report).unwrap();
        println!("{report}");
        assert!(
            duration >= seconds as u32 * 1000 - 200,
            "insufficient measurement window"
        );
        assert!(count.iter().all(|n| *n > 0), "no measured frames");
        if adaptive && (speed == 0 || speed == 1000 || speed == 2000 || speed == 4000) {
            if speed == 0 {
                assert_eq!(
                    rate_info.maximum_khz,
                    Some(2000),
                    "known PCA10156 J-Link acceptance fixture"
                );
                assert_eq!(
                    rate_info.actual_khz, 1000,
                    "expected half-rate on known fixture"
                );
            }
            assert_eq!(
                dropped, [0; 3],
                "firmware refused writes during measured window"
            );
            assert_eq!(gaps, [0; 2], "host sequence gaps");
            assert_eq!(missed, 0, "firmware scheduler skips");
            // Frames emitted in the same millisecond as mode transitions may
            // straddle the observation boundary. Internal gaps remain exact.
            assert!(
                count
                    .iter()
                    .zip(accepted)
                    .all(|(actual, expected)| actual.abs_diff(expected as usize) <= 2),
                "host accepted count mismatch"
            );
        }
    }

    #[test]
    fn jlink_auto_discovery_is_bounded_and_selects_half_the_known_ob_rate() {
        let mut attempts = Vec::new();
        let maximum = detect_jlink_max(|rate| {
            attempts.push(rate);
            if rate <= 2000 {
                Ok(rate)
            } else {
                Err(SpeedTrial::Unsupported(rate))
            }
        })
        .unwrap();
        assert_eq!(maximum, 2000);
        assert!(attempts.len() <= 16, "{attempts:?}");
        assert_eq!(preferred_auto_rate(maximum), 1000);
        let mut attempts = 0usize;
        let maximum = detect_jlink_max(|rate| {
            attempts += 1;
            Ok(rate)
        })
        .unwrap();
        assert_eq!(maximum, MAX_SPEED_KHZ);
        assert!(attempts <= 16);
        assert_eq!(preferred_auto_rate(maximum), 4000);
        assert_eq!(preferred_auto_rate(100), 50);
        assert_eq!(preferred_auto_rate(1), 1);
        assert!(detect_jlink_max(|rate| Err(SpeedTrial::Unsupported(rate))).is_err());
    }

    #[test]
    fn discovery_only_retries_unsupported_not_io_or_misreported_rates() {
        let mut attempts = 0;
        assert!(
            detect_jlink_max(|_| {
                attempts += 1;
                Err(SpeedTrial::Fatal(open_error("USB permission denied")))
            })
            .is_err()
        );
        assert_eq!(attempts, 1);
        let mut attempts = 0;
        assert!(
            detect_jlink_max(|requested| {
                attempts += 1;
                Ok(requested - 1)
            })
            .is_err()
        );
        assert_eq!(attempts, 1);
    }

    #[test]
    fn automatic_metadata_validation_only_retries_recoverable_reads() {
        let mut attempted = Vec::new();
        let chosen = stable_auto_rate(2000, |rate| {
            attempted.push(rate);
            if rate == 1000 {
                Err(MetadataFailure::Retry(open_error("read timeout")))
            } else {
                Ok("consistent metadata")
            }
        })
        .unwrap();
        assert_eq!(attempted, [1000, 500]);
        assert_eq!(chosen, (500, "consistent metadata"));
        let mut attempted = Vec::new();
        assert!(
            stable_auto_rate(2000, |rate| {
                attempted.push(rate);
                Err::<(), _>(MetadataFailure::Fatal(invalid("control block not found")))
            })
            .is_err()
        );
        assert_eq!(attempted, [1000]);
        let mut attempted = Vec::new();
        assert!(
            stable_auto_rate(2000, |rate| {
                attempted.push(rate);
                Err::<(), _>(MetadataFailure::Retry(open_error("timeout")))
            })
            .is_err()
        );
        assert_eq!(attempted, [1000, 500, 250, 125, 100, 50, 25, 10, 5, 2, 1]);
        assert!(matches!(
            metadata_error(0x20000000, probe_rs::rtt::Error::ControlBlockNotFound),
            MetadataFailure::Fatal(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::ControlBlockCorrupted("bad".into())
            ),
            MetadataFailure::Fatal(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::Probe(probe_rs::Error::MissingPermissions("read".into()))
            ),
            MetadataFailure::Fatal(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::Probe(probe_rs::Error::Timeout)
            ),
            MetadataFailure::Retry(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::Probe(probe_rs::Error::Arm(ArmError::Dap(
                    DapError::IncorrectParity
                )))
            ),
            MetadataFailure::Retry(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::MemoryRead("timeout".into())
            ),
            MetadataFailure::Retry(_)
        ));
        assert!(matches!(
            metadata_error(
                0x20000000,
                probe_rs::rtt::Error::Probe(probe_rs::Error::Probe(DebugProbeError::Usb(
                    std::io::Error::from(std::io::ErrorKind::PermissionDenied)
                )))
            ),
            MetadataFailure::Fatal(_)
        ));
    }

    #[test]
    fn manual_rate_never_falls_back_and_other_auto_is_conservative() {
        let mut rates = Vec::new();
        assert!(
            manual_rate(4000, |rate| {
                rates.push(rate);
                Err(SpeedTrial::Unsupported(rate))
            })
            .is_err()
        );
        assert_eq!(rates, [4000]);
        assert!(manual_rate(4000, |_| Ok(2000)).is_err());
        assert_eq!(manual_rate(1000, Ok).unwrap(), 1000);
        assert_eq!(manual_rate(1, Ok).unwrap(), 1);
        let mut rates = Vec::new();
        assert_eq!(
            other_auto_rate(|rate| {
                rates.push(rate);
                if rate > 400 {
                    Err(SpeedTrial::Unsupported(rate))
                } else {
                    Ok(rate)
                }
            })
            .unwrap(),
            400
        );
        assert_eq!(rates, [1000, 400]);
        assert_eq!(other_auto_rate(|_| Ok(500)).unwrap(), 500);
        let mut rates = Vec::new();
        assert!(
            other_auto_rate(|rate| {
                rates.push(rate);
                Err(SpeedTrial::Fatal(open_error("probe disconnected")))
            })
            .is_err()
        );
        assert_eq!(rates, [1000]);
    }

    #[test]
    fn auto_reaches_one_khz_only_on_explicitly_unsupported_or_recoverable() {
        let mut rates = Vec::new();
        assert_eq!(
            other_auto_rate(|rate| {
                rates.push(rate);
                if rate == 1 {
                    Ok(rate)
                } else {
                    Err(SpeedTrial::Unsupported(rate))
                }
            })
            .unwrap(),
            1
        );
        assert_eq!(rates, [1000, 400, 200, 100, 50, 25, 10, 5, 2, 1]);
        assert_eq!(
            detect_jlink_max(|rate| if rate == 1 {
                Ok(rate)
            } else {
                Err(SpeedTrial::Unsupported(rate))
            })
            .unwrap(),
            1
        );
    }

    #[test]
    fn automatic_rate_is_the_default_not_an_unsupported_fixed_clock() {
        assert_eq!(DEFAULT_SPEED_KHZ, 0, "zero is the automatic-rate sentinel");
    }

    #[test]
    fn explicit_address_requires_alignment_and_header_space() {
        assert_eq!(address(&Location::Address(0x20000000)).unwrap(), 0x20000000);
        for addr in [0, 1, u64::MAX - 3] {
            assert!(address(&Location::Address(addr)).is_err());
        }
    }
}
