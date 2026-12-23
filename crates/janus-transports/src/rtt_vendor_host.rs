//! Owns one approved installed vendor Worker for an explicitly local RTT session.
//! Probe-rs remains the first backend. No heuristic retry after attach or data I/O.
use super::*;
use super::{
    rtt_vendor_contract as wire, rtt_vendor_discovery::windows_observation as discovery,
    rtt_vendor_policy as policy, rtt_vendor_process::WorkerProcess, rtt_vendor_worker,
};
use std::{io, os::windows::process::CommandExt, process::Command as ProcessCommand};
const OPEN_TIMEOUT: Duration = Duration::from_secs(6);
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
struct VendorIo {
    process: WorkerProcess,
    claim: Option<Claim>,
    up: Vec<(u8, Route)>,
    next: usize,
    down: bool,
    id: janus_core::diagnostic::DiagnosticId,
    closed: bool,
}
impl VendorIo {
    fn report(&self, stage: VendorStage, started: Instant, success: bool) {
        vendor_report(VendorReport {
            id: self.id,
            stage,
            success,
            elapsed_ms: started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
            version: 98000,
            detail: 0,
            source: None,
        })
    }
    fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let start = Instant::now();
        let result = self.process.close(CLOSE_TIMEOUT, CLOSE_TIMEOUT);
        self.report(VendorStage::Close, start, result.is_ok());
        if result.is_err() {
            if let Some(claim) = self.claim.take() {
                claim.quarantine();
            }
            return Err(err(VendorStage::Close, Reason::RecoveryRequired));
        }
        self.claim.take();
        Ok(())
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
                .map_err(|e| call_error(VendorStage::Read, e))?;
            if response.payload.first() != Some(&0) {
                return Err(err(VendorStage::Read, Reason::Failed));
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
            .map_err(|e| call_error(VendorStage::Write, e))?;
        if r.payload.first() != Some(&0) {
            return Err(err(VendorStage::Write, Reason::Failed));
        }
        Ok(u32::from_le_bytes(r.payload[1..].try_into().unwrap()) as usize)
    }
}
/// Return original error unless exact initial driver failure and approved
/// local installed runtime allow the compatibility backend.
fn open(
    config: &Config,
    original: &TransportError,
    inspect_only: bool,
    cancelled: impl Fn() -> bool,
) -> Result<(VendorIo, Catalog)> {
    if cancelled() {
        return Err(err(VendorStage::Open, Reason::Cancelled));
    }
    let TransportError::Diagnosed { incident, .. } = original else {
        return Err(original.clone());
    };
    if !config.allow_vendor_fallback
        || config.core != 0
        || config.probe.kind != "J-Link"
        || config.probe.vendor != 0x1366
    {
        return Err(original.clone());
    }
    let serial = config
        .probe
        .serial
        .clone()
        .ok_or_else(|| original.clone())?;
    let numeric = serial.parse::<u32>().map_err(|_| original.clone())?;
    let addr = u32::try_from(super::address(&config.location).map_err(|_| original.clone())?)
        .map_err(|_| original.clone())?;
    let rate = if config.speed_khz == 0 {
        1000
    } else {
        config.speed_khz
    };
    let identity = policy::Identity {
        vendor: config.probe.vendor,
        product: config.probe.product,
        serial: serial.clone(),
        interface: config.probe.interface,
        kind: ProbeKind::JLink,
    };
    let claim = Claim::take(&config.probe).map_err(|_| original.clone())?; // old Claim already released by with_rtt error; reacquire exact now.
    let observed = windows_driver::query_vendor_binding(
        identity.vendor,
        identity.product,
        Some(&identity.serial),
        identity.interface,
    )
    .ok_or_else(|| original.clone())?;
    if !policy::initial_failure_eligible(incident) {
        return Err(original.clone());
    }
    let start = Instant::now();
    vendor_report(VendorReport {
        id: incident.id,
        stage: VendorStage::Fallback,
        success: true,
        elapsed_ms: 0,
        version: 0,
        detail: 0,
        source: Some(*incident),
    });
    let mut candidate = None;
    for profile in policy::profiles() {
        if let Ok(guard) =
            discovery::prepare_vendor_profile(profile.file_version(), &profile.certificate())
        {
            let Some(hash) = digest(guard.sha256()) else {
                continue;
            };
            let installed = policy::LibraryIdentity {
                sha256: hash,
                ..profile.library()
            };
            if let Ok(admitted) = policy::evaluate(policy::Attempt {
                original: &identity,
                incident,
                released: policy::ClaimRelease::Confirmed,
                revalidated: policy::DriverObservation {
                    identity: &identity,
                    diagnostic: observed,
                    service: "jlink",
                    vendor: policy::VendorService::RecognizedSegger,
                },
                permission: policy::LocalPermission::ExplicitLocalSelection,
                installed,
            }) {
                if candidate.is_some() {
                    return Err(err(VendorStage::Discover, Reason::Conflict));
                }
                candidate = Some((admitted.profile_id(), hash, guard));
            }
        }
    }
    let Some((profile_id, hash, guard)) = candidate else {
        vendor_report(VendorReport {
            id: incident.id,
            stage: VendorStage::Discover,
            success: false,
            elapsed_ms: start.elapsed().as_millis() as u32,
            version: 0,
            detail: 0,
            source: None,
        });
        return Err(err(VendorStage::Discover, Reason::Unavailable));
    };
    vendor_report(VendorReport {
        id: incident.id,
        stage: VendorStage::Discover,
        success: true,
        elapsed_ms: start.elapsed().as_millis() as u32,
        version: profile_id,
        detail: match guard.source() {
            discovery::DiscoverySource::Standard => 1,
            discovery::DiscoverySource::RegistryOfficial => 2,
            discovery::DiscoverySource::RegistryUninstall => 3,
            discovery::DiscoverySource::RegistryUser => 4,
        },
        source: None,
    });
    let request = wire::OpenRequest {
        profile_id,
        expected_digest: hash,
        expected_file: guard.identity_key(),
        vendor: identity.vendor,
        product: identity.product,
        interface: identity.interface,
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
    guard
        .revalidate()
        .map_err(|_| err(VendorStage::Discover, Reason::Integrity))?;
    let mut command = ProcessCommand::new(
        std::env::current_exe().map_err(|_| err(VendorStage::Launch, Reason::Unavailable))?,
    );
    command
        .arg("--janus-rtt-vendor-worker")
        .creation_flags(0x08000000);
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
        .call(wire::Opcode::Open, payload, OPEN_TIMEOUT)
        .map_err(|e| call_error(VendorStage::Open, e))?;
    io.report(VendorStage::Open, start, reply.payload.first() == Some(&0));
    if reply.payload.first() != Some(&0) {
        let code = i32::from_le_bytes(reply.payload[1..].try_into().unwrap());
        if (-2016..=-2000).contains(&code) {
            io.report(VendorStage::Phase((-2000 - code) as u8), start, false);
        }
        let terminal = io.process.finish(CLOSE_TIMEOUT);
        io.closed = true;
        if code != -1005 && terminal.is_ok_and(|e| e.status.success() && !e.forced && e.clean_pipe)
        {
            io.claim.take();
        } else if let Some(claim) = io.claim.take() {
            claim.quarantine();
        }
        return Err(err(VendorStage::Open, Reason::Failed));
    }
    if cancelled() {
        io.close()?;
        return Err(err(VendorStage::Open, Reason::Cancelled));
    }
    let trace = wire::decode_stage_trace(&reply.payload[1..])
        .ok_or_else(|| err(VendorStage::Open, Reason::InvalidResponse))?;
    for (stage, elapsed_ms) in trace {
        vendor_report(VendorReport {
            id: incident.id,
            stage: VendorStage::Phase(stage),
            success: true,
            elapsed_ms,
            version: profile_id,
            detail: 0,
            source: None,
        });
    }
    vendor_report(VendorReport {
        id: incident.id,
        stage: VendorStage::Address,
        success: true,
        elapsed_ms: 0,
        version: profile_id,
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
        version: profile_id,
        detail: (catalog.up.len() as u32) << 16 | catalog.down.len() as u32,
        source: None,
    });
    // Child has independently reopened and pinned matching file by digest.
    drop(guard);
    Ok((io, catalog))
}
pub(super) fn run(
    config: &Config,
    original: &TransportError,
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
