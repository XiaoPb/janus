//! Installed-only reviewed J-Link compatibility fallback policy.
//! No vendor library, probe, driver or process is opened here. Its caller must
//! obtain observations from the exact native attempt, not from UI/RPC inputs.
#![allow(dead_code)]

use janus_core::diagnostic::{
    Domain, DriverDiagnostic, DriverStatus, Incident, Operation, ProbeKind, Reason, Severity,
};
use std::io::ErrorKind;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub vendor: u16,
    pub product: u16,
    pub serial: String,
    pub interface: Option<u8>,
    pub kind: ProbeKind,
}
impl Identity {
    fn exact_jlink(&self) -> bool {
        self.vendor == 0x1366
            && self.product != 0
            && self.kind == ProbeKind::JLink
            && !self.serial.is_empty()
            && self.serial.len() <= 16
            && self.serial.bytes().all(|b| b.is_ascii_digit())
            && self.serial.parse::<u32>().is_ok_and(|n| n != 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaimRelease {
    Confirmed,
    NotReleased,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalPermission {
    Denied,
    ExplicitLocalSelection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(test)]
pub(super) enum Architecture {
    WindowsX64,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
pub(super) struct LibraryIdentity {
    pub architecture: Architecture,
    pub version: u32,
    pub sha256: [u8; 32],
    pub signer_sha256: [u8; 32],
}

/// The exact selected driver's service name must come from a fresh, unique
/// PnP node observation. Incompatible alone also includes unrelated drivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VendorService {
    RecognizedSegger,
    Unknown,
}

pub(super) struct DriverObservation<'a> {
    pub identity: &'a Identity,
    pub diagnostic: DriverDiagnostic,
    pub service: &'a str,
    pub vendor: VendorService,
}

#[cfg(test)]
pub(super) struct Attempt<'a> {
    pub original: &'a Identity,
    pub incident: &'a Incident,
    pub released: ClaimRelease,
    pub revalidated: DriverObservation<'a>,
    pub permission: LocalPermission,
    pub installed: LibraryIdentity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Denied {
    WrongFailure,
    AmbiguousIdentity,
    DriverNotVerified,
    ClaimNotReleased,
    PermissionNotGranted,
    ProfileNotApproved,
}

#[cfg(test)]
pub(super) struct ApprovedProfile {
    id: u32,
    library: LibraryIdentity,
    driver_service: &'static str,
    // Recorded, independently reviewed evidence, never client flags.
    distribution_reference: &'static str,
    abi_reference: &'static str,
    pre_open_reference: &'static str,
    attach_reference: &'static str,
    close_reference: &'static str,
    // Approved installed dependencies must be resolvable from System32 only.
    dependency_reference: &'static str,
    file_version: [u16; 4],
}
#[cfg(test)]
impl ApprovedProfile {
    fn matches(&self, library: LibraryIdentity, service: &str) -> bool {
        self.library.architecture == library.architecture
            && self.library.version == library.version
            && self.library.signer_sha256 == library.signer_sha256
            && library.sha256 != [0; 32]
            && library.architecture == Architecture::WindowsX64
            && service.eq_ignore_ascii_case(self.driver_service)
            && !self.driver_service.is_empty()
            && !self.distribution_reference.is_empty()
            && !self.abi_reference.is_empty()
            && !self.pre_open_reference.is_empty()
            && !self.attach_reference.is_empty()
            && !self.close_reference.is_empty()
            && !self.dependency_reference.is_empty()
            && self.id != 0
    }
}

// Historical exact V9.80 fixture evidence, retained for tests only; actual
// Windows discovery now verifies the protected official signed runtime rather
// than screening on a static version list.
// Never populate from preferences, environment, arbitrary paths or API input.
// Known software ABI, not probe model. Only user-installed native library;
// no SEGGER SDK or binary is distributed. Local V9.80 evaluation supports the
// reference sequence; older probe models remain hardware-qualification pending.
#[cfg(test)]
static APPROVED: &[ApprovedProfile] = &[ApprovedProfile {
    id: 98000,
    library: LibraryIdentity {
        architecture: Architecture::WindowsX64,
        version: 98000,
        sha256: [0; 32],
        signer_sha256: [
            0x26, 0x7b, 0x45, 0xbe, 0x3c, 0xcb, 0xaf, 0x1c, 0xa9, 0xf4, 0xd2, 0x49, 0x9c, 0xbb,
            0x65, 0xf6, 0xc5, 0x8c, 0xf5, 0xd7, 0x05, 0x03, 0xe1, 0xae, 0xaa, 0x22, 0x9e, 0x83,
            0xea, 0x30, 0x6e, 0x01,
        ],
    },
    driver_service: "jlink",
    distribution_reference: "independent installed-only implementation; no vendor components packaged; local original/OEM evaluation per installed EULA; no official endorsement",
    abi_reference: "SEGGER J-Run public sample, J-Link Command Strings, cross-checked public wrappers; actual V9.80 local RTT evaluation and isolated process acceptance required",
    pre_open_reference: "V9.80 guarded DisableAutoUpdateFW and no-stop/no-restart sequence before and after Open; matching embedded firmware verified after Open",
    attach_reference: "non-reset attach safety commands and known running target verified V9.80",
    close_reference: "RTT STOP and Close; exact process acknowledgement and post-close status required",
    dependency_reference: "System32-only load policy; no unsigned companion search",
    file_version: [9, 80, 0, 0],
}];

#[cfg(test)]
pub(super) fn profiles() -> &'static [ApprovedProfile] {
    APPROVED
}
#[cfg(test)]
pub(super) fn profile_by_id(id: u32) -> Option<&'static ApprovedProfile> {
    let mut items = APPROVED.iter().filter(|p| {
        p.id == id
            && p.matches(
                LibraryIdentity {
                    sha256: [1; 32],
                    ..p.library
                },
                p.driver_service,
            )
    });
    let first = items.next()?;
    if items.next().is_some() {
        None
    } else {
        Some(first)
    }
}
#[cfg(test)]
impl ApprovedProfile {
    pub(super) fn id(&self) -> u32 {
        self.id
    }
    pub(super) fn library(&self) -> LibraryIdentity {
        self.library
    }
    pub(super) fn driver_service(&self) -> &'static str {
        self.driver_service
    }
    pub(super) fn file_version(&self) -> [u16; 4] {
        self.file_version
    }
    pub(super) fn certificate(&self) -> String {
        self.library
            .signer_sha256
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect()
    }
}

/// Opaque decision, not a hardware reservation. The future caller must consume
/// it once with an exclusive same-probe claim and recheck library identity at
/// load time. A failed or ambiguous acquisition must not retry or fall back.
#[cfg(test)]
pub(super) struct Admission<'a> {
    profile: &'a ApprovedProfile,
}
#[cfg(test)]
impl Admission<'_> {
    pub(super) fn profile_id(&self) -> u32 {
        self.profile.id
    }
}

fn healthy_incompatible(d: DriverDiagnostic) -> bool {
    d.status == DriverStatus::Incompatible
        && d.problem == Some(0)
        && d.node_status.is_some_and(|s| s & 8 != 0 && s & 1024 == 0)
}

pub(super) fn initial_failure_eligible(incident: &Incident) -> bool {
    if incident.domain != Domain::Rtt
        || incident.operation != Operation::ProbeOpen
        || incident.reason != Reason::DriverIncompatible
        || incident.severity != Severity::Error
        || incident.probe != Some(ProbeKind::JLink)
        || !incident.driver.is_some_and(healthy_incompatible)
    {
        return false;
    }
    // probe_incident currently maps nested USB errors to UsbCommunication
    // regardless of their underlying OS kind. Do not reinterpret a permission,
    // busy, missing, timeout or other explicit cause as a driver mismatch.
    // Only generic typed USB I/O errors without a conflicting numeric OS code
    // can be considered; unknown/missing causal metadata remains denied.
    matches!(incident.io_kind, Some(ErrorKind::Other)) && incident.os_code.is_none()
}

#[cfg(test)]
pub(super) fn evaluate(attempt: Attempt<'_>) -> Result<Admission<'static>, Denied> {
    evaluate_registry(attempt, APPROVED)
}

/// Hardware fallback conditions, independent of the prepared installed DLL.
/// Caller retains a protected, publisher-verified candidate, and the worker
/// must independently rediscover and validate the exact identity/digest/version.
pub(super) fn validate_driver(
    original: &Identity,
    incident: &Incident,
    released: ClaimRelease,
    revalidated: &DriverObservation<'_>,
    permission: LocalPermission,
) -> Result<(), Denied> {
    validate_driver_common(original, incident, released, revalidated, permission)?;
    if !revalidated.service.eq_ignore_ascii_case("jlink") {
        return Err(Denied::DriverNotVerified);
    }
    Ok(())
}
fn validate_driver_common(
    original: &Identity,
    incident: &Incident,
    released: ClaimRelease,
    revalidated: &DriverObservation<'_>,
    permission: LocalPermission,
) -> Result<(), Denied> {
    if !initial_failure_eligible(incident) {
        return Err(Denied::WrongFailure);
    }
    if released != ClaimRelease::Confirmed {
        return Err(Denied::ClaimNotReleased);
    }
    if !original.exact_jlink() || original != revalidated.identity {
        return Err(Denied::AmbiguousIdentity);
    }
    if !healthy_incompatible(revalidated.diagnostic)
        || revalidated.service.is_empty()
        || revalidated.vendor != VendorService::RecognizedSegger
    {
        return Err(Denied::DriverNotVerified);
    }
    if permission != LocalPermission::ExplicitLocalSelection {
        return Err(Denied::PermissionNotGranted);
    }
    Ok(())
}
#[cfg(test)]
fn evaluate_registry<'a>(
    attempt: Attempt<'_>,
    approved: &'a [ApprovedProfile],
) -> Result<Admission<'a>, Denied> {
    validate_driver_common(
        attempt.original,
        attempt.incident,
        attempt.released,
        &attempt.revalidated,
        attempt.permission,
    )?;
    let mut matches = approved
        .iter()
        .filter(|p| p.matches(attempt.installed, attempt.revalidated.service));
    let profile = matches.next().ok_or(Denied::ProfileNotApproved)?;
    if matches.next().is_some() {
        return Err(Denied::ProfileNotApproved);
    }
    Ok(Admission { profile })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: LibraryIdentity = LibraryIdentity {
        architecture: Architecture::WindowsX64,
        version: 99999,
        sha256: [0x42; 32],
        signer_sha256: [0x24; 32],
    };
    // Synthetic identity/evidence only. It cannot enter APPROVED.
    static MOCK: ApprovedProfile = ApprovedProfile {
        id: 1,
        library: LIB,
        driver_service: "MockVendorDriver",
        distribution_reference: "fixture-only",
        abi_reference: "fixture-only",
        pre_open_reference: "fixture-only",
        attach_reference: "fixture-only",
        close_reference: "fixture-only",
        dependency_reference: "fixture-only",
        file_version: [99, 99, 0, 0],
    };
    fn identity() -> Identity {
        Identity {
            vendor: 0x1366,
            product: 1,
            serial: "123456789".into(),
            interface: Some(2),
            kind: ProbeKind::JLink,
        }
    }
    fn driver(status: DriverStatus) -> DriverDiagnostic {
        DriverDiagnostic {
            status,
            problem: Some(0),
            node_status: Some(8),
        }
    }
    fn incident() -> Incident {
        Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::DriverIncompatible,
            Severity::Error,
        )
        .with_probe(ProbeKind::JLink)
        .with_driver(driver(DriverStatus::Incompatible))
        .with_io(ErrorKind::Other, None)
    }
    fn attempt<'a>(id: &'a Identity, error: &'a Incident) -> Attempt<'a> {
        Attempt {
            original: id,
            incident: error,
            released: ClaimRelease::Confirmed,
            revalidated: DriverObservation {
                identity: id,
                diagnostic: driver(DriverStatus::Incompatible),
                service: "MockVendorDriver",
                vendor: VendorService::RecognizedSegger,
            },
            permission: LocalPermission::ExplicitLocalSelection,
            installed: LIB,
        }
    }
    fn decision(a: Attempt<'_>) -> Result<u32, Denied> {
        evaluate_registry(a, std::slice::from_ref(&MOCK)).map(|v| v.profile_id())
    }
    #[test]
    fn production_registry_rejects_mock_and_exact_mock_can() {
        let id = identity();
        let error = incident();
        assert_eq!(
            evaluate(attempt(&id, &error)).err(),
            Some(Denied::ProfileNotApproved)
        );
        assert_eq!(decision(attempt(&id, &error)), Ok(1));
    }
    #[test]
    fn only_exact_initial_usb_open_failure_is_eligible() {
        let id = identity();
        let original = incident();
        for reason in [
            Reason::Busy,
            Reason::PermissionDenied,
            Reason::Denied,
            Reason::DriverMissing,
            Reason::UsbCommunication,
            Reason::Unavailable,
            Reason::Unknown,
            Reason::Invalid,
            Reason::Timeout,
            Reason::NotFound,
            Reason::Cancelled,
            Reason::RecoveryRequired,
        ] {
            let error = Incident { reason, ..original };
            assert_eq!(decision(attempt(&id, &error)), Err(Denied::WrongFailure));
        }
        for operation in [
            Operation::Attach,
            Operation::Inspect,
            Operation::Open,
            Operation::Read,
            Operation::Send,
            Operation::Close,
            Operation::Unknown,
        ] {
            let error = Incident {
                operation,
                ..original
            };
            assert_eq!(decision(attempt(&id, &error)), Err(Denied::WrongFailure));
        }
        for error in [
            Incident {
                domain: Domain::RttBridge,
                ..original
            },
            Incident {
                probe: Some(ProbeKind::CmsisDap),
                ..original
            },
            Incident {
                probe: None,
                ..original
            },
            Incident {
                severity: Severity::Warn,
                ..original
            },
            Incident {
                driver: None,
                ..original
            },
            Incident {
                io_kind: None,
                ..original
            },
            Incident {
                io_kind: Some(ErrorKind::PermissionDenied),
                ..original
            },
            Incident {
                io_kind: Some(ErrorKind::WouldBlock),
                ..original
            },
            Incident {
                io_kind: Some(ErrorKind::TimedOut),
                ..original
            },
            Incident {
                os_code: Some(5),
                ..original
            },
            Incident {
                os_code: Some(32),
                ..original
            },
            Incident {
                os_code: Some(33),
                ..original
            },
            Incident {
                os_code: Some(999),
                ..original
            },
        ] {
            assert_eq!(decision(attempt(&id, &error)), Err(Denied::WrongFailure));
        }
    }
    #[test]
    fn original_and_fresh_driver_have_to_be_known_started_healthy_incompatible() {
        let id = identity();
        let original = incident();
        for status in [
            DriverStatus::Missing,
            DriverStatus::Compatible,
            DriverStatus::Busy,
            DriverStatus::Unknown,
            DriverStatus::NotApplicable,
        ] {
            let error = original.with_driver(driver(status));
            assert_eq!(decision(attempt(&id, &error)), Err(Denied::WrongFailure));
            let mut a = attempt(&id, &original);
            a.revalidated.diagnostic = driver(status);
            assert_eq!(decision(a), Err(Denied::DriverNotVerified));
        }
        for d in [
            DriverDiagnostic::new(DriverStatus::Incompatible),
            DriverDiagnostic {
                node_status: Some(0),
                ..driver(DriverStatus::Incompatible)
            },
            DriverDiagnostic {
                problem: Some(28),
                ..driver(DriverStatus::Incompatible)
            },
            DriverDiagnostic {
                node_status: Some(8 | 1024),
                ..driver(DriverStatus::Incompatible)
            },
        ] {
            let error = original.with_driver(d);
            assert_eq!(decision(attempt(&id, &error)), Err(Denied::WrongFailure));
            let mut a = attempt(&id, &original);
            a.revalidated.diagnostic = d;
            assert_eq!(decision(a), Err(Denied::DriverNotVerified));
        }
    }
    #[test]
    fn release_identity_and_permission_require_exact_revalidation() {
        let id = identity();
        let error = incident();
        for released in [ClaimRelease::Unknown, ClaimRelease::NotReleased] {
            let mut a = attempt(&id, &error);
            a.released = released;
            assert_eq!(decision(a), Err(Denied::ClaimNotReleased));
        }
        for changed in [
            Identity {
                serial: "123456788".into(),
                ..id.clone()
            },
            Identity {
                interface: None,
                ..id.clone()
            },
            Identity {
                product: 2,
                ..id.clone()
            },
            Identity {
                vendor: 1,
                ..id.clone()
            },
            Identity {
                kind: ProbeKind::Other,
                ..id.clone()
            },
        ] {
            let mut a = attempt(&id, &error);
            a.revalidated.identity = &changed;
            assert_eq!(decision(a), Err(Denied::AmbiguousIdentity));
        }
        for serial in ["", "0", "not-a-number", "12345678901234567890"] {
            let changed = Identity {
                serial: serial.into(),
                ..id.clone()
            };
            assert_eq!(
                decision(attempt(&changed, &error)),
                Err(Denied::AmbiguousIdentity)
            );
        }
        let mut a = attempt(&id, &error);
        a.permission = LocalPermission::Denied;
        assert_eq!(decision(a), Err(Denied::PermissionNotGranted));
    }
    #[test]
    fn no_unrecognized_driver_or_wrong_installed_profile_can_pass() {
        let id = identity();
        let error = incident();
        for installed in [
            LibraryIdentity {
                version: LIB.version - 1,
                ..LIB
            },
            LibraryIdentity {
                sha256: [0; 32],
                ..LIB
            },
            LibraryIdentity {
                signer_sha256: [0; 32],
                ..LIB
            },
            LibraryIdentity {
                architecture: Architecture::Other,
                ..LIB
            },
        ] {
            let mut a = attempt(&id, &error);
            a.installed = installed;
            assert_eq!(decision(a), Err(Denied::ProfileNotApproved));
        }
        for service in ["WinUSB", "UnrecognizedDriver"] {
            let mut a = attempt(&id, &error);
            a.revalidated.service = service;
            assert_eq!(decision(a), Err(Denied::ProfileNotApproved));
        }
        let mut a = attempt(&id, &error);
        a.revalidated.vendor = VendorService::Unknown;
        assert_eq!(decision(a), Err(Denied::DriverNotVerified));
        let mut a = attempt(&id, &error);
        a.revalidated.service = "";
        assert_eq!(decision(a), Err(Denied::DriverNotVerified));
    }
}
