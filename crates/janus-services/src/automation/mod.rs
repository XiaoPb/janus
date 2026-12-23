//! Session-owned automation. Only the existing transport pump consumes hardware events.
use crate::{
    AppService, Boundary, Direction, Packet, Route, SendRequest, SessionKey, TransportEvent,
};
use janus_core::diagnostic::{self, DiagnosticId, Domain, Incident, Operation, Reason, Severity};
pub use janus_tools::automation::{Matcher, ReplyRule, Step, compile_bytes};
use janus_tools::automation::{compile_sequence, first_match};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
mod devices;
pub(crate) use devices::serial_identity;
#[cfg(all(windows, feature = "ble-native"))]
mod ble_read;
mod external;
mod mqtt_control;
mod serial_config;
pub use serial_config::LuaSerialConfig;
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub mod mcp_rehearsal;
use external::Bridge;
pub use external::ExternalHost;
pub type RunId = u64;
const TIMEOUT: Duration = Duration::from_secs(5);
const WINDOW: usize = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationState {
    Running,
    Paused,
    Stopping,
    Stopped,
    Completed,
    Failed,
}
use AutomationState::*;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationSnapshot {
    pub id: RunId,
    pub state: AutomationState,
    pub submitted: u64,
    pub written: u64,
    pub matched: u64,
    pub step: usize,
    pub started_at: Instant,
    pub error: Option<String>,
    pub pending: Option<(u64, Instant)>,
}
impl AutomationSnapshot {
    pub fn active(&self) -> bool {
        matches!(self.state, Running | Paused | Stopping)
    }
}
pub(crate) struct Manager {
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    rehearsal_owner: Option<Weak<()>>,
    next: u64,
    runs: HashMap<SessionKey, Run>,
    timer_signal: flume::Sender<()>,
    timer_wake: Option<flume::Receiver<()>>,
}
impl Default for Manager {
    fn default() -> Self {
        let (timer_signal, timer_wake) = flume::bounded(1);
        Self {
            #[cfg(all(windows, feature = "mcp-local-dev"))]
            rehearsal_owner: None,
            next: 0,
            runs: HashMap::new(),
            timer_signal,
            timer_wake: Some(timer_wake),
        }
    }
}
enum Plan {
    Finished,
    Once,
    Timer { every: Duration, count: Option<u64> },
    Sequence(Vec<Op>),
    Reply(Responder),
    External(Box<Bridge>),
}
enum Op {
    Send(Arc<[u8]>),
    Wait(Duration),
    Expect(Matcher, Duration),
}
#[derive(Debug)]
struct RunFault {
    message: String,
    reason: Reason,
}
impl RunFault {
    fn new(message: impl Into<String>, reason: Reason) -> Self {
        Self {
            message: message.into(),
            reason,
        }
    }
}
struct Run {
    key: SessionKey,
    diagnostic: Option<DiagnosticId>,
    snap: AutomationSnapshot,
    request: SendRequest,
    rx: Option<Route>,
    plan: Plan,
    due: Instant,
    paused: Option<Instant>,
    owner: Option<Weak<()>>,
    resident_deadline: Option<Instant>,
    #[cfg(feature = "ble-native")]
    resident_gatt_mode: Option<crate::ble::WriteMode>,
    sequence: Option<u64>,
    watermark: Instant,
    inbox: VecDeque<Vec<u8>>,
    expect_until: Option<Instant>,
    last_sent: Option<Instant>,
    binding: Option<crate::StreamBinding>,
}
/// Given an elapsed slot, return the next original-grid deadline and how far
/// into the latest slot we are. Constant work after arbitrarily long stalls.
fn timer_slot(due: Instant, now: Instant, every: Duration) -> (Instant, Duration) {
    let remainder = now.duration_since(due).as_nanos() % every.as_nanos();
    // Remainder is bounded by the validated timer period (at most 60s).
    let late = Duration::from_nanos(remainder as u64);
    (now + (every - late), late)
}

impl Manager {
    fn timer_changed(&self) {
        // Recompute from authoritative state; notifications are coalesced.
        let _ = self.timer_signal.try_send(());
    }

    pub(crate) fn disconnected(&mut self, id: crate::DeviceId) {
        let before = self.timer_next_wake();
        self.runs.retain(|key, _| key.session_id != id);
        if self.timer_next_wake() != before {
            self.timer_changed();
        }
    }

    /// Quick-owner revocation can happen through Arc drop, without a service
    /// action to wake the timer loop. Sweep on the existing slow pump only.
    fn reap_orphaned_timers(&mut self) -> bool {
        let mut changed = false;
        for run in self
            .runs
            .values_mut()
            .filter(|r| r.is_timer() && matches!(r.snap.state, Running | Paused) && r.owner_gone())
        {
            // No transport submission here. An already-admitted write still
            // settles through the exact normal TX/failure/timeout path.
            if run.snap.pending.is_some() {
                run.snap.state = Stopping;
            } else {
                run.finish(Stopped);
            }
            changed = true;
        }
        if changed {
            self.timer_changed();
        }
        changed
    }

    fn timer_next_wake(&self) -> Option<Instant> {
        self.runs.values().filter_map(Run::timer_wake).min()
    }
    /// Exact transport epochs with an admitted periodic write. A GUI backlog
    /// must not delay an already queued ACK past its write deadline.
    pub(crate) fn pending_timer_sessions(&self) -> Vec<SessionKey> {
        let mut keys: Vec<_> = self
            .runs
            .iter()
            .filter_map(|(&key, run)| {
                (run.is_timer() && run.snap.active() && run.snap.pending.is_some()).then_some(key)
            })
            .collect();
        keys.sort_unstable_by_key(|key| (key.session_id, key.epoch));
        keys
    }

    pub(crate) fn any_active(&self) -> bool {
        self.runs.values().any(|run| run.snap.active())
    }
    pub(crate) fn active(&self, key: SessionKey) -> bool {
        self.runs.get(&key).is_some_and(|r| r.snap.active())
    }
    pub(crate) fn exclusive(&self, key: SessionKey) -> bool {
        self.runs.get(&key).is_some_and(|r| {
            r.snap.active() && (!matches!(r.plan, Plan::Timer { .. }) || r.snap.pending.is_some())
        })
    }
    pub(crate) fn observe(&mut self, key: SessionKey, seq: u64, event: &TransportEvent) {
        let before = self.runs.get(&key).and_then(Run::timer_wake);
        self.observe_event(key, seq, event);
        if self.runs.get(&key).and_then(Run::timer_wake) != before {
            self.timer_changed();
        }
    }

    fn observe_event(&mut self, key: SessionKey, seq: u64, event: &TransportEvent) {
        if matches!(event, TransportEvent::Closed { .. }) {
            self.runs.remove(&key);
            return;
        }
        if let Some(r) = self.runs.get_mut(&key).filter(|r| r.snap.active()) {
            if r.sequence
                .replace(seq)
                .is_some_and(|last| last.wrapping_add(1) != seq)
            {
                r.fail_after_write("lost event", Some(Reason::Mismatch));
                if !r.snap.active() {
                    return;
                }
            }
            match event {
                TransportEvent::Data { packet, request_id }
                    if packet.direction == Direction::Tx =>
                {
                    if let Some((_, deadline)) =
                        r.snap.pending.filter(|(id, _)| Some(*id) == *request_id)
                    {
                        if packet.timestamp >= deadline {
                            r.fail("write timeout", Some(Reason::Timeout));
                            return;
                        }
                        r.snap.pending = None;
                        r.snap.written += 1;
                        if r.snap.state == Stopping {
                            r.finish(if r.snap.error.is_some() {
                                Failed
                            } else {
                                Stopped
                            });
                            return;
                        }
                        match &mut r.plan {
                            Plan::Once => r.finish(Completed),
                            Plan::Timer { every, count } => {
                                if r.snap.state == Running && packet.timestamp >= r.due {
                                    // Skip elapsed active slots, not the frozen paused schedule.
                                    r.due = timer_slot(r.due, packet.timestamp, *every).0;
                                }
                                if *count == Some(r.snap.written) {
                                    r.finish(Completed)
                                }
                            }
                            Plan::Sequence(_) => {
                                r.snap.step += 1;
                                r.due = packet.timestamp
                            }
                            Plan::External(b) => b.written(request_id.unwrap()),
                            Plan::Reply(_) | Plan::Finished => {}
                        }
                    }
                }
                TransportEvent::Data { packet, .. }
                    if packet.direction == Direction::Rx
                        && r.rx.as_ref() == Some(&packet.route)
                        && packet.timestamp >= r.watermark
                        && (!packet.retain
                            || matches!(&r.plan, Plan::External(b) if b.accepts_retained_packets())) =>
                {
                    if let Err(e) = r.receive(key, packet) {
                        r.fail_after_write(&e.message, Some(e.reason))
                    }
                }
                TransportEvent::MqttSubscriptionGranted { request_id, qos } => {
                    if let Plan::External(b) = &mut r.plan {
                        b.mqtt_granted(*request_id, *qos);
                    }
                }
                TransportEvent::SerialLinesRead { request_id, status } => {
                    if let Plan::External(b) = &mut r.plan {
                        b.serial_lines_read(*request_id, *status);
                    }
                }
                TransportEvent::CommandCompleted { request_id, result } => {
                    if let Plan::External(b) = &mut r.plan {
                        b.serial_completed(*request_id, result.is_ok());
                        b.mqtt_completed(*request_id, result);
                    }
                }
                TransportEvent::SendFailed { request_id, .. }
                    if r.snap.pending.is_some_and(|(id, _)| id == *request_id) =>
                {
                    r.fail("write failed", None)
                }
                TransportEvent::Error(_)
                | TransportEvent::Closing
                | TransportEvent::Closed { .. } => r.fail("connection ended", None),
                _ => {}
            }
        }
    }
}
impl Run {
    fn owner_gone(&self) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.upgrade().is_none())
    }

    fn is_timer(&self) -> bool {
        matches!(self.plan, Plan::Timer { .. })
    }

    fn timer_wake(&self) -> Option<Instant> {
        if !self.is_timer() || !self.snap.active() {
            return None;
        }
        self.snap.pending.map(|(_, deadline)| deadline).or_else(|| {
            match (self.snap.state, self.resident_deadline) {
                (Running, Some(deadline)) => Some(self.due.min(deadline)),
                (Running, None) => Some(self.due),
                (Paused, deadline) => deadline,
                _ => None,
            }
        })
    }

    fn finish(&mut self, state: AutomationState) {
        self.snap.state = state;
        self.snap.pending = None;
        self.inbox = VecDeque::new();
        self.plan = Plan::Finished;
        self.request = SendRequest::bytes(Vec::new());
        self.rx = None;
        self.binding = None;
        self.owner = None;
    }
    fn failure_text(&mut self, e: &str, reason: Option<Reason>) {
        if self.diagnostic.is_none()
            && let Some(reason) = reason
        {
            let operation = match self.plan {
                Plan::Timer { .. } | Plan::Once => Some(Operation::Send),
                Plan::Sequence(_) => Some(Operation::Command),
                Plan::Reply(_) => Some(Operation::Receive),
                _ => None,
            };
            if let Some(operation) = operation {
                let mut incident =
                    Incident::new(Domain::Automation, operation, reason, Severity::Error)
                        .with_session(self.key);
                if let Some((id, _)) = self.snap.pending {
                    incident = incident.with_request(id);
                }
                self.diagnostic = Some(diagnostic::report(incident));
            }
        }
        self.snap.error = Some(match self.diagnostic {
            Some(id) => format!("{e} [{id}]"),
            None => e.to_owned(),
        });
    }
    fn fail(&mut self, e: &str, reason: Option<Reason>) {
        self.failure_text(e, reason);
        self.finish(Failed)
    }
    fn fail_after_write(&mut self, e: &str, reason: Option<Reason>) {
        if self.snap.pending.is_none() {
            self.fail(e, reason);
        } else {
            self.failure_text(e, reason);
            self.snap.state = Stopping;
            if let Plan::External(b) = &self.plan {
                b.cancel.store(true, Ordering::Release);
            }
        }
    }
    fn receive(&mut self, key: SessionKey, p: &Packet) -> Result<(), RunFault> {
        if self.snap.state != Running {
            return Ok(());
        }
        match &mut self.plan {
            Plan::Once | Plan::Timer { .. } | Plan::Finished => {}
            Plan::External(b) => b
                .receive(key, p)
                .map_err(|e| RunFault::new(e, Reason::Failed))?,
            Plan::Reply(r) => self.snap.matched += r.receive(p)?,
            Plan::Sequence(_) => {
                if self.expect_until.is_some_and(|until| p.timestamp >= until) {
                    return Ok(());
                }
                if self.inbox.len() >= 256
                    || self.inbox.iter().map(Vec::len).sum::<usize>() + p.payload.len() > WINDOW
                {
                    return Err(RunFault::new("RX overflow", Reason::ResourceLimit));
                }
                if p.boundary == Boundary::Stream
                    && let Some(last) = self.inbox.back_mut()
                {
                    last.extend_from_slice(&p.payload)
                } else {
                    self.inbox.push_back(p.payload.to_vec())
                }
            }
        }
        Ok(())
    }
    fn poll(&mut self, now: Instant) -> Result<bool, RunFault> {
        if self.owner_gone()
            || self
                .resident_deadline
                .is_some_and(|deadline| now >= deadline)
        {
            self.snap.state = Stopping
        }
        if let Some((_, deadline)) = self.snap.pending {
            if now >= deadline {
                return Err(RunFault::new("write timeout", Reason::Timeout));
            }
            return Ok(false);
        }
        if self.snap.state == Stopping {
            self.finish(Stopped);
            return Ok(false);
        }
        if self.snap.state != Running || now < self.due {
            return Ok(false);
        }
        if let Plan::Timer { every, .. } = self.plan {
            let (next, late) = timer_slot(self.due, now, every);
            self.due = next;
            // Within the first half of a slot, tolerate scheduler jitter. In
            // its second half, skip instead of crowding the next scheduled send.
            // Each wake can submit at most one packet; no missed slot is replayed.
            return Ok(late < every / 2);
        }
        let min = if matches!(self.plan, Plan::Reply(_)) {
            100
        } else {
            50
        };
        if self
            .last_sent
            .is_some_and(|last| now < last + Duration::from_millis(min))
        {
            return Ok(false);
        }
        match &mut self.plan {
            Plan::Finished => Ok(false),
            Plan::Once => Ok(true),
            Plan::Timer { .. } => unreachable!("timer handled above"),
            Plan::External(b) => match b.poll().map_err(|e| RunFault::new(e, Reason::Failed))? {
                external::Next::Done => {
                    self.finish(Completed);
                    Ok(false)
                }
                external::Next::Send(bytes) => {
                    self.request.payload = bytes.into();
                    Ok(true)
                }
                external::Next::Idle => Ok(false),
            },
            Plan::Reply(r) => {
                if let Some(bytes) = r.pop(now) {
                    self.request.payload = bytes;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            Plan::Sequence(ops) => {
                while let Some(step) = ops.get(self.snap.step) {
                    match step {
                        Op::Send(bytes) => {
                            self.request.payload = bytes.clone();
                            self.inbox.clear();
                            self.watermark = Instant::now();
                            return Ok(true);
                        }
                        Op::Wait(delay) => {
                            self.due = now + *delay;
                            self.snap.step += 1;
                            return Ok(false);
                        }
                        Op::Expect(matcher, timeout) => {
                            let deadline = *self.expect_until.get_or_insert(now + *timeout);
                            loop {
                                let Some(front) = self.inbox.front_mut() else {
                                    if now >= deadline {
                                        return Err(RunFault::new(
                                            "reply timeout",
                                            Reason::Timeout,
                                        ));
                                    }
                                    return Ok(false);
                                };
                                if let Some(found) = matcher.find(front) {
                                    front.drain(..found.end);
                                    if front.is_empty() {
                                        self.inbox.pop_front();
                                    }
                                    self.snap.matched += 1;
                                    self.snap.step += 1;
                                    self.expect_until = None;
                                    break;
                                }
                                if self.rx == Some(Route::Default) && self.inbox.len() == 1 {
                                    if now >= deadline {
                                        return Err(RunFault::new(
                                            "reply timeout",
                                            Reason::Timeout,
                                        ));
                                    }
                                    return Ok(false);
                                }
                                self.inbox.pop_front();
                            }
                        }
                    }
                }
                self.finish(Completed);
                Ok(false)
            }
        }
    }
}
impl AppService {
    fn install(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Option<Route>,
        plan: Plan,
        now: Instant,
    ) -> Result<RunId, String> {
        if !self.automation_ready(key) || self.automation.active(key) {
            return Err("session closed or busy".into());
        }
        self.automation_check_routes(key, &request.route, rx.as_ref())?;
        if matches!(plan, Plan::Reply(_))
            && matches!(&request.route, Route::Topic(_))
            && rx.as_ref() == Some(&request.route)
        {
            return Err("reply loop".into());
        }
        let m = &mut self.automation;
        m.next = m.next.checked_add(1).ok_or("run counter exhausted")?;
        let id = m.next;
        self.install_reserved(key, request, rx, plan, now, id);
        Ok(id)
    }

    fn install_reserved(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Option<Route>,
        plan: Plan,
        now: Instant,
        id: RunId,
    ) {
        let binding = self.stream_binding(key.session_id).ok();
        self.automation.runs.insert(
            key,
            Run {
                key,
                diagnostic: None,
                snap: AutomationSnapshot {
                    id,
                    state: Running,
                    submitted: 0,
                    written: 0,
                    matched: 0,
                    step: 0,
                    started_at: now,
                    error: None,
                    pending: None,
                },
                request,
                rx,
                plan,
                due: now,
                paused: None,
                owner: None,
                resident_deadline: None,
                #[cfg(feature = "ble-native")]
                resident_gatt_mode: None,
                sequence: None,
                watermark: now,
                inbox: Default::default(),
                expect_until: None,
                last_sent: None,
                binding,
            },
        );
    }
    /// Queue exactly one write on the explicit TX route of this live session.
    /// Completion records the matching transport TX event, not a remote ACK.
    pub fn automation_send_once(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        now: Instant,
    ) -> Result<RunId, String> {
        if request.payload.is_empty() || request.payload.len() > WINDOW {
            return Err("invalid payload".into());
        }
        self.install(key, request, None, Plan::Once, now)
    }

    pub fn automation_start(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        every: Duration,
        count: Option<u64>,
        immediate: bool,
        now: Instant,
    ) -> Result<RunId, String> {
        if !(Duration::from_millis(10)..=Duration::from_secs(60)).contains(&every)
            || count == Some(0)
            || request.payload.is_empty()
            || request.payload.len() > WINDOW
        {
            return Err("invalid timer".into());
        }
        let id = self.install(key, request, None, Plan::Timer { every, count }, now)?;
        if !immediate {
            self.automation.runs.get_mut(&key).unwrap().due = now + every
        }
        self.automation.timer_changed();
        Ok(id)
    }
    pub fn automation_quick_owner(&mut self, key: SessionKey, id: RunId) -> Option<Arc<()>> {
        let run = self
            .automation
            .runs
            .get_mut(&key)
            .filter(|r| r.snap.id == id && r.owner.is_none())?;
        let owner = Arc::new(());
        run.owner = Some(Arc::downgrade(&owner));
        Some(owner)
    }
    /// A resident client may keep only a bounded lease on one exact run.
    /// Dropping the returned owner prevents future writes even without a stop RPC.
    pub fn automation_resident_owner(
        &mut self,
        key: SessionKey,
        id: RunId,
        deadline: Instant,
        #[cfg(feature = "ble-native")] gatt_mode: Option<crate::ble::WriteMode>,
    ) -> Option<Arc<()>> {
        let owner = self.automation_quick_owner(key, id)?;
        let run = self.automation.runs.get_mut(&key)?;
        run.resident_deadline = Some(deadline);
        #[cfg(feature = "ble-native")]
        {
            run.resident_gatt_mode = gatt_mode;
        }
        self.automation.timer_changed();
        Some(owner)
    }

    pub fn automation_sequence(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Route,
        steps: &[Step],
        now: Instant,
    ) -> Result<RunId, String> {
        let mut ops = Vec::new();
        let mut compiled = HashMap::new();
        for s in compile_sequence(steps)? {
            ops.push(match s {
                Step::Send(bytes) => Op::Send(bytes.into()),
                Step::Wait(ms) => Op::Wait(Duration::from_millis(ms)),
                Step::Expect {
                    mode,
                    pattern,
                    timeout_ms,
                } => {
                    let key = (mode, pattern);
                    if !compiled.contains_key(&key) {
                        if compiled.len() >= 128 {
                            return Err("too many expressions".into());
                        }
                        compiled.insert(key.clone(), Matcher::new(&key.0, &key.1)?);
                    }
                    Op::Expect(compiled[&key].clone(), Duration::from_millis(timeout_ms))
                }
                _ => return Err("invalid expansion".into()),
            })
        }
        let rx = ops
            .iter()
            .any(|op| matches!(op, Op::Expect(..)))
            .then_some(rx);
        self.install(key, request, rx, Plan::Sequence(ops), now)
    }
    pub fn automation_reply(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Route,
        rules: &[ReplyRule],
        now: Instant,
    ) -> Result<RunId, String> {
        let responder = Responder::new(rules)?;
        self.install(key, request, Some(rx), Plan::Reply(responder), now)
    }
    /// Reserve all routes for a script as a single operation, in caller order.
    /// Nothing can fail after preflight and no transport is opened or written.
    pub fn automation_external_batch(
        &mut self,
        batch: Vec<(SessionKey, SendRequest, Route)>,
        now: Instant,
    ) -> Result<Vec<ExternalHost>, String> {
        if !(1..=8).contains(&batch.len()) {
            return Err("invalid device count".into());
        }
        self.automation
            .next
            .checked_add(batch.len() as u64)
            .ok_or("run counter exhausted")?;
        for (i, (key, request, rx)) in batch.iter().enumerate() {
            if batch[..i].iter().any(|(other, _, _)| other == key) {
                return Err("duplicate device".into());
            }
            if !self.automation_ready(*key) || self.automation.active(*key) {
                return Err("session closed or busy".into());
            }
            self.automation_check_routes(*key, &request.route, Some(rx))?;
        }
        let mut hosts = Vec::with_capacity(batch.len());
        for (key, request, rx) in batch {
            let (bridge, mut host) = Bridge::for_route(key, &request.route, &rx, now);
            #[cfg(feature = "ble-native")]
            if let Route::Gatt { .. } = request.route
                && let Some(channel) = self
                    .ble_channels(key)
                    .into_iter()
                    .find(|channel| Route::from(channel.path) == request.route)
            {
                host.set_ble_tx_capabilities(channel.write, channel.write_without_response);
            }
            host.protocol_state.current_cursor = self.automation_protocol_cursor(key);
            self.automation.next += 1;
            self.install_reserved(
                key,
                request,
                Some(rx),
                Plan::External(Box::new(bridge)),
                now,
                self.automation.next,
            );
            hosts.push(host);
        }
        Ok(hosts)
    }

    pub fn automation_external(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Route,
        now: Instant,
    ) -> Result<(RunId, ExternalHost), String> {
        let (b, mut host) = Bridge::new();
        host.protocol_state.current_cursor = self.automation_protocol_cursor(key);
        let id = self.install(key, request, Some(rx), Plan::External(Box::new(b)), now)?;
        Ok((id, host))
    }
    pub(crate) fn grant_lua_serial_config(
        &mut self,
        key: SessionKey,
        host: &ExternalHost,
    ) -> Result<(), &'static str> {
        let run = self
            .automation
            .runs
            .get(&key)
            .filter(|r| r.snap.state == Running)
            .ok_or("permission denied")?;
        let Plan::External(bridge) = &run.plan else {
            return Err("permission denied");
        };
        bridge.grant_serial_config(host)
    }

    #[cfg(feature = "ble-native")]
    pub(crate) fn grant_lua_ble_protocol(
        &self,
        key: SessionKey,
        tx: &Route,
        rx: &Route,
        host: &ExternalHost,
    ) -> Result<(), &'static str> {
        let run = self
            .automation
            .runs
            .get(&key)
            .filter(|r| {
                r.snap.state == Running && &r.request.route == tx && r.rx.as_ref() == Some(rx)
            })
            .ok_or("permission_denied")?;
        let Plan::External(bridge) = &run.plan else {
            return Err("permission_denied");
        };
        bridge.grant_ble_protocol(host)
    }

    #[cfg(all(windows, feature = "ble-native"))]
    pub(crate) fn grant_lua_ble_read(
        &mut self,
        key: SessionKey,
        path: crate::ble::Path,
        host: &ExternalHost,
    ) -> Result<(), &'static str> {
        let run = self
            .automation
            .runs
            .get(&key)
            .filter(|r| r.snap.state == Running && r.rx.as_ref() == Some(&path.into()))
            .ok_or("permission_denied")?;
        let Plan::External(b) = &run.plan else {
            return Err("permission_denied");
        };
        b.grant_ble_read(path, host)
    }

    pub(crate) fn grant_lua_mqtt_control(
        &mut self,
        key: SessionKey,
        topic: &str,
        host: &mut ExternalHost,
    ) -> Result<(), &'static str> {
        if topic.is_empty()
            || topic.contains(['\0', '#', '+'])
            || topic.starts_with("$share/")
            || topic.starts_with("$queue/")
        {
            return Err("permission_denied");
        }
        let retire = self
            .lua_mqtt_control_retire(key)
            .ok_or("permission_denied")?;
        let run = self
            .automation
            .runs
            .get_mut(&key)
            .filter(|r| {
                r.snap.state == Running && matches!(&r.rx, Some(Route::Topic(rx)) if rx == topic)
            })
            .ok_or("permission_denied")?;
        let Plan::External(bridge) = &mut run.plan else {
            return Err("permission_denied");
        };
        bridge.grant_mqtt_control(topic, host, retire)
    }

    // Capture before the first pump, so dev:next_frame() cannot miss frames
    // arriving between script admission and its first call.
    fn automation_protocol_cursor(&self, key: SessionKey) -> Option<u64> {
        let binding = self.stream_binding(key.session_id).ok()?;
        Some(self.protocol_summary(binding).ok()?.records)
    }
    pub fn automation_snapshot(&self, key: SessionKey) -> Option<AutomationSnapshot> {
        self.automation.runs.get(&key).map(|r| r.snap.clone())
    }
    pub fn automation_pause(&mut self, key: SessionKey, id: RunId, now: Instant) -> bool {
        let Some(r) = self.automation.runs.get_mut(&key).filter(|r| {
            r.snap.id == id && r.snap.state == Running && !matches!(r.plan, Plan::External(_))
        }) else {
            return false;
        };
        r.paused = Some(now);
        r.snap.state = Paused;
        if let Plan::Reply(s) = &mut r.plan {
            s.queue.clear();
            s.buf.clear();
        }
        if r.is_timer() {
            self.automation.timer_changed();
        }
        true
    }
    pub fn automation_resume(&mut self, key: SessionKey, id: RunId, now: Instant) -> bool {
        let Some(r) = self
            .automation
            .runs
            .get_mut(&key)
            .filter(|r| r.snap.id == id && r.snap.state == Paused)
        else {
            return false;
        };
        if let Some(t) = r.paused.take() {
            let delta = now.saturating_duration_since(t);
            r.due += delta;
            if let Some(end) = r.expect_until.as_mut() {
                *end += delta
            }
        }
        r.snap.state = Running;
        r.watermark = now;
        if r.is_timer() {
            self.automation.timer_changed();
        }
        true
    }
    pub fn automation_stop(&mut self, key: SessionKey, id: RunId, _now: Instant) -> bool {
        let Some(r) = self
            .automation
            .runs
            .get_mut(&key)
            .filter(|r| r.snap.id == id && r.snap.active())
        else {
            return false;
        };
        let timer = r.is_timer();
        let protocol = if let Plan::External(b) = &mut r.plan {
            b.cancel.store(true, Ordering::Release);
            b.protocol.take()
        } else {
            None
        };
        if r.snap.pending.is_some() {
            r.snap.state = Stopping
        } else {
            r.finish(Stopped)
        }
        if timer {
            self.automation.timer_changed();
        }
        if let Some(call) = protocol {
            call.cancel(self);
        }
        true
    }

    /// Install exactly one consumer and recompute the deadline after every wake.
    pub fn take_automation_timer_wake(&mut self) -> Option<flume::Receiver<()>> {
        self.automation.timer_wake.take()
    }

    /// Only periodic timers, including the timeout of an already-admitted write.
    pub fn automation_timer_next_wake(&self) -> Option<Instant> {
        self.automation.timer_next_wake()
    }

    pub fn automation_tick_timers(&mut self, now: Instant) -> bool {
        self.automation_tick_kind(now, Some(true))
    }

    pub fn automation_tick_non_timers(&mut self, now: Instant) -> bool {
        self.reap_lua_connections();
        let listeners_changed = self.reap_lua_tcp_listeners();
        let orphan_changed = self.automation.reap_orphaned_timers();
        self.automation_tick_kind(now, Some(false)) || orphan_changed || listeners_changed
    }

    pub fn automation_tick(&mut self, now: Instant) -> bool {
        self.automation_tick_kind(now, None)
    }

    fn automation_tick_kind(&mut self, now: Instant, timer: Option<bool>) -> bool {
        let keys: Vec<_> = self
            .automation
            .runs
            .iter()
            .filter(|(_, r)| r.snap.active() && timer.is_none_or(|timer| timer == r.is_timer()))
            .map(|(k, _)| *k)
            .collect();
        let mut changed = false;
        for key in &keys {
            // Exclusive mutable borrow: callbacks cannot run while we submit. This allows
            // automation to use the same transaction checks without rejecting its own write.
            let mut r = self.automation.runs.remove(key).unwrap();
            let before = (timer == Some(true)).then(|| r.snap.clone());
            if !self
                .live_session(*key)
                .is_some_and(|s| s.state == crate::TransportState::Open)
            {
                r.fail("session changed", None);
            } else {
                if r.snap.state != Stopping {
                    // Only an invocation from this exact session, route and request may
                    // progress its own pending command or multi-step factory transaction.
                    let owns_protocol =
                        matches!(&r.plan,Plan::External(b) if b.owns_protocol(self,r.binding));
                    // A private BLE read reserves its own L0 slot; it never
                    // authorizes an unrelated exclusive GATT/OTA lease.
                    if (!self.automation_ready(*key) && !owns_protocol)
                        || r.binding != self.stream_binding(key.session_id).ok()
                    {
                        r.fail_after_write("session changed", Some(Reason::Mismatch));
                    } else {
                        let rx = if matches!(&r.plan, Plan::External(b)
                            if b.keeps_unsubscribed_mqtt_route(r.rx.as_ref()))
                            && self.lua_mqtt_control_owned(*key)
                        {
                            None
                        } else {
                            r.rx.as_ref()
                        };
                        if let Err(e) = self.automation_check_routes(*key, &r.request.route, rx) {
                            r.fail_after_write(&e, Some(Reason::Invalid));
                        }
                    }
                }
                if r.snap.state == Running
                    && let Plan::External(b) = &mut r.plan
                {
                    let progress = b
                        .poll_protocol(self, *key, &mut r.binding, &r.request.route, r.rx.as_ref())
                        .and_then(|()| b.poll_serial(self, *key))
                        .and_then(|()| b.poll_mqtt(self, *key, now));
                    #[cfg(all(windows, feature = "ble-native"))]
                    let progress = progress.and_then(|()| b.poll_ble_read(self, *key));
                    if let Err(e) = progress {
                        r.fail(&e, None);
                    }
                }
                match r.poll(now) {
                    Ok(true) => {
                        let options = match &mut r.plan {
                            Plan::External(bridge) => {
                                bridge.check().map(|()| bridge.take_write_options())
                            }
                            _ => Ok(None),
                        };
                        let sent = options.and_then(|options| {
                            let mut request = r.request.clone();
                            match options {
                                Some(external::ExplicitWrite::Mqtt(qos, retain)) => {
                                    request.retain = retain;
                                    self.execute(*key, crate::Control::MqttPublish(request, qos))
                                }
                                #[cfg(feature = "ble-native")]
                                Some(external::ExplicitWrite::Gatt(mode)) => {
                                    self.execute(*key, crate::Control::GattWrite(request, mode))
                                }
                                #[cfg(feature = "ble-native")]
                                None if r.resident_gatt_mode.is_some() => self.execute(
                                    *key,
                                    crate::Control::GattWrite(
                                        request,
                                        r.resident_gatt_mode.unwrap(),
                                    ),
                                ),
                                None => self.send_request(*key, request),
                            }
                            .map_err(|e| e.to_string())
                        });
                        match sent {
                            Ok(id) => {
                                r.snap.pending = Some((id, now + TIMEOUT));
                                r.last_sent = Some(now);
                                r.snap.submitted += 1
                            }
                            Err(e) => r.fail(&e, None),
                        }
                    }
                    Ok(false) => {}
                    Err(e) => r.fail(&e.message, Some(e.reason)),
                }
            }
            changed |= before.is_some_and(|before| before != r.snap);
            self.automation.runs.insert(*key, r);
        }
        if timer == Some(true) {
            changed
        } else {
            !keys.is_empty()
        }
    }
}

struct Responder {
    matchers: Vec<Matcher>,
    rules: Vec<ReplyRule>,
    counts: Vec<u64>,
    due: Vec<Option<Instant>>,
    buf: Vec<u8>,
    queue: VecDeque<(Instant, Arc<[u8]>)>,
    last: Option<(Instant, Arc<[u8]>, u8)>,
}
impl Responder {
    fn new(rules: &[ReplyRule]) -> Result<Self, String> {
        if rules.is_empty() || rules.len() > 128 {
            return Err("invalid rule count".into());
        }
        let mut matchers = vec![];
        for r in rules {
            if r.reply.is_empty()
                || r.reply.len() > WINDOW
                || r.delay_ms > 600_000
                || r.cooldown_ms > 600_000
            {
                return Err("invalid rule".into());
            }
            matchers.push(Matcher::new(&r.mode, &r.pattern)?);
        }
        Ok(Self {
            rules: rules.to_vec(),
            matchers,
            counts: vec![0; rules.len()],
            due: vec![None; rules.len()],
            buf: vec![],
            queue: VecDeque::new(),
            last: None,
        })
    }
    fn receive(&mut self, p: &Packet) -> Result<u64, RunFault> {
        if p.boundary != Boundary::Stream {
            self.buf.clear()
        }
        if self.buf.len() + p.payload.len() > WINDOW {
            return Err(RunFault::new("RX overflow", Reason::ResourceLimit));
        }
        self.buf.extend_from_slice(&p.payload);
        let mut hits = 0;
        let mut consumed = 0;
        while let Some((i, range)) = first_match(&self.matchers, &self.buf[consumed..]) {
            consumed += range.end;
            let r = &self.rules[i];
            if self.due[i].is_some_and(|due| p.timestamp < due)
                || r.limit.is_some_and(|cap| self.counts[i] >= cap)
            {
                continue;
            }
            if self.queue.len() >= 64
                || self.queue.iter().map(|(_, v)| v.len()).sum::<usize>() + r.reply.len()
                    > 256 * 1024
            {
                return Err(RunFault::new("reply backlog", Reason::QueueFull));
            }
            if let Some((sent, last, count)) = self.last.as_mut() {
                if p.timestamp.saturating_duration_since(*sent) <= Duration::from_secs(1)
                    && last.as_ref() == p.payload.as_ref()
                    && last.as_ref() == r.reply.as_slice()
                {
                    *count += 1;
                    if *count >= 3 {
                        return Err(RunFault::new("reply loop", Reason::Conflict));
                    }
                } else {
                    *count = 0
                }
            }
            hits += 1;
            self.counts[i] += 1;
            self.due[i] = Some(p.timestamp + Duration::from_millis(r.cooldown_ms));
            let at = p.timestamp + Duration::from_millis(r.delay_ms);
            let n = self.queue.partition_point(|(t, _)| *t <= at);
            self.queue.insert(n, (at, r.reply.clone().into()));
        }
        self.buf.drain(..consumed);
        Ok(hits)
    }
    fn pop(&mut self, now: Instant) -> Option<Arc<[u8]>> {
        if self.queue.front()?.0 > now {
            return None;
        }
        let (_, msg) = self.queue.pop_front()?;
        let count = self
            .last
            .as_ref()
            .filter(|(_, last, _)| last == &msg)
            .map_or(0, |(_, _, n)| *n);
        self.last = Some((now, msg.clone(), count));
        Some(msg)
    }
}

#[cfg(test)]
mod periodic_tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn run(start: Instant, ms: u64) -> Run {
        let every = Duration::from_millis(ms);
        Run {
            key: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            diagnostic: None,
            snap: AutomationSnapshot {
                id: 1,
                state: Running,
                submitted: 0,
                written: 0,
                matched: 0,
                step: 0,
                started_at: start,
                error: None,
                pending: None,
            },
            request: SendRequest::bytes([1]),
            rx: None,
            plan: Plan::Timer { every, count: None },
            due: start + every,
            paused: None,
            owner: None,
            resident_deadline: None,
            #[cfg(feature = "ble-native")]
            resident_gatt_mode: None,
            sequence: None,
            watermark: start,
            inbox: VecDeque::new(),
            expect_until: None,
            last_sent: None,
            binding: None,
        }
    }

    fn tx(timestamp: Instant, id: u64) -> TransportEvent {
        TransportEvent::Data {
            packet: Packet {
                timestamp,
                direction: Direction::Tx,
                route: Route::Default,
                boundary: Boundary::Stream,
                payload: Arc::from([1]),
                retain: false,
                mqtt_qos: None,
            },
            request_id: Some(id),
        }
    }

    #[test]
    fn terminal_automation_incident_is_once_and_keeps_visible_id() {
        let now = Instant::now();
        let mut run = run(now, 100);
        run.snap.pending = Some((77, now));
        run.fail_after_write("lost event", Some(Reason::Mismatch));
        let id = run.diagnostic.expect("incident");
        assert!(run.snap.error.as_ref().unwrap().contains(&id.to_string()));
        run.fail("write timeout", Some(Reason::Timeout));
        assert_eq!(run.diagnostic, Some(id));
        assert!(run.snap.error.as_ref().unwrap().contains(&id.to_string()));
        let mut normal = run_fixture_for_cancel(now);
        normal.finish(Stopped);
        assert!(normal.diagnostic.is_none());
    }
    fn run_fixture_for_cancel(now: Instant) -> Run {
        run(now, 100)
    }

    #[test]
    fn timer_completion_jitter_does_not_shift_phase() {
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let mut manager = Manager::default();
        let mut r = run(start, 100);
        assert!(r.poll(at(start, 100)).unwrap());
        // Emulate successful admission and a matching delayed TX from the real observer.
        r.snap.pending = Some((7, at(start, 1000)));
        r.last_sent = Some(at(start, 100));
        manager.runs.insert(key, r);
        manager.observe(key, 1, &tx(at(start, 104), 7));
        let r = manager.runs.get_mut(&key).unwrap();
        assert!(!r.poll(at(start, 199)).unwrap());
        assert!(r.poll(at(start, 200)).unwrap());
    }

    #[test]
    fn timer_minimum_is_ten_and_not_inherited_from_other_plans() {
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let mut app = AppService::new();
        let start_timer = |app: &mut AppService, ms| {
            app.automation_start(
                key,
                SendRequest::bytes([1]),
                Duration::from_millis(ms),
                None,
                false,
                start,
            )
            .unwrap_err()
        };
        assert_eq!(start_timer(&mut app, 9), "invalid timer");
        // No open session; a valid interval must reach session admission.
        assert_eq!(start_timer(&mut app, 10), "session closed or busy");
        let mut r = run(start, 10);
        r.last_sent = Some(start);
        assert!(r.poll(at(start, 10)).unwrap());
        r.plan = Plan::Once;
        assert!(!r.poll(at(start, 10)).unwrap());
    }

    #[test]
    fn timer_tolerates_small_jitter_but_skips_half_slot_and_long_stalls() {
        let start = Instant::now();
        let mut ordinary = run(start, 100);
        assert!(ordinary.poll(at(start, 101)).unwrap());
        assert_eq!(ordinary.due, at(start, 200));
        assert!(ordinary.poll(at(start, 201)).unwrap());
        assert_eq!(ordinary.due, at(start, 300));

        let mut late = run(start, 100);
        assert!(!late.poll(at(start, 150)).unwrap());
        assert_eq!(late.due, at(start, 200));
        assert!(!late.poll(at(start, 199)).unwrap());
        assert!(late.poll(at(start, 4001)).unwrap());
        assert!(!late.poll(at(start, 4001)).unwrap());
        assert_eq!(late.due, at(start, 4100));

        let mut near_next = run(start, 100);
        assert!(!near_next.poll(at(start, 199)).unwrap());
        assert!(near_next.poll(at(start, 200)).unwrap());
    }

    #[test]
    fn timer_ignores_foreign_ack_skips_while_pending_and_cannot_rearm_after_stop() {
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 2,
        };
        let old = SessionKey { epoch: 1, ..key };
        let mut r = run(start, 100);
        assert!(r.poll(at(start, 100)).unwrap());
        r.snap.pending = Some((7, at(start, 1000)));
        assert!(!r.poll(at(start, 350)).unwrap());
        assert_eq!(r.due, at(start, 200));
        let mut manager = Manager::default();
        manager.runs.insert(key, r);
        manager.observe(old, 1, &tx(at(start, 351), 7));
        manager.observe(key, 1, &tx(at(start, 352), 6));
        assert_eq!(manager.runs[&key].snap.written, 0);
        manager.observe(key, 2, &tx(at(start, 353), 7));
        let r = manager.runs.get_mut(&key).unwrap();
        assert_eq!(r.snap.written, 1);
        assert_eq!(r.due, at(start, 400));
        assert!(!r.poll(at(start, 354)).unwrap());
        assert!(r.poll(at(start, 400)).unwrap());
        r.snap.pending = Some((8, at(start, 1000)));
        r.snap.state = Stopping;
        manager.observe(key, 3, &tx(at(start, 410), 8));
        manager.observe(key, 4, &tx(at(start, 411), 8));
        let r = manager.runs.get_mut(&key).unwrap();
        assert_eq!(r.snap.state, Stopped);
        assert_eq!(r.snap.written, 2);
        assert!(!r.poll(at(start, 900)).unwrap());
    }

    #[test]
    fn timer_ack_at_write_deadline_fails_without_rearming() {
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 2,
        };
        let mut r = run(start, 10);
        assert!(r.poll(at(start, 10)).unwrap());
        r.snap.pending = Some((7, at(start, 100)));
        let mut manager = Manager::default();
        manager.runs.insert(key, r);
        manager.observe(key, 1, &tx(at(start, 100), 7));
        let r = manager.runs.get_mut(&key).unwrap();
        assert_eq!(r.snap.state, Failed);
        assert_eq!(r.snap.written, 0);
        assert!(!r.poll(at(start, 200)).unwrap());
    }

    #[test]
    fn timer_ack_during_pause_preserves_remaining_delay_until_resume() {
        for ack in [150, 200, 260] {
            let start = Instant::now();
            let key = SessionKey {
                session_id: 4,
                epoch: 1,
            };
            let mut app = AppService::new();
            let mut r = run(start, 100);
            assert!(r.poll(at(start, 100)).unwrap());
            r.snap.pending = Some((7, at(start, 1000)));
            app.automation.runs.insert(key, r);
            assert!(app.automation_pause(key, 1, at(start, 110)));
            app.automation.observe(key, 1, &tx(at(start, ack), 7));
            assert_eq!(app.automation.runs[&key].snap.written, 1);
            assert!(app.automation_resume(key, 1, at(start, 300)));
            let r = app.automation.runs.get_mut(&key).unwrap();
            assert_eq!(r.due, at(start, 390), "ACK at {ack}ms");
            assert!(!r.poll(at(start, 389)).unwrap());
            assert!(r.poll(at(start, 390)).unwrap());
        }
    }

    #[test]
    fn paused_timer_can_complete_final_write_or_fail_at_write_deadline() {
        for (ack, expected, written) in [(200, Completed, 1), (1000, Failed, 0)] {
            let start = Instant::now();
            let key = SessionKey {
                session_id: 4,
                epoch: 1,
            };
            let mut app = AppService::new();
            let mut r = run(start, 100);
            r.plan = Plan::Timer {
                every: Duration::from_millis(100),
                count: Some(1),
            };
            assert!(r.poll(at(start, 100)).unwrap());
            r.snap.pending = Some((7, at(start, 1000)));
            app.automation.runs.insert(key, r);
            assert!(app.automation_pause(key, 1, at(start, 110)));
            app.automation.observe(key, 1, &tx(at(start, ack), 7));
            assert!(!app.automation_resume(key, 1, at(start, 1100)));
            let r = app.automation.runs.get_mut(&key).unwrap();
            assert_eq!((r.snap.state, r.snap.written), (expected, written));
            assert!(!r.poll(at(start, 1100)).unwrap());
        }
    }

    #[test]
    fn timer_wake_is_single_consumer_and_coalesces_paired_lifecycle_actions() {
        let mut app = AppService::new();
        let wake = app.take_automation_timer_wake().unwrap();
        assert!(app.take_automation_timer_wake().is_none());
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        app.automation.runs.insert(key, run(start, 100));
        assert_eq!(app.automation_timer_next_wake(), Some(at(start, 100)));
        assert!(app.automation_pause(key, 1, at(start, 20)));
        assert_eq!(app.automation_timer_next_wake(), None);
        assert!(app.automation_resume(key, 1, at(start, 50)));
        assert_eq!(app.automation_timer_next_wake(), Some(at(start, 130)));
        assert_eq!(wake.try_recv(), Ok(()));
        assert!(wake.try_recv().is_err());
        assert!(app.automation_stop(key, 1, at(start, 51)));
        assert_eq!(app.automation_timer_next_wake(), None);
        assert_eq!(wake.try_recv(), Ok(()));
    }

    #[test]
    fn timer_wake_tracks_only_current_write_and_keeps_paused_timeout() {
        let mut app = AppService::new();
        let wake = app.take_automation_timer_wake().unwrap();
        let start = Instant::now();
        let key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let mut current = run(start, 100);
        current.snap.pending = Some((7, at(start, 300)));
        app.automation.runs.insert(key, current);
        assert!(app.automation_pause(key, 1, at(start, 10)));
        assert_eq!(wake.try_recv(), Ok(()));
        assert_eq!(app.automation_timer_next_wake(), Some(at(start, 300)));
        app.automation.observe(key, 1, &tx(at(start, 11), 6));
        assert!(wake.try_recv().is_err());
        app.automation.observe(key, 2, &tx(at(start, 12), 7));
        assert_eq!(wake.try_recv(), Ok(()));
        assert_eq!(app.automation_timer_next_wake(), None);
        assert!(app.automation_resume(key, 1, at(start, 20)));
        assert_eq!(wake.try_recv(), Ok(()));
        app.automation.disconnected(key.session_id);
        assert_eq!(wake.try_recv(), Ok(()));
        assert_eq!(app.automation_timer_next_wake(), None);
    }

    #[test]
    fn filtered_automation_ticks_do_not_advance_wrong_plan_or_self_notify() {
        let mut app = AppService::new();
        let wake = app.take_automation_timer_wake().unwrap();
        let start = Instant::now();
        let timer_key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let once_key = SessionKey {
            session_id: 5,
            epoch: 1,
        };
        app.automation.runs.insert(timer_key, run(start, 100));
        let mut once = run(start, 100);
        once.plan = Plan::Once;
        app.automation.runs.insert(once_key, once);
        // These pure sessions have no backing hardware. The selected run
        // fails within its own tick; the unselected run is left untouched.
        assert!(app.automation_tick_non_timers(at(start, 101)));
        assert_eq!(app.automation.runs[&once_key].snap.state, Failed);
        assert_eq!(app.automation.runs[&timer_key].snap.state, Running);
        assert!(app.automation_tick_timers(at(start, 101)));
        assert_eq!(app.automation.runs[&timer_key].snap.state, Failed);
        assert!(wake.try_recv().is_err());
    }

    #[test]
    fn timer_tick_does_not_report_change_when_a_pending_write_is_untouched() {
        let mut app = AppService::new();
        let key = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let start = Instant::now();
        assert!(!app.automation_tick_timers(start));
        let mut r = run(start, 100);
        r.snap.pending = Some((7, at(start, 300)));
        // The core timer reducer's internal deadline is not a visible snapshot
        // change. A fake run with no transport cannot tick dispatch safely.
        let before = r.snap.clone();
        assert!(!r.poll(at(start, 150)).unwrap());
        assert_eq!(r.snap, before);
        r.snap.pending = None;
        let before = r.snap.clone();
        assert!(!r.poll(at(start, 150)).unwrap());
        assert_eq!(r.due, at(start, 200));
        assert_eq!(r.snap, before);
        app.automation.runs.insert(key, r);
        // Losing the backing session is visible, and only reported once.
        assert!(app.automation_tick_timers(at(start, 150)));
        assert!(!app.automation_tick_timers(at(start, 151)));
    }

    #[test]
    fn slow_tick_reaps_quick_orphans_but_never_dispatches_a_live_timer() {
        let mut app = AppService::new();
        let wake = app.take_automation_timer_wake().unwrap();
        let start = Instant::now();
        let lost = SessionKey {
            session_id: 4,
            epoch: 1,
        };
        let paused = SessionKey {
            session_id: 5,
            epoch: 1,
        };
        let pending = SessionKey {
            session_id: 6,
            epoch: 1,
        };
        let live = SessionKey {
            session_id: 7,
            epoch: 1,
        };
        let mut waiting = run(start, 100);
        waiting.snap.pending = Some((9, at(start, 500)));
        let mut pause = run(start, 100);
        pause.snap.state = Paused;
        app.automation.runs.insert(lost, run(start, 10));
        app.automation.runs.insert(paused, pause);
        app.automation.runs.insert(pending, waiting);
        app.automation.runs.insert(live, run(start, 300));
        for key in [lost, paused, pending] {
            drop(app.automation_quick_owner(key, 1).unwrap());
        }
        let _live_owner = app.automation_quick_owner(live, 1).unwrap();
        assert!(app.automation_tick_non_timers(at(start, 400)));
        assert_eq!(app.automation.runs[&lost].snap.state, Stopped);
        assert_eq!(app.automation.runs[&paused].snap.state, Stopped);
        assert_eq!(app.automation.runs[&live].snap.state, Running);
        assert_eq!(app.automation.runs[&live].snap.submitted, 0);
        assert_eq!(app.automation.runs[&pending].snap.state, Stopping);
        assert_eq!(
            app.automation.runs[&pending].snap.pending,
            Some((9, at(start, 500)))
        );
        assert_eq!(wake.try_recv(), Ok(()));
        assert!(!app.automation_tick_non_timers(at(start, 401)));
        assert!(wake.try_recv().is_err());
        app.automation.observe(pending, 1, &tx(at(start, 450), 9));
        assert_eq!(app.automation.runs[&pending].snap.state, Stopped);
        assert_eq!(app.automation.runs[&pending].snap.written, 1);
    }
}

#[cfg(test)]
mod external_batch_tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn packet_overflow_keeps_write_owner_until_exact_tx_settles() {
        let mut service = AppService::new();
        let now = Instant::now();
        let key = SessionKey {
            session_id: 42,
            epoch: 2,
        };
        let request_id = 303;
        let route = Route::Topic("janus/packets".into());
        let (bridge, host) = Bridge::for_route(key, &route, &route, now);
        service.install_reserved(
            key,
            SendRequest::topic("janus/packets", Vec::new()),
            Some(route.clone()),
            Plan::External(Box::new(bridge)),
            now,
            1,
        );
        let deadline = now + TIMEOUT;
        let run = service.automation.runs.get_mut(&key).unwrap();
        run.snap.pending = Some((request_id, deadline));
        run.snap.submitted = 1;
        let packet = Packet {
            timestamp: now,
            direction: Direction::Rx,
            boundary: Boundary::Message,
            route,
            payload: vec![0; WINDOW + 1].into(),
            retain: false,
            mqtt_qos: None,
        };
        service.automation.observe(
            key,
            1,
            &TransportEvent::Data {
                packet: packet.clone(),
                request_id: None,
            },
        );

        let snapshot = service.automation_snapshot(key).unwrap();
        assert_eq!(snapshot.state, Stopping);
        assert_eq!(snapshot.pending, Some((request_id, deadline)));
        assert!(service.automation.exclusive(key));
        assert!(host.cancellation().load(Ordering::Acquire));

        let tx = |req| TransportEvent::Data {
            packet: Packet {
                direction: Direction::Tx,
                payload: Arc::from(b"ok".as_slice()),
                ..packet.clone()
            },
            request_id: Some(req),
        };
        service.automation.observe(key, 2, &tx(request_id + 1));
        assert!(service.automation.exclusive(key));
        service.automation.observe(key, 3, &tx(request_id));
        let snapshot = service.automation_snapshot(key).unwrap();
        assert_eq!(snapshot.state, Failed);
        assert_eq!(snapshot.pending, None);
        assert_eq!(snapshot.written, 1);
        assert!(!service.automation.exclusive(key));
    }

    #[test]
    fn external_batch_is_all_or_nothing_and_preserves_order() {
        let mut service = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut open = || {
            let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
            (
                service.session_key(id).unwrap(),
                listener.accept().unwrap().0,
            )
        };
        let (a, _peer_a) = open();
        let (b, _peer_b) = open();
        let route = |key| (key, SendRequest::bytes(vec![]), Route::Default);
        let now = Instant::now();
        let mut invalid = route(b);
        invalid.2 = Route::Topic("wrong".into());
        for batch in [
            vec![],
            vec![route(a), route(a)],
            vec![route(a), invalid],
            vec![route(a); 9],
        ] {
            assert!(service.automation_external_batch(batch, now).is_err());
            assert!(service.automation_snapshot(a).is_none());
            assert!(service.automation_snapshot(b).is_none());
        }
        service.automation.next = u64::MAX - 1;
        assert!(
            service
                .automation_external_batch(vec![route(a), route(b)], now)
                .is_err()
        );
        assert!(service.automation_snapshot(a).is_none());
        service.automation.next = 0;
        let mut handles = service
            .automation_external_batch(vec![route(b), route(a)], now)
            .unwrap();
        assert_eq!(handles.len(), 2);
        assert_eq!(service.automation_snapshot(b).unwrap().id, 1);
        handles[0].finish(Ok(()));
        service.automation_tick(now);
        assert!(!service.automation_snapshot(b).unwrap().active());
        assert!(service.automation_snapshot(a).unwrap().active());
        assert!(
            service
                .automation_external_batch(vec![route(b), route(a)], now)
                .is_err()
        );
        assert_eq!(service.automation_snapshot(b).unwrap().id, 1);
    }
}
