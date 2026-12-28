//! Owns one approved installed vendor Worker for an explicitly local RTT session.
//! Probe-rs remains the first backend. No heuristic retry after attach or data I/O.
#[cfg(unix)]
use super::rtt_vendor_unix as unix;
use super::*;
use super::{
    rtt_vendor_contract as wire,
    rtt_vendor_process::{CloseEvidence, WorkerProcess},
    rtt_vendor_worker,
};
#[cfg(windows)]
use super::{rtt_vendor_discovery::windows_observation as discovery, rtt_vendor_policy as policy};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{io, process::Command as ProcessCommand};
const OPEN_TIMEOUT: Duration = Duration::from_secs(6);
// macOS performs bounded OS signature checks before any vendor device call.
// Keep the original 6s worker hello timeout and Windows/Linux Open timeout.
const NATIVE_OPEN_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 30 } else { 6 });
const IO_TIMEOUT: Duration = Duration::from_millis(500);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
fn digest(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?
    }
    Some(out)
}
fn err(stage: VendorStage, reason: Reason) -> TransportError {
    let operation = match stage {
        VendorStage::Close => Operation::Close,
        VendorStage::Read => Operation::Read,
        VendorStage::Write => Operation::Write,
        _ => Operation::ProbeOpen,
    };
    TransportError::Diagnosed {
        incident: Incident::new(Domain::Rtt, operation, reason, Severity::Error)
            .with_probe(ProbeKind::JLink),
        message: format!("SEGGER RTT: {} ({})", stage.label(), reason.label()),
    }
}
fn correlate(
    mut error: TransportError,
    id: janus_core::diagnostic::DiagnosticId,
) -> TransportError {
    if let TransportError::Diagnosed { incident, .. } = &mut error {
        incident.id = id;
    }
    error
}
fn call_error(stage: VendorStage, error: io::Error) -> TransportError {
    err(
        stage,
        if error.kind() == io::ErrorKind::TimedOut {
            Reason::Timeout
        } else {
            Reason::WorkerMismatch
        },
    )
}
fn parse_catalog(body: &[u8], config: &Config, addr: u32, rate: u32) -> Result<Catalog> {
    // Wire Frame validated lengths, cardinality, IDs and UTF-8 before this point.
    if body.first() != Some(&0) || body.len() < 3 {
        return Err(err(VendorStage::Catalog, Reason::InvalidResponse));
    }
    let mut rest = &body[3..];
    let mut cat = Catalog {
        address: u64::from(addr),
        rate: RateInfo {
            requested_khz: config.speed_khz,
            actual_khz: rate,
            ..Default::default()
        },
        up: vec![],
        down: vec![],
    };
    for (count, out) in [(body[1], &mut cat.up), (body[2], &mut cat.down)] {
        for _ in 0..count {
            if rest.len() < 6 {
                return Err(err(VendorStage::Catalog, Reason::InvalidResponse));
            }
            let len = usize::from(rest[5]);
            if rest.len() < 6 + len {
                return Err(err(VendorStage::Catalog, Reason::InvalidResponse));
            }
            let name = std::str::from_utf8(&rest[6..6 + len])
                .map_err(|_| err(VendorStage::Catalog, Reason::InvalidResponse))?;
            out.push(ChannelInfo {
                number: usize::from(rest[0]),
                capacity: u32::from_le_bytes(rest[1..5].try_into().unwrap()) as usize,
                name: (!name.is_empty()).then(|| name.to_owned()),
            });
            rest = &rest[6 + len..];
        }
    }
    if !rest.is_empty() {
        return Err(err(VendorStage::Catalog, Reason::InvalidResponse));
    }
    Ok(cat)
}
/// Consume the exact claim once. Confirmed probe release and a clean worker
/// exit are the only conditions to make that identity available again.
fn settle_close_claim(claim: &mut Option<Claim>, evidence: &CloseEvidence) {
    if let Some(claim) = claim.take() {
        if !evidence.release_confirmed() {
            claim.quarantine();
        }
    }
}

struct VendorIo {
    process: WorkerProcess,
    claim: Option<Claim>,
    up: Vec<(u8, Route)>,
    next: usize,
    down: bool,
    id: janus_core::diagnostic::DiagnosticId,
    version: u32,
    closed: bool,
}
impl VendorIo {
    fn report(&self, stage: VendorStage, started: Instant, success: bool) {
        self.report_detail(stage, started, success, 0);
    }
    fn report_detail(&self, stage: VendorStage, started: Instant, success: bool, detail: u32) {
        vendor_report(VendorReport {
            id: self.id,
            stage,
            success,
            elapsed_ms: started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
            version: self.version,
            detail,
            source: None,
        })
    }
    fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let start = Instant::now();
        let evidence = self
            .process
            .close_with_evidence(CLOSE_TIMEOUT, CLOSE_TIMEOUT);
        if let Ok(receipt) = &evidence.receipt {
            self.report(
                VendorStage::Phase(wire::Stage::StopRtt as u8),
                start,
                receipt.stopped,
            );
            self.report(
                VendorStage::Phase(wire::Stage::CloseProbe as u8),
                start,
                receipt.released,
            );
        } else if let Err(error) = &evidence.receipt {
            self.report_detail(
                VendorStage::CloseReceipt,
                start,
                false,
                match error.kind() {
                    io::ErrorKind::TimedOut => 1,
                    io::ErrorKind::InvalidData => 2,
                    io::ErrorKind::BrokenPipe => 3,
                    _ => 4,
                },
            );
        }
        let process_detail = match &evidence.exit {
            Ok(exit) if exit.forced => 1,
            Ok(exit) if !exit.status.success() => 2,
            Ok(exit) if !exit.clean_pipe => 3,
            Err(_) => 4,
            _ => 0,
        };
        self.report_detail(
            VendorStage::WorkerExit,
            start,
            evidence.clean_exit(),
            process_detail,
        );
        self.report(VendorStage::Close, start, evidence.cleanup_confirmed());

        // Release ownership only with the exact typed acknowledgment and a
        // clean, reaped worker. Stop failure still surfaces as an error; never
        // automatically restart sampling or change target state.
        settle_close_claim(&mut self.claim, &evidence);
        if evidence.release_confirmed() {
            if evidence.cleanup_confirmed() {
                return Ok(());
            }
            let mut error = err(VendorStage::Close, Reason::Failed);
            if let TransportError::Diagnosed { message, .. } = &mut error {
                *message = "SEGGER RTT: stop or target-state check failed; probe released. Verify target state before reconnecting.".into();
            }
            return Err(correlate(error, self.id));
        }
        let mut error = err(VendorStage::Close, Reason::RecoveryRequired);
        if let TransportError::Diagnosed { message, .. } = &mut error {
            *message = "SEGGER RTT: probe release not confirmed. Close Janus completely, check probe and target state, then reconnect.".into();
        }
        Err(correlate(error, self.id))
    }
}
impl Drop for VendorIo {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }
    }
}
impl ChannelIo for VendorIo {
    fn can_write(&self) -> bool {
        self.down
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
        for _ in 0..self.up.len().min(4) {
            let (index, route) = &self.up[self.next];
            self.next = (self.next + 1) % self.up.len();
            let cap = buf.len().min(wire::MAX_IO);
            let mut req = vec![*index];
            req.extend((cap as u32).to_le_bytes());
            let response = self
                .process
                .call(wire::Opcode::Read, req, IO_TIMEOUT)
                .map_err(|e| correlate(call_error(VendorStage::Read, e), self.id))?;
            if response.payload.first() != Some(&0) {
                return Err(correlate(err(VendorStage::Read, Reason::Failed), self.id));
            }
            let data = &response.payload[1..];
            buf[..data.len()].copy_from_slice(data);
            if !data.is_empty() {
                return Ok((route.clone(), data.len()));
            }
        }
        Ok((Route::Default, 0))
    }
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        if !self.down {
            return Err(TransportError::Unsupported);
        }
        let n = buf.len().min(wire::MAX_IO);
        let r = self
            .process
            .call(wire::Opcode::Write, buf[..n].to_vec(), IO_TIMEOUT)
            .map_err(|e| correlate(call_error(VendorStage::Write, e), self.id))?;
        if r.payload.first() != Some(&0) {
            return Err(correlate(err(VendorStage::Write, Reason::Failed), self.id));
        }
        Ok(u32::from_le_bytes(r.payload[1..].try_into().unwrap()) as usize)
    }
}
/// Return original error unless exact initial driver failure and approved
/// local installed runtime allow the compatibility backend.
fn open(
    config: &Config,
    original: Option<&TransportError>,
    inspect_only: bool,
    cancelled: impl Fn() -> bool,
) -> Result<(VendorIo, Catalog)> {
    if cancelled() {
        return Err(err(VendorStage::Open, Reason::Cancelled));
    }
    let explicit = original.is_none();
    let rejected = || {
        original
            .cloned()
            .unwrap_or_else(|| err(VendorStage::Open, Reason::Invalid))
    };
    if inspect_only
        || !config.allow_vendor_fallback
        || config.core != 0
        || !config.probe.supports_vendor_native()
        || (explicit && !config.backend.explicit_native(config.allow_vendor_fallback))
        || (!explicit
            && !config
                .backend
                .auto_fallback(cfg!(windows), config.allow_vendor_fallback))
        || !matches!(config.location, Location::Address(_) | Location::Elf(_))
    {
        return Err(rejected());
    }
    let incident = match original {
        Some(TransportError::Diagnosed { incident, .. }) => *incident,
        Some(_) => return Err(rejected()),
        None => Incident::new(
            Domain::Rtt,
            Operation::ProbeOpen,
            Reason::Failed,
            Severity::Warn,
        )
        .with_probe(ProbeKind::JLink),
    };
    #[cfg(windows)]
    if !explicit && !policy::initial_failure_eligible(&incident) {
        return Err(rejected());
    }
    (|| {
        let serial = config.probe.serial.clone().ok_or_else(rejected)?;
        let numeric = serial.parse::<u32>().map_err(|_| rejected())?;
        let addr = u32::try_from(super::address(&config.location).map_err(|_| rejected())?)
            .map_err(|_| rejected())?;
        let rate = if config.speed_khz == 0 {
            1000
        } else {
            config.speed_khz
        };
        // Never try a different probe or cause a second initial attach on an
        // explicit selection. Probe-rs claim was released only for strict fallback.
        let claim = Claim::take(&config.probe)?;
        let start = Instant::now();
        #[cfg(windows)]
        let (candidate, failure_detail, failure_reason) = {
            let identity = policy::Identity {
                vendor: config.probe.vendor,
                product: config.probe.product,
                serial: serial.clone(),
                interface: config.probe.interface,
                kind: ProbeKind::JLink,
            };
            let observed = windows_driver::query_vendor_binding(
                identity.vendor,
                identity.product,
                Some(&identity.serial),
                identity.interface,
            );
            if explicit {
                if observed.is_none()
                    && windows_driver::query(
                        identity.vendor,
                        identity.product,
                        Some(&identity.serial),
                        identity.interface,
                    )
                    .status
                        != DriverStatus::Compatible
                {
                    return Err(rejected());
                }
            } else {
                if observed.is_none() {
                    return Err(rejected());
                }
                vendor_report(VendorReport {
                    id: incident.id,
                    stage: VendorStage::Fallback,
                    success: true,
                    elapsed_ms: 0,
                    version: 0,
                    detail: 0,
                    source: Some(incident),
                });
            }
            if !explicit {
                policy::validate_driver(
                    &identity,
                    &incident,
                    policy::ClaimRelease::Confirmed,
                    &policy::DriverObservation {
                        identity: &identity,
                        diagnostic: observed.expect("validated driver"),
                        service: "jlink",
                        vendor: policy::VendorService::RecognizedSegger,
                    },
                    policy::LocalPermission::ExplicitLocalSelection,
                )
                .map_err(|_| rejected())?;
            }
            let (result, reports) = discovery::prepare_vendor_runtime();
            match result {
                Ok(guard) => {
                    let hash = digest(guard.sha256())
                        .ok_or_else(|| err(VendorStage::Discover, Reason::Integrity))?;
                    let version = guard
                        .runtime_version()
                        .ok_or_else(|| err(VendorStage::Discover, Reason::Mismatch))?;
                    let source = match guard.source() {
                        discovery::DiscoverySource::Standard => 1,
                        discovery::DiscoverySource::RegistryOfficial => 2,
                        discovery::DiscoverySource::RegistryUninstall => 3,
                        discovery::DiscoverySource::RegistryUser => 4,
                    };
                    (
                        Some((Some(version), hash, guard, source)),
                        0,
                        Reason::Unavailable,
                    )
                }
                Err(error) => {
                    use discovery::RejectCause as C;
                    for report in reports {
                        let source = match report.source {
                            discovery::DiscoverySource::Standard => 1,
                            discovery::DiscoverySource::RegistryOfficial => 2,
                            discovery::DiscoverySource::RegistryUninstall => 3,
                            discovery::DiscoverySource::RegistryUser => 4,
                        };
                        vendor_report(VendorReport {
                            id: incident.id,
                            stage: VendorStage::DiscoverCheck(report.rejection.cause as u8, source),
                            success: false,
                            elapsed_ms: start.elapsed().as_millis().min(u128::from(u32::MAX))
                                as u32,
                            version: report.rejection.version,
                            detail: report.rejection.code,
                            source: None,
                        });
                    }
                    let failure = discovery::classify(&error, C::Io);
                    let reason = match failure.cause {
                        C::Missing => Reason::Unavailable,
                        C::Acl => Reason::PermissionDenied,
                        C::Io => Reason::Io,
                        C::Version => Reason::Mismatch,
                        C::Conflict => Reason::Conflict,
                        C::Exports | C::Imports => Reason::Unsupported,
                        _ => Reason::Integrity,
                    };
                    (None, 20 + failure.cause as u32, reason)
                }
            }
        };
        #[cfg(unix)]
        let (candidate, failure_detail, failure_reason) = {
            // Unix never uses the Windows fallback or driver diagnosis. The
            // protected official installed candidate is independently selected
            // by parent and worker; version metadata may be absent only for
            // a physical JLink installation.
            match unix::prepare(None) {
                Ok(guard) => {
                    let hash = digest(guard.sha256())
                        .ok_or_else(|| err(VendorStage::Discover, Reason::Integrity))?;
                    (
                        Some((guard.runtime_version(), hash, guard, 5)),
                        0,
                        Reason::Unavailable,
                    )
                }
                Err(e) => {
                    let (detail, reason) = match e.kind() {
                        io::ErrorKind::NotFound => (10, Reason::Unavailable),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidData => {
                            (11, Reason::Integrity)
                        }
                        io::ErrorKind::TimedOut => (12, Reason::Timeout),
                        _ => (13, Reason::Io),
                    };
                    (None, detail, reason)
                }
            }
        };
        let Some((expected_version, hash, guard, source_detail)) = candidate else {
            vendor_report(VendorReport {
                id: incident.id,
                stage: VendorStage::Discover,
                success: false,
                elapsed_ms: start.elapsed().as_millis() as u32,
                version: 0,
                detail: failure_detail,
                source: None,
            });
            let mut error = err(VendorStage::Discover, failure_reason);
            #[cfg(windows)]
            if let TransportError::Diagnosed { message, .. } = &mut error {
                *message = format!(
                    "SEGGER RTT: discover ({})",
                    discovery_cause(failure_detail.saturating_sub(20) as u8)
                );
            }
            return Err(error);
        };
        vendor_report(VendorReport {
            id: incident.id,
            stage: VendorStage::Discover,
            success: true,
            elapsed_ms: start.elapsed().as_millis() as u32,
            version: expected_version.unwrap_or(0),
            detail: source_detail,
            source: None,
        });
        let request = wire::OpenRequest {
            expected_version,
            expected_digest: hash,
            expected_file: guard.identity_key(),
            explicit,
            vendor: config.probe.vendor,
            product: config.probe.product,
            interface: config.probe.interface,
            usb_serial: serial,
            config: wire::Config {
                serial: numeric,
                device: config.chip.trim().to_owned(),
                speed_khz: rate,
                address: addr,
                up: if inspect_only { None } else { config.up },
                additional_up: if inspect_only {
                    vec![]
                } else {
                    config.additional_up.clone()
                },
                down: if inspect_only { None } else { config.down },
                inspect_only,
            },
        };
        let payload = request
            .encode()
            .map_err(|_| err(VendorStage::Open, Reason::Invalid))?;
        #[cfg(windows)]
        guard
            .revalidate()
            .map_err(|_| err(VendorStage::Discover, Reason::Integrity))?;
        #[cfg(unix)]
        guard
            .verify_mapped_identity(guard.path())
            .map_err(|_| err(VendorStage::Discover, Reason::Integrity))?;
        let mut command = ProcessCommand::new(
            std::env::current_exe().map_err(|_| err(VendorStage::Launch, Reason::Unavailable))?,
        );
        command.arg("--janus-rtt-vendor-worker");
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        #[cfg(unix)]
        command
            .env_clear()
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .current_dir("/");
        let start = Instant::now();
        if cancelled() {
            return Err(err(VendorStage::Open, Reason::Cancelled));
        }
        let mut process = WorkerProcess::spawn(command, rtt_vendor_worker::HELLO, OPEN_TIMEOUT)
            .map_err(|e| call_error(VendorStage::Launch, e))?;
        if cancelled() {
            let _ = process.finish(CLOSE_TIMEOUT);
            return Err(err(VendorStage::Open, Reason::Cancelled));
        }
        let mut io = VendorIo {
            process,
            claim: Some(claim),
            up: vec![],
            next: 0,
            down: !inspect_only && config.down.is_some(),
            id: incident.id,
            version: expected_version.unwrap_or(0),
            closed: false,
        };
        io.report(VendorStage::Launch, start, true);
        if cancelled() {
            io.closed = true;
            let _ = io.process.finish(CLOSE_TIMEOUT);
            io.claim.take();
            return Err(err(VendorStage::Open, Reason::Cancelled));
        }
        let start = Instant::now();
        let reply = io
            .process
            .call(wire::Opcode::Open, payload, NATIVE_OPEN_TIMEOUT)
            .map_err(|e| call_error(VendorStage::Open, e))?;
        if reply.payload.first() != Some(&0) {
            let (mut raw_vendor, mut code, reported_version) =
                wire::decode_open_failure(&reply.payload[1..])
                    .ok_or_else(|| err(VendorStage::Open, Reason::InvalidResponse))?;
            let verified_version = reported_version.filter(|actual| {
                let same = expected_version.is_none_or(|expected| expected == *actual);
                #[cfg(unix)]
                let same = same && unix::valid_runtime_version(*actual);
                same
            });
            let receipt_mismatch = reported_version.is_some() && verified_version.is_none();
            if receipt_mismatch {
                raw_vendor = false;
                code = -3005;
            }
            // Only actual verified versions travel in V5 failure receipts.
            // No metadata hint or unknown sentinel is presented as a measured version.
            io.version = verified_version.unwrap_or(0);
            io.report_detail(
                if raw_vendor {
                    VendorStage::Catalog
                } else {
                    VendorStage::Open
                },
                start,
                false,
                code as u32,
            );
            if !raw_vendor && (-2016..=-2000).contains(&code) {
                io.report_detail(
                    VendorStage::Phase((-2000 - code) as u8),
                    start,
                    false,
                    code as u32,
                );
            }
            let terminal = io.process.finish(CLOSE_TIMEOUT);
            io.closed = true;
            if !receipt_mismatch
                && (raw_vendor || code != -1005)
                && terminal.is_ok_and(|e| e.status.success() && !e.forced && e.clean_pipe)
            {
                io.claim.take();
            } else if let Some(claim) = io.claim.take() {
                claim.quarantine();
            }
            let (stage, reason, label) = if raw_vendor {
                (VendorStage::Catalog, Reason::Failed, "catalog_failed")
            } else {
                match code {
                    -3001 => (
                        VendorStage::Discover,
                        Reason::Integrity,
                        "installed_dll_changed",
                    ),
                    -3002 => (VendorStage::Open, Reason::Unavailable, "dll_load_failed"),
                    -3003 => (
                        VendorStage::Open,
                        Reason::Unsupported,
                        "required_api_missing",
                    ),
                    -3004 => (VendorStage::Open, Reason::Integrity, "api_mapping_mismatch"),
                    -3005 => (
                        VendorStage::Open,
                        Reason::Mismatch,
                        "dll_runtime_version_mismatch",
                    ),
                    n if (-2016..=-2000).contains(&n) => {
                        let stage = VendorStage::Phase((-2000 - n) as u8);
                        (stage, Reason::Failed, stage.label())
                    }
                    _ => (VendorStage::Open, Reason::Failed, "open_failed"),
                }
            };
            let mut error = err(stage, reason);
            if let TransportError::Diagnosed { message, .. } = &mut error {
                *message = format!("SEGGER RTT: {label} ({}, code {code})", reason.label());
            }
            return Err(error);
        }
        let (actual_version, trace) = wire::decode_open_receipt(&reply.payload[1..])
            .ok_or_else(|| err(VendorStage::Open, Reason::InvalidResponse))?;
        if expected_version.is_some_and(|expected| expected != actual_version) {
            return Err(err(VendorStage::Open, Reason::Mismatch));
        }
        #[cfg(unix)]
        if !unix::valid_runtime_version(actual_version) {
            return Err(err(VendorStage::Open, Reason::InvalidResponse));
        }
        io.version = actual_version;
        io.report(VendorStage::Open, start, true);
        if cancelled() {
            io.close()?;
            return Err(err(VendorStage::Open, Reason::Cancelled));
        }
        for (stage, elapsed_ms) in trace {
            vendor_report(VendorReport {
                id: incident.id,
                stage: VendorStage::Phase(stage),
                success: true,
                elapsed_ms,
                version: actual_version,
                detail: 0,
                source: None,
            });
        }
        vendor_report(VendorReport {
            id: incident.id,
            stage: VendorStage::Address,
            success: true,
            elapsed_ms: 0,
            version: actual_version,
            detail: addr,
            source: None,
        });
        let start = Instant::now();
        let response = io
            .process
            .call(wire::Opcode::Catalog, vec![], CLOSE_TIMEOUT)
            .map_err(|e| call_error(VendorStage::Catalog, e))?;
        let catalog = parse_catalog(&response.payload, config, addr, rate)?;
        if !inspect_only {
            io.up = selected_ups(&catalog.up, config.up, &config.additional_up)?
                .into_iter()
                .map(|(i, r)| (catalog.up[i].number as u8, r))
                .collect();
            channel_index(&catalog.down, config.down)?;
        }
        io.report(VendorStage::Catalog, start, true);
        vendor_report(VendorReport {
            id: incident.id,
            stage: VendorStage::Channels,
            success: true,
            elapsed_ms: 0,
            version: actual_version,
            detail: (catalog.up.len() as u32) << 16 | catalog.down.len() as u32,
            source: None,
        });
        // Child has independently reopened and pinned matching file by digest.
        drop(guard);
        Ok((io, catalog))
    })()
    .map_err(|e| correlate(e, incident.id))
}
pub(super) fn run(
    config: &Config,
    original: Option<&TransportError>,
    cache: &OnceLock<Catalog>,
    commands: flume::Receiver<Command>,
    out: Output,
) -> Result<()> {
    let (mut device, catalog) = match open(config, original, false, || out.is_closing()) {
        Ok(pair) => pair,
        Err(e)
            if out.is_closing()
                && matches!(&e,TransportError::Diagnosed{incident,..} if incident.reason==Reason::Cancelled) =>
        {
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if out.is_closing() {
        return device.close();
    }
    let _ = cache.set(catalog);
    out.opened();
    let result = pump(&mut device, commands, out);
    let close = device.close();
    match close {
        Err(e) => Err(e),
        Ok(()) => result,
    }
}

#[cfg(test)]
mod close_tests {
    use super::super::rtt_vendor_process::ProcessExit;
    use super::*;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    use std::process::ExitStatus;

    #[test]
    fn only_confirmed_release_and_clean_exit_retire_exact_claim() {
        for (idx, stopped, released, forced, failed, clean_pipe) in [
            (0, true, true, false, false, true),
            (1, false, true, false, false, true),
            (2, true, false, false, false, true),
            (3, false, true, true, false, true),
            (4, false, true, false, true, true),
            (5, true, true, false, false, false),
        ] {
            let probe = ProbeId {
                vendor: 0x1366,
                product: 1,
                serial: Some(format!("synthetic-host-close-{idx}")),
                interface: Some(1),
                kind: "J-Link".into(),
            };
            let mut claim = Some(Claim::take(&probe).unwrap());
            assert!(matches!(
                Claim::take(&probe),
                Err(TransportError::AlreadyOpen)
            ));
            let evidence = CloseEvidence {
                receipt: Ok(wire::CloseReceipt { stopped, released }),
                exit: Ok(ProcessExit {
                    status: ExitStatus::from_raw(if failed { 256 } else { 0 }),
                    forced,
                    clean_pipe,
                }),
            };
            settle_close_claim(&mut claim, &evidence);
            assert!(claim.is_none());
            match Claim::take(&probe) {
                Ok(next) => {
                    assert!(idx < 2);
                    drop(next);
                }
                Err(TransportError::Diagnosed { incident, .. }) => {
                    assert!(idx >= 2 && incident.reason == Reason::RecoveryRequired);
                }
                _ => panic!("unexpected close claim state"),
            }
            OPEN.lock().remove(&probe); // exact synthetic key only
        }
    }
}
