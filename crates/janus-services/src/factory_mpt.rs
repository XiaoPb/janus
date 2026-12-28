//! GH3220 MCU task transitions. This module never opens or writes a device.
//! A caller holding the device lease must check the exact owner before submission.
use crate::factory::{
    FailAction, Item,
    profile::{Channel, Chip, Pathway, Profile},
};
use crate::{Gh3220Command as Cmd, SessionKey, StreamBinding, TypedPhase, TypedStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub session: SessionKey,
    pub binding: StreamBinding,
    pub route: String,
    pub run_id: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Enter,
    Start,
    Status,
    Result,
    Environment,
    Stop,
    Exit,
    Settling,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Cancelled,
    Disconnected,
    Rejected,
    Transport,
    InvalidReply,
    IdleTimeout,
    Unpublished,
    EnvironmentTimeout,
    Initialization,
    EmptyUid,
    Threshold,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    NotEntered,
    Required,
    Unknown,
    Confirmed,
}
#[derive(Debug, serde::Serialize)]
pub struct Row {
    pub item: Item,
    pub words: Vec<u16>,
    pub channels: Vec<Channel>,
    pub retried: bool,
    pub fault: Option<Fault>,
    pub elapsed_ms: u64,
}
#[derive(Debug)]
pub struct Run {
    started_unix_ms: u64,
    owner: Owner,
    profile: Profile,
    phase: Phase,
    index: usize,
    rows: Vec<Row>,
    now: u64,
    ready: u64,
    deadline: u64,
    started: u64,
    retry: bool,
    pending: Option<(u64, Cmd, u64)>,
    active: bool,
    terminal: Option<Fault>,
    recovery: Recovery,
    cleanup_error: Option<Fault>,
    last_rejection: Option<Vec<u8>>,
}
impl Run {
    pub fn new(owner: Owner, yaml: &[u8]) -> Result<Self, String> {
        let profile = Profile::parse(yaml, Chip::Gh3220)?;
        if owner.binding.protocol.id != "gh-uprotocol"
            || owner.route.is_empty()
            || profile.pathway != Pathway::Mcu
        {
            return Err("a GH3220 MCU binding and route are required".into());
        }
        Ok(Self {
            started_unix_ms: janus_core::time::unix_now_ms(),
            owner,
            profile,
            phase: Phase::Enter,
            index: 0,
            rows: vec![],
            now: 0,
            ready: 0,
            deadline: 0,
            started: 0,
            retry: false,
            pending: None,
            active: false,
            terminal: None,
            recovery: Recovery::NotEntered,
            cleanup_error: None,
            last_rejection: None,
        })
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
    pub fn fault(&self) -> Option<Fault> {
        self.terminal
            .or_else(|| self.rows.iter().find_map(|row| row.fault))
    }
    pub fn recovery(&self) -> Recovery {
        self.recovery
    }
    pub fn cleanup_error(&self) -> Option<Fault> {
        self.cleanup_error
    }
    pub fn last_rejection(&self) -> Option<&[u8]> {
        self.last_rejection.as_deref()
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    /// Snapshot of this run only. No endpoint, credentials or production verdict.
    pub fn engineering_report(&self) -> Option<Vec<u8>> {
        if self.phase != Phase::Finished {
            return None;
        }
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1,
            "source": "engineering_mpt",
            "run_id": self.owner.run_id,
            "started_unix_ms": self.started_unix_ms,
            "elapsed_ms": self.now,
            "profile": self.profile,
            "rows": self.rows,
            "fault": self.fault(),
            "recovery": self.recovery,
            "cleanup_error": self.cleanup_error,
            "last_rejection": self.last_rejection,
        }))
        .ok()
    }
    fn item(&self) -> u8 {
        self.profile.steps[self.index].mode.trailing_zeros() as u8
    }
    fn advance(&mut self, owner: &Owner, now: u64) -> bool {
        if &self.owner != owner || now < self.now || self.phase == Phase::Finished {
            return false;
        }
        self.now = now;
        true
    }
    fn uncertain(&mut self, fault: Fault) {
        if matches!(self.phase, Phase::Stop | Phase::Exit | Phase::Settling) {
            self.cleanup_error = Some(fault)
        }
        self.terminal.get_or_insert(fault);
        self.recovery = Recovery::Unknown;
        self.phase = Phase::Finished;
        self.pending = None;
    }
    fn cleanup(&mut self, fault: Fault) {
        self.terminal.get_or_insert(fault);
        self.phase = if self.active {
            Phase::Stop
        } else {
            Phase::Exit
        };
    }
    pub fn disconnect(&mut self, owner: &Owner, now: u64) {
        if self.advance(owner, now) {
            self.uncertain(Fault::Disconnected)
        }
    }
    pub fn cancel(&mut self, owner: &Owner, now: u64) {
        if !self.advance(owner, now)
            || matches!(self.phase, Phase::Stop | Phase::Exit | Phase::Settling)
        {
            return;
        }
        self.expire();
        if self.phase == Phase::Finished {
            return;
        }
        self.terminal.get_or_insert(Fault::Cancelled);
        if self.pending.is_none() {
            if self.phase == Phase::Enter {
                self.phase = Phase::Finished
            } else {
                self.cleanup(Fault::Cancelled)
            }
        }
    }
    pub fn confirm(&mut self, owner: &Owner, now: u64) -> bool {
        if !self.advance(owner, now) || self.phase != Phase::Environment {
            return false;
        }
        self.expire();
        if self.phase != Phase::Environment {
            return false;
        }
        self.phase = Phase::Start;
        true
    }
    fn expire(&mut self) {
        if let Some((_, _, end)) = &self.pending {
            if self.now >= *end {
                self.uncertain(Fault::Transport)
            }
            return;
        }
        if self.now >= self.deadline {
            match self.phase {
                Phase::Environment => self.cleanup(Fault::EnvironmentTimeout),
                Phase::Status => self.cleanup(Fault::IdleTimeout),
                Phase::Result => self.cleanup(Fault::Unpublished),
                Phase::Settling => {
                    self.phase = Phase::Finished;
                    self.recovery = Recovery::Confirmed
                }
                _ => {}
            }
        }
    }
    /// Submit at most once. The callback must enqueue synchronously through the
    /// service and return its request ID, or None if enqueue was unsuccessful.
    pub fn poll(&mut self, owner: &Owner, now: u64, submit: impl FnOnce(&Cmd) -> Option<u64>) {
        if !self.advance(owner, now) {
            return;
        }
        self.expire();
        if self.pending.is_some() || now < self.ready {
            return;
        }
        let (cmd, timeout) = match self.phase {
            Phase::Enter => (Cmd::MptEnter, 2000),
            Phase::Start => (Cmd::MptStart { item: self.item() }, 10000),
            Phase::Status => (Cmd::MptStatus, 1000),
            Phase::Result => (Cmd::MptResult, 1000),
            Phase::Stop => (Cmd::MptStop, 2000),
            Phase::Exit => (Cmd::MptExit, 2000),
            _ => return,
        };
        let Some(id) = submit(&cmd) else {
            self.uncertain(Fault::Transport);
            return;
        };
        if self.phase == Phase::Start && !self.retry {
            self.started = now
        }
        self.pending = Some((id, cmd, now.saturating_add(timeout)));
    }
    pub fn observe(&mut self, owner: &Owner, now: u64, status: &TypedStatus) {
        if &self.owner != owner
            || !self
                .pending
                .as_ref()
                .is_some_and(|(id, cmd, _)| *id == status.request_id && cmd.id() == status.id)
            || !self.advance(owner, now)
        {
            return;
        }
        self.expire();
        if self.pending.is_none()
            || matches!(status.phase, TypedPhase::Queued | TypedPhase::Transmitted)
        {
            return;
        }
        self.pending = None;
        self.ready = now.saturating_add(100);
        if status.phase == TypedPhase::Rejected {
            self.last_rejection = status.value.clone();
            // A valid negative START receipt leaves us inside MPT but with
            // no active measurement. An invalid ACK cannot establish this.
            if self.phase == Phase::Start && matches!(status.value.as_deref(), Some([1..=255])) {
                self.cleanup(Fault::Rejected);
                return;
            }
            if matches!(
                self.phase,
                Phase::Enter | Phase::Stop | Phase::Exit | Phase::Start
            ) {
                self.uncertain(Fault::Rejected)
            } else {
                self.cleanup(Fault::Rejected)
            }
            return;
        }
        if status.phase != TypedPhase::Matched {
            self.uncertain(Fault::Transport);
            return;
        }
        if self.terminal == Some(Fault::Cancelled) && self.phase == Phase::Result {
            self.cleanup(Fault::Cancelled);
            return;
        }
        let data = status.value.as_deref().unwrap_or_default();
        if matches!(
            self.phase,
            Phase::Enter | Phase::Start | Phase::Stop | Phase::Exit
        ) && data != [0]
        {
            self.uncertain(Fault::InvalidReply);
            return;
        }
        match self.phase {
            Phase::Enter => {
                self.recovery = Recovery::Required;
                self.ready = now.saturating_add(300);
                self.phase = Phase::Start;
            }
            Phase::Start => {
                self.active = true;
                self.phase = Phase::Status;
                // Current firmware windows are 0, 1500 or 3000 ms, all below the 12 s floor.
                self.deadline = now.saturating_add(12000);
            }
            Phase::Status if now >= self.deadline => self.cleanup(Fault::IdleTimeout),
            Phase::Status => match data {
                [255, 0] => {
                    self.active = false;
                    self.phase = Phase::Result;
                    self.deadline = now.saturating_add(8000)
                }
                [id, 0 | 1] if *id == self.item() => {}
                _ => self.cleanup(Fault::InvalidReply),
            },
            Phase::Result if now >= self.deadline => self.cleanup(Fault::Unpublished),
            Phase::Result if data != [255, 0] => self.record(data),
            Phase::Stop => {
                self.active = false;
                self.phase = Phase::Exit
            }
            Phase::Exit => {
                self.phase = Phase::Settling;
                self.deadline = now.saturating_add(200)
            }
            _ => {}
        }
        if self.terminal == Some(Fault::Cancelled)
            && !matches!(self.phase, Phase::Settling | Phase::Exit)
        {
            self.cleanup(Fault::Cancelled)
        }
    }
    fn record(&mut self, data: &[u8]) {
        let step = &self.profile.steps[self.index];
        let n = step.thresholds.len();
        if data.len() != 2 + 2 * n || data[0] != self.item() || usize::from(data[1]) != n {
            self.cleanup(Fault::InvalidReply);
            return;
        }
        let words = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes(*v))
            .collect::<Vec<_>>();
        let empty = step.item == Item::ChipUid && words.iter().all(|v| *v == 0);
        if empty && !self.retry {
            self.retry = true;
            self.phase = Phase::Start;
            return;
        }
        let values = words
            .iter()
            .map(|&v| Some(f64::from(v)))
            .collect::<Vec<_>>();
        let Ok(channels) = step.evaluate(&values) else {
            self.cleanup(Fault::InvalidReply);
            return;
        };
        let fault = if empty {
            Some(Fault::EmptyUid)
        } else if step.item == Item::ChipInit && words != [1] {
            Some(Fault::Initialization)
        } else if channels.iter().any(|c| !c.passed) {
            Some(Fault::Threshold)
        } else {
            None
        };
        self.rows.push(Row {
            item: step.item,
            words,
            channels,
            retried: self.retry,
            fault,
            elapsed_ms: self.now - self.started,
        });
        self.retry = false;
        self.index += 1;
        if let Some(f) = fault
            && (f != Fault::Threshold || self.profile.fail_action == FailAction::Stop)
        {
            self.cleanup(f);
            return;
        }
        self.phase = match self.profile.steps.get(self.index) {
            None => Phase::Exit,
            Some(step) if step.needs_environment => {
                self.deadline = self.now.saturating_add(120000);
                Phase::Environment
            }
            Some(_) => Phase::Start,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppService;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::{Duration, Instant},
    };
    const YAML: &[u8] = br#"
project: task
version: "1.1"
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: continue}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, global_threshold: {value: 5}}
  lplctr: {enabled: true, mode: 32, global_threshold: {operator: present}}
"#;
    fn setup() -> (AppService, TcpStream, Owner, Run) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut app = AppService::new();
        let device = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let binding = app
            .bind_protocol(app.stream_binding(device).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        let owner = Owner {
            binding,
            route: app.protocol_route(binding).unwrap(),
            session: app.session_key(device).unwrap(),
            run_id: 1,
        };
        let run = Run::new(owner.clone(), YAML).unwrap();
        (app, peer, owner, run)
    }
    fn reply(cmd: &Cmd, id: u64, data: Vec<u8>) -> TypedStatus {
        TypedStatus {
            id: cmd.id().into(),
            request_id: id,
            phase: TypedPhase::Matched,
            elapsed_ms: 0,
            value: Some(data),
        }
    }
    fn exchange(run: &mut Run, o: &Owner, t: u64, expected: Cmd, data: Vec<u8>) {
        let mut submitted = false;
        run.poll(o, t, |c| {
            assert_eq!(c, &expected);
            submitted = true;
            Some(t)
        });
        assert!(submitted);
        run.observe(o, t, &reply(&expected, t, data))
    }
    fn result(item: u8, n: u8, v: u8) -> Vec<u8> {
        let mut p = vec![item, n];
        for _ in 0..n {
            p.extend([v, 0])
        }
        p
    }
    #[test]
    fn production_loopback_obeys_environment_and_latches_failure() {
        let (mut app, mut peer, o, mut r) = setup();
        let start = Instant::now();
        let now = || start.elapsed().as_millis() as u64;
        let mut item = 0;
        let mut calls = vec![];
        while r.phase() != Phase::Finished {
            assert!(now() < 8000, "{:?}", r.phase());
            app.pump();
            if let Some(s) = app.typed_status(o.binding) {
                r.observe(&o, now(), &s)
            }
            if r.phase() == Phase::Environment {
                r.poll(&o, now(), |_| panic!("missing confirmation"));
                let mut old = o.clone();
                old.run_id += 1;
                assert!(!r.confirm(&old, now()));
                assert!(r.confirm(&o, now()));
                assert!(!r.confirm(&o, now()));
            }
            if !app.factory_dispatch_ready(o.binding) {
                std::thread::sleep(Duration::from_millis(3));
                continue;
            }
            r.poll(&o, now(), |cmd| {
                assert_eq!(app.session_key(o.binding.device_id), Some(o.session));
                assert_eq!(app.protocol_route(o.binding).unwrap(), o.route);
                let ticket = app.prepare_gh3220(o.binding, cmd).unwrap();
                let tx = ticket.bytes().to_vec();
                let id = app.submit_typed(ticket).unwrap();
                let mut bytes = vec![0; tx.len()];
                peer.read_exact(&mut bytes).unwrap();
                assert_eq!(tx, bytes);
                calls.push(bytes[2]);
                let data = match cmd {
                    Cmd::MptEnter | Cmd::MptExit => vec![0],
                    Cmd::MptStart { item: i } => {
                        item = *i;
                        vec![0]
                    }
                    Cmd::MptStatus => vec![255, 0],
                    Cmd::MptResult => result(
                        item,
                        [1, 16, 4, 24, 24, 24][item as usize],
                        if item == 2 { 5 } else { 1 },
                    ),
                    _ => panic!(),
                };
                peer.write_all(&janus_protocols::gh3220::encode_command(tx[2], &data).unwrap())
                    .unwrap();
                Some(id)
            });
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(
            calls,
            [
                16, 128, 131, 129, 128, 131, 129, 128, 131, 129, 128, 131, 129, 16
            ]
        );
        assert_eq!(r.rows().len(), 4);
        assert_eq!(r.rows()[2].fault, Some(Fault::Threshold));
        assert_eq!(r.fault(), Some(Fault::Threshold));
        assert_eq!(r.recovery(), Recovery::Confirmed);
        let report: serde_json::Value =
            serde_json::from_slice(&r.engineering_report().unwrap()).unwrap();
        assert_eq!(report["source"], "engineering_mpt");
        assert_eq!(report["rows"][2]["fault"], "threshold");
        assert_eq!(report["recovery"], "confirmed");
        assert_eq!(report["profile"]["sha256"], r.profile().sha256);
        assert!(report.get("route").is_none());
    }
    #[test]
    fn cancel_pending_start_waits_for_ack_then_stops_once() {
        let (_app, _peer, o, mut r) = setup();
        exchange(&mut r, &o, 0, Cmd::MptEnter, vec![0]);
        r.poll(&o, 299, |_| panic!());
        r.poll(&o, 300, |_| Some(12));
        r.cancel(&o, 301);
        let ack = reply(&Cmd::MptStart { item: 0 }, 12, vec![0]);
        let mut stale = o.clone();
        stale.session.epoch += 1;
        r.observe(&stale, 302, &ack);
        r.observe(&o, 302, &reply(&Cmd::MptStart { item: 0 }, 11, vec![0]));
        r.poll(&o, 303, |_| panic!());
        r.observe(&o, 304, &ack);
        exchange(&mut r, &o, 404, Cmd::MptStop, vec![0]);
        r.cancel(&o, 450);
        exchange(&mut r, &o, 504, Cmd::MptExit, vec![0]);
        r.poll(&o, 704, |_| panic!());
        r.poll(&o, 1000, |_| panic!());
        assert_eq!(r.fault(), Some(Fault::Cancelled));
        assert_eq!(r.recovery(), Recovery::Confirmed);
    }
    #[test]
    fn rejected_start_exits_but_lost_exit_does_not_claim_recovery() {
        let (_app, _peer, o, mut r) = setup();
        assert!(r.engineering_report().is_none());
        exchange(&mut r, &o, 0, Cmd::MptEnter, vec![0]);
        r.poll(&o, 300, |_| Some(8));
        let mut s = reply(&Cmd::MptStart { item: 0 }, 8, vec![55]);
        s.phase = TypedPhase::Rejected;
        r.observe(&o, 301, &s);
        assert_eq!(r.last_rejection(), Some([55].as_slice()));
        r.poll(&o, 401, |cmd| {
            assert_eq!(cmd, &Cmd::MptExit);
            Some(9)
        });
        r.disconnect(&o, 402);
        r.observe(&o, 403, &reply(&Cmd::MptExit, 9, vec![0]));
        r.poll(&o, 1000, |_| panic!());
        assert_eq!(r.fault(), Some(Fault::Rejected));
        assert_eq!(r.cleanup_error(), Some(Fault::Disconnected));
        assert_eq!(r.recovery(), Recovery::Unknown);
        let report: serde_json::Value =
            serde_json::from_slice(&r.engineering_report().unwrap()).unwrap();
        assert_eq!(report["fault"], "rejected");
        assert_eq!(report["last_rejection"][0], 55);
        assert_eq!(report["cleanup_error"], "disconnected");
        assert_eq!(report["recovery"], "unknown");
        assert_eq!(report["rows"].as_array().unwrap().len(), 0);
    }
    #[test]
    fn expired_requests_cannot_trigger_recovery_writes() {
        let (_app, _peer, o, mut r) = setup();
        r.poll(&o, 0, |_| Some(1));
        r.observe(&o, 2000, &reply(&Cmd::MptEnter, 1, vec![0]));
        r.poll(&o, 2010, |_| panic!());
        assert_eq!(r.fault(), Some(Fault::Transport));
        assert_eq!(r.recovery(), Recovery::Unknown);
    }
    #[test]
    fn idle_and_publication_deadlines_do_not_slide() {
        for idle in [true, false] {
            let (_app, _peer, o, mut r) = setup();
            exchange(&mut r, &o, 0, Cmd::MptEnter, vec![0]);
            exchange(&mut r, &o, 300, Cmd::MptStart { item: 0 }, vec![0]);
            if idle {
                exchange(&mut r, &o, 400, Cmd::MptStatus, vec![0, 0]);
                exchange(&mut r, &o, 12300, Cmd::MptStop, vec![0]);
                assert_eq!(r.fault(), Some(Fault::IdleTimeout));
            } else {
                exchange(&mut r, &o, 400, Cmd::MptStatus, vec![255, 0]);
                exchange(&mut r, &o, 500, Cmd::MptResult, vec![255, 0]);
                exchange(&mut r, &o, 8400, Cmd::MptExit, vec![0]);
                assert_eq!(r.fault(), Some(Fault::Unpublished));
            }
        }
    }
    #[test]
    fn uid_retries_once_and_late_environment_confirmation_is_rejected() {
        for valid in [true, false] {
            let (_app, _peer, o, mut r) = setup();
            exchange(&mut r, &o, 0, Cmd::MptEnter, vec![0]);
            let mut t = 300;
            for (item, n, v) in [(0, 1, 1), (1, 16, 0), (1, 16, u8::from(valid)), (2, 4, 2)] {
                exchange(&mut r, &o, t, Cmd::MptStart { item }, vec![0]);
                exchange(&mut r, &o, t + 100, Cmd::MptStatus, vec![255, 0]);
                exchange(&mut r, &o, t + 200, Cmd::MptResult, result(item, n, v));
                t += 300;
                if r.phase() == Phase::Exit {
                    break;
                }
            }
            assert!(r.rows()[1].retried);
            if valid {
                assert_eq!(r.phase(), Phase::Environment);
                assert!(!r.confirm(&o, t + 119900));
                assert_eq!(r.fault(), Some(Fault::EnvironmentTimeout));
            } else {
                assert_eq!(r.fault(), Some(Fault::EmptyUid))
            }
            assert_eq!(r.phase(), Phase::Exit);
        }
    }
}
