//! Default-off Windows UART open preview. No caller addresses, retries or aliases.
//! The one L0 PnP owner lives on its private thread until adopt or revocation.
use super::{AppService, ServiceMode};
use crate::{SessionKey, device_manager::DeviceHandle};
use janus_core::{ConnectParams, Error};
use janus_transports::{SerialConfig, SerialTransport, WindowsSerialCleanupWitness};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const OBSERVE_TTL: Duration = Duration::from_secs(60);
const CONSENT_TTL: Duration = Duration::from_secs(10);
const OPEN_TTL: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpUartOpenState {
    Observing,
    ReadyForApproval,
    Opening,
    Opened,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpUartOpenRefusal {
    Busy,
    Stale,
    Cancelled,
    Unavailable,
}

/// Native owner only. Dropping this token retires the pending open on the
/// next AppService settle, and immediately stops new guarded work via its
/// weak owner marker. Do not send it, its draft or its source to MCP.
pub struct McpUartOpenGrant {
    owner: Arc<()>,
}

pub struct McpUartOpenConsent {
    owner: Weak<()>,
}

/// Local tab attachment after one V1 session is registered. Never serialize.
pub struct McpUartOpened {
    pub key: SessionKey,
    pub params: ConnectParams,
}

struct Approval {
    owner: Weak<()>,
    permitted: Arc<AtomicBool>,
    live: Arc<dyn Fn() -> bool + Send + Sync>,
    until: Instant,
}

fn live_before(until: Instant, clock: impl Fn() -> Instant, live: impl FnOnce() -> bool) -> bool {
    clock() < until && live() && clock() < until
}

impl Approval {
    fn current(&self) -> bool {
        let owner = || self.permitted.load(Ordering::Acquire) && self.owner.strong_count() != 0;
        owner() && live_before(self.until, Instant::now, || (self.live)()) && owner()
    }
}

enum Cleanup {
    Native(WindowsSerialCleanupWitness),
    #[cfg(test)]
    Fixture(Arc<AtomicBool>),
}

impl Cleanup {
    fn released(&self) -> bool {
        match self {
            Self::Native(x) => x.is_released(),
            #[cfg(test)]
            Self::Fixture(x) => x.load(Ordering::Acquire),
        }
    }
}

enum Message {
    Observed,
    Staged,
    Complete {
        handle: Option<Box<DeviceHandle>>,
        cleanup: Option<Cleanup>,
    },
}

struct Job {
    owner: Weak<()>,
    // The draft and its ordinal are frozen before the PnP observer.
    params: ConnectParams,
    revision: u64,
    observed: Instant,
    until: Instant,
    consent: Option<Instant>,
    state: McpUartOpenState,
    permitted: Arc<AtomicBool>,
    is_live: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    start: Option<flume::Sender<Approval>>,
    adopt: Option<flume::Sender<()>>,
    rx: flume::Receiver<Message>,
    holding: bool,
    cleanup: Option<Cleanup>,
}

impl Job {
    fn cancel(&mut self, reason: McpUartOpenState) {
        self.permitted.store(false, Ordering::Release);
        self.consent = None;
        self.start = None;
        self.adopt = None;
        if matches!(
            self.state,
            McpUartOpenState::Observing
                | McpUartOpenState::ReadyForApproval
                | McpUartOpenState::Opening
        ) {
            self.state = reason;
        }
    }

    fn current(&self, now: Instant, revision: u64, local_current: bool) -> bool {
        let valid = || {
            self.permitted.load(Ordering::Acquire)
                && now >= self.observed
                && Instant::now() < self.until
                && self.revision == revision
                && local_current
        };
        valid() && self.is_live.as_ref().is_none_or(|live| live()) && valid()
    }

    fn clean(&mut self) {
        if self.cleanup.as_ref().is_some_and(Cleanup::released) {
            self.cleanup = None;
            self.holding = false;
        }
    }

    // Return one handle, if authorized; otherwise only drop our private
    // handle. No generic Closed event can lift a staged native reservation.
    fn receive(&mut self, eligible: bool) -> Option<DeviceHandle> {
        self.clean();
        match self.rx.try_recv() {
            Ok(Message::Observed) if self.state == McpUartOpenState::Observing && eligible => {
                self.state = McpUartOpenState::ReadyForApproval;
                None
            }
            Ok(Message::Staged) if eligible && self.state == McpUartOpenState::Opening => {
                if !self
                    .adopt
                    .take()
                    .is_some_and(|adopt| adopt.try_send(()).is_ok())
                {
                    self.cancel(McpUartOpenState::Failed);
                }
                None
            }
            Ok(Message::Observed | Message::Staged) | Err(flume::TryRecvError::Empty) => None,
            Ok(Message::Complete { handle, cleanup }) => {
                self.cleanup = cleanup;
                if eligible
                    && self.state == McpUartOpenState::Opening
                    && handle.as_deref().is_some_and(DeviceHandle::is_open)
                {
                    return handle.map(|boxed| *boxed);
                }
                // Before handoff a terminal reply without a witness means the
                // original non-adopted owner's native handle was dropped.
                // After handoff the exact handle-pair witness is required.
                if self.cleanup.is_none() {
                    self.holding = false;
                }
                self.cancel(McpUartOpenState::Failed);
                drop(handle);
                self.clean();
                None
            }
            Err(flume::TryRecvError::Disconnected) => {
                // Lost worker without an explicit cleanup acknowledgement.
                // Never guess that a Windows driver has released its port.
                if matches!(
                    self.state,
                    McpUartOpenState::Observing
                        | McpUartOpenState::ReadyForApproval
                        | McpUartOpenState::Opening
                ) {
                    self.cancel(McpUartOpenState::Failed);
                }
                None
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    job: Option<Job>,
}

impl Runtime {
    pub(super) fn cancel(&mut self) {
        if let Some(job) = &mut self.job {
            job.cancel(McpUartOpenState::Cancelled);
        }
    }
}

fn canonical_com(name: &str) -> Option<String> {
    if !(4..=13).contains(&name.len()) {
        return None;
    }
    let upper = name.to_ascii_uppercase();
    let digits = upper.strip_prefix("COM")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()?;
    Some(upper)
}

fn serial_config(params: &ConnectParams) -> SerialConfig {
    SerialConfig {
        port_name: params.port_name.clone(),
        baud_rate: params.baud_rate,
        parity: params.parity,
        data_bits: params.data_bits,
        stop_bits: params.stop_bits,
        flow_control: params.flow_control,
    }
}

fn native_worker(
    config: SerialConfig,
    observe_until: Instant,
    permit: Arc<AtomicBool>,
    owner: Weak<()>,
    start: flume::Receiver<Approval>,
    adopt: flume::Receiver<()>,
    events: flume::Sender<Message>,
) {
    let observe = || {
        permit.load(Ordering::Acquire)
            && owner.strong_count() != 0
            && Instant::now() < observe_until
    };
    let finish = |handle, cleanup| {
        // Capacity fits the observation, private Opened and terminal
        // receipt. Disconnected receiver drops only the private handle here.
        let _ = events.try_send(Message::Complete { handle, cleanup });
    };
    if !observe() {
        finish(None, None);
        return;
    }
    let Ok(identity) = SerialTransport::observe_known_windows_port(&config.port_name) else {
        finish(None, None);
        return;
    };
    if !observe() || events.try_send(Message::Observed).is_err() {
        finish(None, None);
        return;
    }
    let Ok(approval) = start.recv_deadline(observe_until) else {
        finish(None, None);
        return;
    };
    let active = || approval.current();
    if !active() {
        finish(None, None);
        return;
    }
    // Never reacquire the current COM alias. All stages preserve the same
    // originally observed and approved Windows interface; late driver calls
    // are not interruptible but never authorize final attachment.
    let Ok(exact) = identity.acquire_unconfigured_if(active) else {
        finish(None, None);
        return;
    };
    let Ok(configured) = exact.configure_approved(config, approval.until, active) else {
        finish(None, None);
        return;
    };
    let Ok((transport, owner, witness)) = configured.prepare_handoff(approval.until, active) else {
        finish(None, None);
        return;
    };
    // Keep the exact cleanup proof outside the last potentially panicking
    // section, including a driver failure after collecting an Opened event.
    let ready = catch_unwind(AssertUnwindSafe(|| {
        if !active() {
            return None;
        }
        let handle = DeviceHandle::open(transport.into()).ok()?;
        if !handle.is_open()
            || !active()
            || events.try_send(Message::Staged).is_err()
            || adopt.recv_deadline(approval.until).is_err()
            || !active()
            || !handle.is_open()
            || owner.adopt(active).is_err()
            || !active()
            || !handle.is_open()
        {
            return None;
        }
        // The approved adopt transition can begin native RX before public
        // registration. This handle is still private: no application event,
        // writer or MCP data route exists. Late denial drops only this handle.
        Some(handle)
    }))
    .ok()
    .flatten();
    finish(ready.map(Box::new), Some(Cleanup::Native(witness)));
}

impl AppService {
    pub(super) fn ensure_mcp_uart_reservation_free(&self) -> Result<(), Error> {
        if self
            .mcp_uart_open
            .job
            .as_ref()
            .is_some_and(|job| job.holding)
        {
            return Err(Error::Operation(
                "A locally approved UART open is still settling".into(),
            ));
        }
        Ok(())
    }

    fn mcp_uart_endpoint_free(&self, port: &str) -> bool {
        let clashes = |path: &str| canonical_com(path).is_none_or(|name| name == port);
        !self.any_rfc_uart_lease(clashes)
            && !self.automation_devices.iter().any(|(id, identity)| {
                if let crate::automation_plans::DeviceIdentity::Uart { port } = identity {
                    self.devices.key(*id).is_some()
                        && clashes(&super::network::serial_lease_key(port))
                } else {
                    false
                }
            })
    }

    /// Capture one explicit native form snapshot before permission. This
    /// background step observes Windows metadata only; it never opens a port.
    pub fn capture_mcp_uart_open_draft(
        &mut self,
        mut params: ConnectParams,
        revision: u64,
        now: Instant,
    ) -> Result<McpUartOpenGrant, McpUartOpenRefusal> {
        self.settle_mcp_uart_open(now);
        if self.mode != ServiceMode::Hardware || revision == 0 {
            return Err(McpUartOpenRefusal::Unavailable);
        }
        if self.mcp_uart_open.job.is_some() {
            return Err(McpUartOpenRefusal::Busy);
        }
        params.port_name =
            canonical_com(&params.port_name).ok_or(McpUartOpenRefusal::Unavailable)?;
        if !self.mcp_uart_endpoint_free(&params.port_name) {
            return Err(McpUartOpenRefusal::Busy);
        }
        let config = serial_config(&params);
        if super::validate_params(&params).is_err()
            || config.validate().is_err()
            || (params.data_bits == 5 && params.stop_bits == 2)
        {
            return Err(McpUartOpenRefusal::Unavailable);
        }
        let until = now
            .checked_add(OBSERVE_TTL)
            .ok_or(McpUartOpenRefusal::Unavailable)?;
        let owner = Arc::new(());
        let permitted = Arc::new(AtomicBool::new(true));
        let worker_permit = permitted.clone();
        let worker_owner = Arc::downgrade(&owner);
        let (start, commands) = flume::bounded(1);
        let (adopt, owner_gate) = flume::bounded(1);
        let (events, rx) = flume::bounded(3);
        thread::Builder::new()
            .name("janus-local-uart-preview".into())
            .spawn(move || {
                native_worker(
                    config,
                    until,
                    worker_permit,
                    worker_owner,
                    commands,
                    owner_gate,
                    events,
                )
            })
            .map_err(|_| McpUartOpenRefusal::Unavailable)?;
        self.mcp_uart_open.job = Some(Job {
            owner: Arc::downgrade(&owner),
            params,
            revision,
            observed: now,
            until,
            consent: None,
            state: McpUartOpenState::Observing,
            permitted,
            is_live: None,
            start: Some(start),
            adopt: Some(adopt),
            rx,
            holding: false,
            cleanup: None,
        });
        Ok(McpUartOpenGrant { owner })
    }

    fn mcp_uart_open_job(
        &mut self,
        grant: &McpUartOpenGrant,
    ) -> Result<&mut Job, McpUartOpenRefusal> {
        self.mcp_uart_open
            .job
            .as_mut()
            .filter(|job| job.owner.ptr_eq(&Arc::downgrade(&grant.owner)))
            .ok_or(McpUartOpenRefusal::Stale)
    }

    pub fn prepare_mcp_uart_open(
        &mut self,
        grant: &McpUartOpenGrant,
        revision: u64,
        visible_current: bool,
        now: Instant,
    ) -> Result<McpUartOpenConsent, McpUartOpenRefusal> {
        let job = self.mcp_uart_open_job(grant)?;
        if !job.current(now, revision, visible_current) {
            job.cancel(McpUartOpenState::Cancelled);
            return Err(McpUartOpenRefusal::Stale);
        }
        if job.state != McpUartOpenState::ReadyForApproval || job.consent.is_some() {
            return Err(McpUartOpenRefusal::Busy);
        }
        job.observed = now;
        job.consent = Some(
            now.checked_add(CONSENT_TTL)
                .ok_or(McpUartOpenRefusal::Unavailable)?
                .min(job.until),
        );
        Ok(McpUartOpenConsent {
            owner: job.owner.clone(),
        })
    }

    /// Only acknowledges dispatch of one privately owned attempt, not Opened.
    /// The local owner must supply a fresh exact draft revision and a Send+Sync
    /// witness for its existing authenticated pipe. No path or serial framing
    /// arguments are accepted at the permission boundary.
    pub fn approve_mcp_uart_open(
        &mut self,
        grant: &McpUartOpenGrant,
        consent: McpUartOpenConsent,
        approved: bool,
        revision: u64,
        live: impl Fn() -> bool + Send + Sync + 'static,
        now: Instant,
    ) -> Result<(), McpUartOpenRefusal> {
        let job = self.mcp_uart_open_job(grant)?;
        if !job.owner.ptr_eq(&consent.owner) || job.state != McpUartOpenState::ReadyForApproval {
            return Err(McpUartOpenRefusal::Stale);
        }
        let deadline = job.consent.take().ok_or(McpUartOpenRefusal::Stale)?;
        let live = Arc::new(live);
        if !approved || now >= deadline || Instant::now() >= deadline {
            job.cancel(if approved {
                McpUartOpenState::TimedOut
            } else {
                McpUartOpenState::Cancelled
            });
            return Err(McpUartOpenRefusal::Cancelled);
        }
        if !job.current(now, revision, true)
            || !live_before(deadline.min(job.until), Instant::now, || live())
        {
            let state = if Instant::now() >= deadline {
                McpUartOpenState::TimedOut
            } else {
                McpUartOpenState::Cancelled
            };
            job.cancel(state);
            return Err(McpUartOpenRefusal::Stale);
        }
        let port = job.params.port_name.clone();
        if !self.mcp_uart_endpoint_free(&port) {
            self.mcp_uart_open_job(grant)?
                .cancel(McpUartOpenState::Failed);
            return Err(McpUartOpenRefusal::Busy);
        }
        let job = self.mcp_uart_open_job(grant)?;
        let until = now
            .checked_add(OPEN_TTL)
            .ok_or(McpUartOpenRefusal::Unavailable)?
            .min(job.until)
            .min(deadline);
        if !live_before(until, Instant::now, || live()) {
            let state = if Instant::now() >= until {
                McpUartOpenState::TimedOut
            } else {
                McpUartOpenState::Cancelled
            };
            job.cancel(state);
            return Err(McpUartOpenRefusal::Stale);
        }
        let start = job.start.take().ok_or(McpUartOpenRefusal::Stale)?;
        // One owner-thread transaction: install mutual exclusion before the
        // single authorization can reach the worker. Neither manual open nor
        // RFC listener setup may overtake an in-flight guarded open.
        job.holding = true;
        job.state = McpUartOpenState::Opening;
        job.observed = now;
        job.until = until;
        let approval = Approval {
            owner: job.owner.clone(),
            permitted: job.permitted.clone(),
            live: live.clone(),
            until,
        };
        job.is_live = Some(live);
        if start.try_send(approval).is_err() {
            job.cancel(McpUartOpenState::Failed);
            job.holding = false; // Permit never delivered; no handle was opened.
            return Err(McpUartOpenRefusal::Unavailable);
        }
        Ok(())
    }

    /// Returns an attachment exactly once, on the native UI owner thread.
    /// Caller uses the same local revision/pane predicate checked for consent.
    pub fn poll_mcp_uart_open(
        &mut self,
        grant: &McpUartOpenGrant,
        revision: u64,
        visible_current: bool,
        now: Instant,
    ) -> Result<(McpUartOpenState, Option<McpUartOpened>), McpUartOpenRefusal> {
        let job = self.mcp_uart_open_job(grant)?;
        let current = job.current(now, revision, visible_current);
        if !current {
            job.cancel(if now >= job.until || Instant::now() >= job.until {
                McpUartOpenState::TimedOut
            } else {
                McpUartOpenState::Cancelled
            });
        } else if job
            .consent
            .is_some_and(|deadline| now >= deadline || Instant::now() >= deadline)
        {
            job.cancel(McpUartOpenState::TimedOut);
        }
        if now > job.observed {
            job.observed = now;
        }
        let Some(ready) = job.receive(current) else {
            return Ok((job.state, None));
        };
        let params = job.params.clone();
        let has_live_witness = job
            .cleanup
            .as_ref()
            .is_some_and(|cleanup| !cleanup.released());
        let still_current = has_live_witness
            && self.mode == ServiceMode::Hardware
            && self.mcp_uart_endpoint_free(&params.port_name)
            && self
                .mcp_uart_open_job(grant)?
                .current(now, revision, visible_current)
            && ready.is_open();
        if !still_current {
            self.mcp_uart_open_job(grant)?
                .cancel(McpUartOpenState::Cancelled);
            drop(ready);
            return Ok((self.mcp_uart_open_job(grant)?.state, None));
        }
        // Actual Opened, then adoption of the same worker handle, then final
        // local guard. No foreign session or provisional ID can be closed.
        let key = self.attach_opened_serial(&params, ready, now);
        let job = self.mcp_uart_open_job(grant)?;
        if let Ok(key) = key {
            job.state = McpUartOpenState::Opened;
            job.holding = false; // Now the ordinary live registry owns the port.
            job.cleanup = None;
            Ok((job.state, Some(McpUartOpened { key, params })))
        } else {
            job.cancel(McpUartOpenState::Failed);
            Ok((job.state, None))
        }
    }

    pub fn revoke_mcp_uart_open(&mut self, grant: &McpUartOpenGrant, now: Instant) {
        if self.mcp_uart_open_job(grant).is_ok() {
            self.mcp_uart_open.cancel();
            if let Some(job) = &mut self.mcp_uart_open.job {
                job.owner = Weak::new();
            }
            self.settle_mcp_uart_open(now);
        }
    }

    /// Owner calls even offscreen and on disable. Never adopts or attaches.
    /// A stalled native driver may retain this exclusion until app exit.
    pub fn settle_mcp_uart_open(&mut self, now: Instant) {
        let Some(job) = &mut self.mcp_uart_open.job else {
            return;
        };
        if job.owner.strong_count() == 0 {
            job.cancel(McpUartOpenState::Cancelled);
        } else if now >= job.until || Instant::now() >= job.until {
            job.cancel(McpUartOpenState::TimedOut);
        }
        if matches!(
            job.state,
            McpUartOpenState::Cancelled
                | McpUartOpenState::TimedOut
                | McpUartOpenState::Failed
                | McpUartOpenState::Opened
        ) {
            let _ = job.receive(false);
        }
        if job.owner.strong_count() == 0 && !job.holding && job.rx.is_disconnected() {
            self.mcp_uart_open.job = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        grant: McpUartOpenGrant,
        start: flume::Receiver<Approval>,
        adopt: flume::Receiver<()>,
        events: flume::Sender<Message>,
        params: ConnectParams,
        now: Instant,
    }

    fn fixture(app: &mut AppService) -> Fixture {
        let now = Instant::now();
        let owner = Arc::new(());
        let params = ConnectParams {
            port_name: "COM9876".to_owned(),
            ..ConnectParams::default()
        };
        let (start, start_rx) = flume::bounded(1);
        let (adopt, adopt_rx) = flume::bounded(1);
        let (events, rx) = flume::bounded(3);
        app.mcp_uart_open.job = Some(Job {
            owner: Arc::downgrade(&owner),
            params: params.clone(),
            revision: 23,
            observed: now,
            until: now + OBSERVE_TTL,
            consent: None,
            state: McpUartOpenState::Observing,
            permitted: Arc::new(AtomicBool::new(true)),
            is_live: None,
            start: Some(start),
            adopt: Some(adopt),
            rx,
            holding: false,
            cleanup: None,
        });
        events.try_send(Message::Observed).ok().unwrap();
        let grant = McpUartOpenGrant { owner };
        assert_eq!(
            app.poll_mcp_uart_open(&grant, 23, true, now).unwrap().0,
            McpUartOpenState::ReadyForApproval
        );
        Fixture {
            grant,
            start: start_rx,
            adopt: adopt_rx,
            events,
            params,
            now,
        }
    }

    fn approve(app: &mut AppService, f: &Fixture, live: Arc<AtomicBool>) -> Approval {
        let consent = app
            .prepare_mcp_uart_open(&f.grant, 23, true, f.now)
            .unwrap();
        app.approve_mcp_uart_open(
            &f.grant,
            consent,
            true,
            23,
            move || live.load(Ordering::Acquire),
            f.now,
        )
        .unwrap();
        f.start.try_recv().ok().unwrap()
    }

    #[test]
    fn pending_uart_barrier_is_shared_but_not_advertised_as_open() {
        let mut app = AppService::new();
        let f = fixture(&mut app);
        let approval = approve(&mut app, &f, Arc::new(AtomicBool::new(true)));
        assert!(approval.current());
        assert!(app.ensure_mcp_uart_reservation_free().is_err());
        // Both calls fail on application reservation before touching either
        // the OS port or the listen socket. Test uses no hardware/network.
        assert!(matches!(
            app.connect(f.params.clone()),
            Err(Error::Operation(_))
        ));
        assert!(matches!(
            app.start_rfc2217_server_detailed("127.0.0.1:0".parse().unwrap(), f.params.clone()),
            Err(crate::ListenerStartReason::SerialPortLeased)
        ));
        assert!(app.devices.connected_ids().is_empty());
        f.events.try_send(Message::Staged).ok().unwrap();
        assert!(f.adopt.try_recv().is_err());
        assert_eq!(
            app.poll_mcp_uart_open(&f.grant, 23, true, f.now).unwrap().0,
            McpUartOpenState::Opening
        );
        assert_eq!(f.adopt.try_recv(), Ok(()));
        assert!(app.devices.connected_ids().is_empty());
    }

    #[test]
    fn stale_draft_cannot_adopt_and_late_cleanup_keeps_the_barrier() {
        let mut app = AppService::new();
        let f = fixture(&mut app);
        let approval = approve(&mut app, &f, Arc::new(AtomicBool::new(true)));
        let released = Arc::new(AtomicBool::new(false));
        f.events.try_send(Message::Staged).ok().unwrap();
        assert_eq!(
            app.poll_mcp_uart_open(&f.grant, 24, true, f.now).unwrap().0,
            McpUartOpenState::Cancelled
        );
        assert!(f.adopt.try_recv().is_err() && !approval.current());
        f.events
            .try_send(Message::Complete {
                handle: None,
                cleanup: Some(Cleanup::Fixture(released.clone())),
            })
            .ok()
            .unwrap();
        app.revoke_mcp_uart_open(&f.grant, f.now);
        assert!(app.ensure_mcp_uart_reservation_free().is_err());
        assert!(app.devices.connected_ids().is_empty());
        released.store(true, Ordering::Release);
        drop(f.events);
        app.settle_mcp_uart_open(f.now);
        assert!(app.ensure_mcp_uart_reservation_free().is_ok());
        assert!(app.mcp_uart_open.job.is_none());
    }

    #[test]
    fn dead_pipe_never_grants_adopt_and_timeout_is_not_cleanup() {
        let mut app = AppService::new();
        let f = fixture(&mut app);
        let live = Arc::new(AtomicBool::new(true));
        let approval = approve(&mut app, &f, live.clone());
        live.store(false, Ordering::Release);
        f.events.try_send(Message::Staged).ok().unwrap();
        assert_eq!(
            app.poll_mcp_uart_open(&f.grant, 23, true, f.now + OPEN_TTL)
                .unwrap()
                .0,
            McpUartOpenState::TimedOut
        );
        assert!(!approval.current() && f.adopt.try_recv().is_err());
        drop(f.events); // No proof, so quarantine remains.
        app.settle_mcp_uart_open(f.now + OPEN_TTL);
        assert!(app.ensure_mcp_uart_reservation_free().is_err());
        assert!(app.devices.connected_ids().is_empty());
    }

    #[test]
    fn consent_rejects_foreign_grant_without_cross_owner_effect() {
        let mut app = AppService::new();
        let first = fixture(&mut app);
        let mut other = AppService::new();
        let second = fixture(&mut other);
        let other_consent = other
            .prepare_mcp_uart_open(&second.grant, 23, true, second.now)
            .unwrap();
        assert_eq!(
            app.approve_mcp_uart_open(&first.grant, other_consent, true, 23, || true, first.now),
            Err(McpUartOpenRefusal::Stale)
        );
        assert!(first.start.try_recv().is_err());
        let ticket = app
            .prepare_mcp_uart_open(&first.grant, 23, true, first.now)
            .unwrap();
        assert_eq!(
            app.approve_mcp_uart_open(&first.grant, ticket, false, 23, || true, first.now),
            Err(McpUartOpenRefusal::Cancelled)
        );
        assert!(first.start.try_recv().is_err());
        assert!(app.ensure_mcp_uart_reservation_free().is_ok());
    }

    #[test]
    fn slow_live_check_crossing_exact_deadline_cannot_permit_open() {
        let start = Instant::now();
        let until = start + CONSENT_TTL;
        let clock = std::cell::Cell::new(start);
        assert!(!live_before(
            until,
            || clock.get(),
            || {
                clock.set(until);
                true
            }
        ));
        assert!(!live_before(
            until,
            || clock.get(),
            || panic!("expired before live check")
        ));
        assert!(live_before(until, || start, || true));
    }

    #[test]
    fn dropping_owner_retires_approval_even_before_settle() {
        let mut app = AppService::new();
        let f = fixture(&mut app);
        let approval = approve(&mut app, &f, Arc::new(AtomicBool::new(true)));
        assert!(approval.current());
        drop(f.grant);
        assert!(!approval.current());
        assert!(app.ensure_mcp_uart_reservation_free().is_err());
        assert!(app.devices.connected_ids().is_empty());
    }

    #[test]
    fn normalization_refuses_raw_paths_and_ambiguous_ordinals() {
        assert_eq!(canonical_com("com12").as_deref(), Some("COM12"));
        assert!(canonical_com("COM012").is_none());
        assert!(canonical_com(r"\.\COM12").is_none());
        assert!(canonical_com("COM12:").is_none());
        assert!(canonical_com("COM0").is_none());
    }
}
