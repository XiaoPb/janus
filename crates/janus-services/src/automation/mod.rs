//! Session-owned automation. Only the existing transport pump consumes hardware events.
use crate::{
    AppService, Boundary, Direction, Packet, Route, SendRequest, SessionKey, TransportEvent,
};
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
mod external;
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
#[derive(Clone, Debug)]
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
#[derive(Default)]
pub(crate) struct Manager {
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    rehearsal_owner: Option<Weak<()>>,
    next: u64,
    runs: HashMap<SessionKey, Run>,
}
enum Plan {
    Finished,
    Once,
    Timer { every: Duration, count: Option<u64> },
    Sequence(Vec<Op>),
    Reply(Responder),
    External(Bridge),
}
enum Op {
    Send(Arc<[u8]>),
    Wait(Duration),
    Expect(Matcher, Duration),
}
struct Run {
    snap: AutomationSnapshot,
    request: SendRequest,
    rx: Option<Route>,
    plan: Plan,
    due: Instant,
    paused: Option<Instant>,
    owner: Option<Weak<()>>,
    sequence: Option<u64>,
    watermark: Instant,
    inbox: VecDeque<Vec<u8>>,
    expect_until: Option<Instant>,
    last_sent: Option<Instant>,
    binding: Option<crate::StreamBinding>,
}
impl Manager {
    pub(crate) fn disconnected(&mut self, id: crate::DeviceId) {
        self.runs.retain(|key, _| key.session_id != id);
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
        if matches!(event, TransportEvent::Closed { .. }) {
            self.runs.remove(&key);
            return;
        }
        if let Some(r) = self.runs.get_mut(&key).filter(|r| r.snap.active()) {
            if r.sequence
                .replace(seq)
                .is_some_and(|last| last.wrapping_add(1) != seq)
            {
                r.fail_after_write("lost event");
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
                            r.fail("write timeout");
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
                                r.due = packet.timestamp + *every;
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
                        && !packet.retain =>
                {
                    if let Err(e) = r.receive(packet) {
                        r.fail(&e)
                    }
                }
                TransportEvent::SendFailed { request_id, .. }
                    if r.snap.pending.is_some_and(|(id, _)| id == *request_id) =>
                {
                    r.fail("write failed")
                }
                TransportEvent::Error(_)
                | TransportEvent::Closing
                | TransportEvent::Closed { .. } => r.fail("connection ended"),
                _ => {}
            }
        }
    }
}
impl Run {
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
    fn fail(&mut self, e: &str) {
        self.snap.error = Some(e.to_string());
        self.finish(Failed)
    }
    fn fail_after_write(&mut self, e: &str) {
        if self.snap.pending.is_none() {
            self.fail(e);
        } else {
            self.snap.error = Some(e.into());
            self.snap.state = Stopping;
            if let Plan::External(b) = &self.plan {
                b.cancel.store(true, Ordering::Release);
            }
        }
    }
    fn receive(&mut self, p: &Packet) -> Result<(), String> {
        if self.snap.state != Running {
            return Ok(());
        }
        match &mut self.plan {
            Plan::Once | Plan::Timer { .. } | Plan::Finished => {}
            Plan::External(b) => b.receive(&p.payload)?,
            Plan::Reply(r) => self.snap.matched += r.receive(p)?,
            Plan::Sequence(_) => {
                if self.expect_until.is_some_and(|until| p.timestamp >= until) {
                    return Ok(());
                }
                if self.inbox.len() >= 256
                    || self.inbox.iter().map(Vec::len).sum::<usize>() + p.payload.len() > WINDOW
                {
                    return Err("RX overflow".into());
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
    fn poll(&mut self, now: Instant) -> Result<bool, String> {
        if self.owner.as_ref().is_some_and(|w| w.upgrade().is_none()) {
            self.snap.state = Stopping
        }
        if let Some((_, deadline)) = self.snap.pending {
            if now >= deadline {
                return Err("write timeout".into());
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
            Plan::Once | Plan::Timer { .. } => Ok(true),
            Plan::External(b) => match b.poll()? {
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
                                        return Err("reply timeout".into());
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
                                        return Err("reply timeout".into());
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
        let binding = self.stream_binding(key.session_id).ok();
        self.automation.runs.insert(
            key,
            Run {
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
                sequence: None,
                watermark: now,
                inbox: Default::default(),
                expect_until: None,
                last_sent: None,
                binding,
            },
        );
        Ok(id)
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
        if !(Duration::from_millis(100)..=Duration::from_secs(60)).contains(&every)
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
    pub fn automation_external(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        rx: Route,
        now: Instant,
    ) -> Result<(RunId, ExternalHost), String> {
        let (b, host) = Bridge::new();
        let id = self.install(key, request, Some(rx), Plan::External(b), now)?;
        Ok((id, host))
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
        if let Plan::External(b) = &r.plan {
            b.cancel.store(true, Ordering::Release)
        }
        if r.snap.pending.is_some() {
            r.snap.state = Stopping
        } else {
            r.finish(Stopped)
        }
        true
    }
    pub fn automation_tick(&mut self, now: Instant) -> bool {
        let keys: Vec<_> = self
            .automation
            .runs
            .iter()
            .filter(|(_, r)| r.snap.active())
            .map(|(k, _)| *k)
            .collect();
        for key in &keys {
            // Exclusive mutable borrow: callbacks cannot run while we submit. This allows
            // automation to use the same transaction checks without rejecting its own write.
            let mut r = self.automation.runs.remove(key).unwrap();
            if !self
                .live_session(*key)
                .is_some_and(|s| s.state == crate::TransportState::Open)
            {
                r.fail("session changed");
            } else {
                if r.snap.state != Stopping {
                    if !self.automation_ready(*key)
                        || r.binding != self.stream_binding(key.session_id).ok()
                    {
                        r.fail_after_write("session changed");
                    } else if let Err(e) =
                        self.automation_check_routes(*key, &r.request.route, r.rx.as_ref())
                    {
                        r.fail_after_write(&e);
                    }
                }
                match r.poll(now) {
                    Ok(true) => {
                        if let Plan::External(b) = &r.plan
                            && let Err(reason) = b.check()
                        {
                            r.fail(&reason);
                        } else {
                            match self.send_request(*key, r.request.clone()) {
                                Ok(id) => {
                                    r.snap.pending = Some((id, now + TIMEOUT));
                                    r.last_sent = Some(now);
                                    r.snap.submitted += 1
                                }
                                Err(e) => r.fail(&e.to_string()),
                            }
                        }
                    }
                    Ok(false) => {}
                    Err(e) => r.fail(&e),
                }
            }
            self.automation.runs.insert(*key, r);
        }
        !keys.is_empty()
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
    fn receive(&mut self, p: &Packet) -> Result<u64, String> {
        if p.boundary != Boundary::Stream {
            self.buf.clear()
        }
        if self.buf.len() + p.payload.len() > WINDOW {
            return Err("RX overflow".into());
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
                return Err("reply backlog".into());
            }
            if let Some((sent, last, count)) = self.last.as_mut() {
                if p.timestamp.saturating_duration_since(*sent) <= Duration::from_secs(1)
                    && last.as_ref() == p.payload.as_ref()
                    && last.as_ref() == r.reply.as_slice()
                {
                    *count += 1;
                    if *count >= 3 {
                        return Err("reply loop".into());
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
