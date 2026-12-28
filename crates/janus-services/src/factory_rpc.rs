//! GH3036 MCU and explicitly requested App factory sequence. Time and typed submission are supplied by
//! the owner of the AppService reservation. A missing result never authorizes App writes.
use crate::{
    GhRpcCommand as Cmd, TypedPhase, TypedStatus,
    factory::{
        FailAction, Item,
        profile::{Chip, Pathway, Profile},
        registers::Table,
    },
    factory_mpt::{Fault, Owner, Recovery, Row},
};

mod app;
const RPC_GAP_MS: u64 = 100;
const RPC_TIMEOUT_MS: u64 = 2_000;
const ENVIRONMENT_MS: u64 = 120_000;
const TEST1: u32 = 0x40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Enter,
    StopAll,
    Identity,
    Collect,
    Evaluate,
    Set,
    Begin,
    List,
    End,
    Start,
    Stop,
    Result,
    Environment,
    Cleanup,
    Exit,
    Finished,
}

#[derive(Debug, serde::Serialize)]
struct Download {
    item: Item,
    sha256: String,
    count: usize,
    #[serde(skip)]
    batches: Vec<Vec<(u16, u16)>>,
}

#[derive(Debug)]
struct Pending {
    id: u64,
    command: &'static str,
    deadline: u64,
}

#[derive(Debug)]
pub struct Run {
    app: Option<app::App>,
    owner: Owner,
    profile: Profile,
    downloads: Vec<Download>,
    phase: Phase,
    index: usize,
    batch: usize,
    rows: Vec<Row>,
    started_unix_ms: u64,
    now: u64,
    item_start: u64,
    next_command: u64,
    wait_until: u64,
    pending: Option<Pending>,
    terminal: Option<Fault>,
    failed_phase: Option<Phase>,
    recovery: Recovery,
    cleanup_error: Option<Fault>,
    last_rejection: Option<Vec<u8>>,
}
impl Run {
    /// Take a bounded, immutable copy of the tables read during preflight.
    /// No directory lookups or implicit fallback to another chip during execution.
    pub fn new(owner: Owner, yaml: &[u8], tables: &[Table]) -> Result<Self, String> {
        Self::build(owner, yaml, tables, false)
    }
    fn build(owner: Owner, yaml: &[u8], tables: &[Table], app: bool) -> Result<Self, String> {
        let profile = Profile::parse(yaml, Chip::Gh3036)?;
        if owner.binding.protocol.id != "gh-rpc"
            || owner.binding.device_id != owner.session.session_id
            || owner.route.is_empty()
            || profile.pathway != Pathway::Probe
            || tables.len() + 2 != profile.steps.len()
        {
            return Err("expected a GH3036 binding and one configuration per measurement".into());
        }
        let mut downloads = vec![];
        for (step, table) in profile.steps.iter().skip(2).zip(tables) {
            if !app && step.thresholds.len() > 20 {
                return Err(format!("{:?} exceeds the FG limit of 20 words", step.item));
            }
            let config = table
                .file
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_ascii_lowercase().ends_with("config"));
            if !config
                || step.item != table.item
                || !(1..=300).contains(&table.count)
                || table.batches().flatten().count() != table.count
                || table.batches().flatten().any(|p| p.0 >= 0xfffe)
            {
                return Err(format!("invalid GH3036 register table for {:?}", step.item));
            }
            downloads.push(Download {
                item: step.item,
                sha256: table.sha256.clone(),
                count: table.count,
                batches: table.batches().map(<[_]>::to_vec).collect(),
            });
        }
        Ok(Self {
            app: app.then(app::App::default),
            owner,
            profile,
            downloads,
            phase: Phase::Enter,
            index: 0,
            batch: 0,
            rows: vec![],
            started_unix_ms: janus_core::time::unix_now_ms(),
            now: 0,
            item_start: 0,
            next_command: 0,
            wait_until: 0,
            pending: None,
            terminal: None,
            failed_phase: None,
            recovery: Recovery::NotEntered,
            cleanup_error: None,
            last_rejection: None,
        })
    }
    /// Secure SEND IDs needed through normal cleanup. FG is a CALL without an invoke.
    pub fn required_invokes(&self) -> usize {
        if self.sample_item().is_some() {
            return 8 + self.downloads[self.index - 2].batches.len();
        }
        if self.is_app() {
            // M2, S0, probe write, four (select, enable, trigger, restore), S0, M0.
            return 21
                + self
                    .downloads
                    .iter()
                    .map(|d| 4 + d.batches.len())
                    .sum::<usize>();
        }
        // M2, S0, FS1, FS2, S0, M0. Additional items need FS, D0, L*, D1 and two S.
        6 + self
            .downloads
            .iter()
            .map(|d| 5 + d.batches.len())
            .sum::<usize>()
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn ui_phase(&self) -> crate::factory_mpt::Phase {
        use crate::factory_mpt::Phase as Ui;
        match self.phase {
            Phase::Enter | Phase::StopAll | Phase::Identity => Ui::Enter,
            Phase::Set | Phase::Begin | Phase::List | Phase::End | Phase::Start => Ui::Start,
            Phase::Collect | Phase::Stop => Ui::Status,
            Phase::Evaluate | Phase::Result => Ui::Result,
            Phase::Environment => Ui::Environment,
            Phase::Cleanup => Ui::Stop,
            Phase::Exit => Ui::Exit,
            Phase::Finished => Ui::Finished,
        }
    }
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub fn fault(&self) -> Option<Fault> {
        self.terminal
            .or_else(|| self.rows.iter().find_map(|r| r.fault))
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
    pub fn engineering_report(&self) -> Option<Vec<u8>> {
        if self.phase != Phase::Finished {
            return None;
        }
        let mut report = serde_json::json!({
            "schema":1, "source":"engineering_rpc_mcu","run_id":self.owner.run_id,
            "started_unix_ms":self.started_unix_ms,"elapsed_ms":self.now,
            "profile":self.profile,"downloads":self.downloads,"rows":self.rows,
            "fault":self.fault(),"failed_phase":self.failed_phase,"recovery":self.recovery,
            "cleanup_error":self.cleanup_error,"last_rejection":self.last_rejection
        });
        if self.is_app() {
            report["source"] = "engineering_rpc_app".into();
            report["measurements"] = serde_json::to_value(self.app_measurements()).ok()?;
        }
        if let Some(item) = self.sample_item() {
            report["source"] = "engineering_rpc_sample".into();
            report["selected_item"] = serde_json::to_value(item).ok()?;
            report["downloads"] = serde_json::json!([self.downloads[self.index - 2]]);
        }
        serde_json::to_vec_pretty(&report).ok()
    }
    fn advance(&mut self, owner: &Owner, now: u64) -> bool {
        if owner != &self.owner || now < self.now || self.phase == Phase::Finished {
            return false;
        }
        self.now = now;
        true
    }
    fn fault_at(&mut self, fault: Fault) {
        self.terminal.get_or_insert(fault);
        self.failed_phase.get_or_insert(self.phase);
    }
    fn uncertain(&mut self, fault: Fault) {
        if matches!(self.phase, Phase::Stop | Phase::Cleanup | Phase::Exit)
            || self.terminal == Some(Fault::Cancelled)
        {
            self.cleanup_error = Some(fault)
        }
        self.fault_at(fault);
        self.recovery = Recovery::Unknown;
        self.phase = Phase::Finished;
        self.pending = None;
    }
    fn cleanup(&mut self, fault: Fault) {
        self.fault_at(fault);
        self.phase = Phase::Cleanup;
    }
    pub fn disconnect(&mut self, owner: &Owner, now: u64) {
        if self.advance(owner, now) {
            self.uncertain(Fault::Disconnected)
        }
    }
    fn expire(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| self.now >= p.deadline)
        {
            self.uncertain(Fault::Transport)
        } else if self.phase == Phase::Environment && self.now >= self.wait_until {
            self.cleanup(Fault::EnvironmentTimeout)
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
        self.phase = if self.is_app() {
            Phase::Begin
        } else {
            Phase::Set
        };
        true
    }
    pub fn cancel(&mut self, owner: &Owner, now: u64) {
        if !self.advance(owner, now) {
            return;
        }
        self.expire();
        if matches!(self.phase, Phase::Finished | Phase::Cleanup | Phase::Exit) {
            return;
        }
        self.fault_at(Fault::Cancelled);
        // Wait for the exact in-flight result. In particular a pending TEST1 start
        // must be accounted for before deciding whether to stop that function.
        if self.pending.is_none() {
            self.cancel_after_reply()
        }
    }
    fn cancel_after_reply(&mut self) {
        match self.phase {
            Phase::Enter => self.phase = Phase::Finished,
            // D0 opened a transaction. Never submit D1 to commit a partial table.
            Phase::List | Phase::End => self.uncertain(Fault::Transport),
            Phase::Identity => self.abort_identity(Fault::Cancelled),
            Phase::Collect | Phase::Stop => {
                self.phase = Phase::Stop;
                self.wait_until = self.now
            }
            Phase::Finished | Phase::Cleanup | Phase::Exit => {}
            _ => self.phase = Phase::Cleanup,
        }
    }
    pub fn poll(&mut self, owner: &Owner, now: u64, submit: impl FnOnce(&Cmd) -> Option<u64>) {
        if !self.advance(owner, now) {
            return;
        }
        self.expire();
        if self.pending.is_some() || now < self.next_command {
            return;
        }
        if self.phase == Phase::Identity && self.app.as_ref().unwrap().poll_expired(now) {
            self.abort_identity(Fault::IdleTimeout);
        }
        let cmd = match self.phase {
            Phase::Identity => self.app.as_ref().unwrap().command(),
            Phase::Enter => Cmd::WorkMode { mode: 2 },
            Phase::StopAll | Phase::Cleanup => Cmd::StopAll,
            Phase::Set => Cmd::FactorySet {
                mode: self.profile.steps[self.index].mode,
            },
            Phase::Begin => Cmd::DownloadBegin,
            Phase::List => Cmd::RegList {
                regs: self.downloads[self.index - 2].batches[self.batch].clone(),
            },
            Phase::End => Cmd::DownloadEnd,
            Phase::Start => Cmd::Switch {
                mask: TEST1,
                on: true,
            },
            Phase::Stop if now >= self.wait_until => Cmd::Switch {
                mask: TEST1,
                on: false,
            },
            Phase::Result if now >= self.wait_until => Cmd::FactoryGet {
                mode: self.profile.steps[self.index].mode,
            },
            Phase::Exit => Cmd::WorkMode { mode: 0 },
            _ => return,
        };
        let Some(id) = submit(&cmd) else {
            if self.phase == Phase::Enter {
                self.fault_at(Fault::Transport);
                self.phase = Phase::Finished;
            } else {
                self.uncertain(Fault::Transport);
            }
            return;
        };
        if self.phase == Phase::Set || self.is_app() && self.phase == Phase::Begin {
            self.item_start = now
        }
        self.pending = Some(Pending {
            id,
            command: cmd.id(),
            deadline: now.saturating_add(RPC_TIMEOUT_MS),
        });
    }
    pub fn observe(&mut self, owner: &Owner, now: u64, status: &TypedStatus) {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| p.id == status.request_id && p.command == status.id)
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
        self.next_command = now.saturating_add(RPC_GAP_MS);
        if status.phase == TypedPhase::Rejected {
            self.last_rejection = status.value.clone();
            // A rejected FS did not open a register transaction or start TEST1.
            // Download errors quarantine the stream at the transaction layer.
            if self.phase == Phase::Identity && !self.app.as_ref().unwrap().restoring() {
                self.abort_identity(Fault::Rejected)
            } else if self.phase == Phase::Set {
                self.cleanup(Fault::Rejected)
            } else {
                self.uncertain(Fault::Rejected)
            }
            return;
        }
        if status.phase != TypedPhase::Matched {
            self.uncertain(Fault::Transport);
            return;
        }
        let Some(data) = status.value.as_deref() else {
            self.uncertain(Fault::InvalidReply);
            return;
        };
        if !matches!(self.phase, Phase::Result | Phase::Identity) && !data.is_empty() {
            self.uncertain(Fault::InvalidReply);
            return;
        }
        match self.phase {
            Phase::Enter => {
                self.recovery = Recovery::Required;
                self.phase = Phase::StopAll
            }
            Phase::StopAll if self.is_app() => {
                self.item_start = now;
                self.phase = Phase::Identity
            }
            Phase::Identity => self.identity_reply(data),
            Phase::StopAll => self.phase = Phase::Set,
            Phase::Set if self.index < 2 => {
                self.phase = Phase::Result;
                self.wait_until = now.saturating_add(if self.index == 0 { 500 } else { 100 });
            }
            Phase::Set => self.phase = Phase::Begin,
            Phase::Begin => {
                self.batch = 0;
                self.phase = Phase::List
            }
            Phase::List => {
                self.batch += 1;
                if self.batch == self.downloads[self.index - 2].batches.len() {
                    self.phase = Phase::End
                }
            }
            Phase::End => self.phase = Phase::Start,
            Phase::Start if self.is_app() => {
                self.phase = Phase::Collect;
                self.wait_until = now.saturating_add(u64::from(
                    self.profile.steps[self.index]
                        .compute
                        .timeout_ms
                        .unwrap_or(10000),
                ));
            }
            Phase::Start => {
                self.phase = Phase::Stop;
                self.wait_until = now.saturating_add(u64::from(
                    self.profile.steps[self.index]
                        .compute
                        .timeout_ms
                        .unwrap_or(3000),
                ));
            }
            Phase::Stop if self.is_app() => self.phase = Phase::Evaluate,
            Phase::Stop => {
                self.phase = Phase::Result;
                self.wait_until = now.saturating_add(1000);
            }
            Phase::Result if self.terminal == Some(Fault::Cancelled) => self.phase = Phase::Cleanup,
            Phase::Result => self.record(data),
            Phase::Cleanup => self.phase = Phase::Exit,
            Phase::Exit => {
                self.phase = Phase::Finished;
                self.recovery = Recovery::Confirmed;
            }
            _ => unreachable!("only command phases own requests"),
        }
        if self.terminal == Some(Fault::Cancelled) {
            self.cancel_after_reply()
        }
    }
    fn record(&mut self, data: &[u8]) {
        let step = &self.profile.steps[self.index];
        let n = step.thresholds.len();
        let uid = step.item == Item::ChipUid;
        let words = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes(*v))
            .collect::<Vec<_>>();
        let expected = if uid { 16 } else { n };
        let valid_len = data.len() == 2 * expected;
        let mut values = vec![None; n];
        if valid_len {
            if uid {
                for (slot, half) in values.iter_mut().zip(words.as_chunks::<8>().0) {
                    *slot = half.iter().any(|&v| v != 0).then_some(1.);
                }
            } else {
                for (slot, &word) in values.iter_mut().zip(&words) {
                    *slot = Some(f64::from(word))
                }
            }
        }
        let Ok(channels) = step.evaluate(&values) else {
            self.cleanup(Fault::InvalidReply);
            return;
        };
        let fault = if data.is_empty() {
            Some(Fault::Unpublished)
        } else if !valid_len {
            Some(Fault::InvalidReply)
        } else if step.item == Item::ChipInit && words != [1] {
            Some(Fault::Initialization)
        } else if uid && words.iter().all(|v| *v == 0) {
            Some(Fault::EmptyUid)
        } else if channels.iter().any(|c| !c.passed) {
            Some(Fault::Threshold)
        } else {
            None
        };
        self.rows.push(Row {
            item: step.item,
            words,
            channels,
            retried: false,
            fault,
            elapsed_ms: self.now.saturating_sub(self.item_start),
        });
        self.next_step(fault)
    }
    fn next_step(&mut self, fault: Option<Fault>) {
        if let Some(f) = fault
            && (f != Fault::Threshold || self.profile.fail_action == FailAction::Stop)
        {
            self.cleanup(f);
            return;
        }
        if self.sample_item().is_some() {
            self.phase = Phase::Cleanup;
            return;
        }
        self.index += 1;
        self.phase = match self.profile.steps.get(self.index) {
            None => Phase::Cleanup,
            Some(step) if step.needs_environment => {
                self.wait_until = self.now.saturating_add(ENVIRONMENT_MS);
                Phase::Environment
            }
            Some(_) if self.is_app() && self.index >= 2 => Phase::Begin,
            Some(_) => Phase::Set,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProtocolDescriptor, SessionKey, StreamBinding, TransportType, factory::registers};
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    const YAML:&[u8]=br#"
project: bench
version: "1"
chip: gh3036
global: {default_operator: lt, fail_action: continue}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise: {enabled: true, mode: 4, channels: 2, global_threshold: {value: 50}}
  ppg_noise: {enabled: true, mode: 8, channels: 16, compute: {timeout_ms: 4200}, global_threshold: {value: 50}}
  lpctr: {enabled: true, mode: 16, channels: 16, global_threshold: {value: 50}}
  lplctr: {enabled: true, mode: 32, channels: 16, global_threshold: {value: 50}}
"#;
    fn owner() -> Owner {
        Owner {
            session: SessionKey {
                session_id: 42,
                epoch: 3,
            },
            binding: StreamBinding {
                device_id: 42,
                transport: TransportType::Tcp,
                generation: 8,
                protocol: ProtocolDescriptor {
                    id: "gh-rpc",
                    version: 1,
                    name: "GH",
                    max_frame_bytes: 240,
                },
            },
            route: "fixture-b".into(),
            run_id: 9,
        }
    }
    fn tables() -> Vec<Table> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "janus-rpc-{}-{}-{}",
            std::process::id(),
            janus_core::time::unix_now_ms(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let mut files = vec![];
        for (name, count) in [
            ("base_noise", 51),
            ("ppg_noise", 1),
            ("lpctr", 50),
            ("lplctr", 300),
        ] {
            let path = dir.join(format!("{name}.ExtConfig"));
            let mut content = String::from("[Register_List]\n");
            for n in 0..count {
                content.push_str(&format!("{{0001,{n:04X}}}\n"));
            }
            fs::write(&path, content).unwrap();
            files.push(path);
        }
        let tables = registers::load(&Profile::parse(YAML, Chip::Gh3036).unwrap(), &dir).unwrap();
        for file in files {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
        tables
    }
    struct Rig {
        run: Run,
        o: Owner,
        now: u64,
        id: u64,
        invokes: usize,
    }
    impl Rig {
        fn new() -> Self {
            let o = owner();
            Self {
                run: Run::new(o.clone(), YAML, &tables()).unwrap(),
                o,
                now: 0,
                id: 0,
                invokes: 0,
            }
        }
        fn issue(&mut self, after: u64, expected: Cmd) -> TypedStatus {
            self.now += after;
            if after > 0 {
                self.run.poll(&self.o, self.now - 1, |_| {
                    panic!("sent early: {expected:?}")
                });
            }
            self.id += 1;
            let mut sent = false;
            self.run.poll(&self.o, self.now, |cmd| {
                assert_eq!(*cmd, expected);
                sent = true;
                self.invokes += usize::from(!cmd.is_call());
                Some(self.id)
            });
            assert!(sent, "not submitted: {expected:?}");
            self.run
                .poll(&self.o, self.now, |_| panic!("duplicate submission"));
            TypedStatus {
                id: expected.id().into(),
                request_id: self.id,
                phase: TypedPhase::Matched,
                elapsed_ms: 0,
                value: Some(vec![]),
            }
        }
        fn send(&mut self, after: u64, expected: Cmd) {
            let reply = self.issue(after, expected);
            self.run.observe(&self.o, self.now, &reply)
        }
        fn result(&mut self, after: u64, mode: u8, words: &[u16]) {
            let mut reply = self.issue(after, Cmd::FactoryGet { mode });
            reply.value = Some(words.iter().flat_map(|v| v.to_le_bytes()).collect());
            self.run.observe(&self.o, self.now, &reply)
        }
        fn enter(&mut self) {
            self.send(0, Cmd::WorkMode { mode: 2 });
            self.send(100, Cmd::StopAll);
            self.send(100, Cmd::FactorySet { mode: 1 });
        }
        fn init(&mut self, uid: &[u16]) {
            self.enter();
            self.result(500, 1, &[1]);
            self.send(100, Cmd::FactorySet { mode: 2 });
            self.result(100, 2, uid);
        }
        fn download(&mut self, mode: u8, count: u16) {
            self.send(100, Cmd::FactorySet { mode });
            self.send(100, Cmd::DownloadBegin);
            let regs = (0..count).map(|n| (1, n)).collect::<Vec<_>>();
            for batch in regs.chunks(50) {
                self.send(
                    100,
                    Cmd::RegList {
                        regs: batch.to_vec(),
                    },
                );
            }
            self.send(100, Cmd::DownloadEnd);
        }
        fn measure(&mut self, mode: u8, count: u16, delay: u64, words: &[u16]) {
            self.download(mode, count);
            self.send(
                100,
                Cmd::Switch {
                    mask: TEST1,
                    on: true,
                },
            );
            self.send(
                delay,
                Cmd::Switch {
                    mask: TEST1,
                    on: false,
                },
            );
            self.result(1000, mode, words);
        }
        fn finish(&mut self) {
            self.send(100, Cmd::StopAll);
            self.send(100, Cmd::WorkMode { mode: 0 });
            assert_eq!(self.run.recovery(), Recovery::Confirmed);
            assert_eq!(self.run.phase(), Phase::Finished);
            self.run
                .poll(&self.o, self.now + 5000, |_| panic!("duplicated cleanup"));
        }
        fn reach_gate(&mut self) {
            self.init(&[1; 16]);
            self.measure(4, 51, 3000, &[1, 2]);
            self.measure(8, 1, 4200, &[2; 16]);
            self.measure(16, 50, 3000, &[3; 16]);
            assert_eq!(self.run.phase(), Phase::Environment)
        }
    }

    #[test]
    fn six_steps_batch_order_waits_exit_and_report() {
        let mut r = Rig::new();
        assert!(r.run.engineering_report().is_none());
        assert!(!r.run.confirm(&r.o, 0));
        r.reach_gate();
        assert!(r.run.confirm(&r.o, r.now));
        assert!(!r.run.confirm(&r.o, r.now));
        r.measure(32, 300, 3000, &[4; 16]);
        r.finish();
        assert_eq!(r.invokes, 36);
        assert_eq!(r.invokes, r.run.required_invokes());
        assert_eq!(r.run.rows().len(), 6);
        assert_eq!(r.run.fault(), None);
        let report: serde_json::Value =
            serde_json::from_slice(&r.run.engineering_report().unwrap()).unwrap();
        assert_eq!(report["source"], "engineering_rpc_mcu");
        assert_eq!(report["downloads"][3]["count"], 300);
        assert_eq!(report["rows"][5]["words"][15], 4);
        assert!(report["downloads"][3].get("batches").is_none());
        assert!(report.get("route").is_none());
    }

    #[test]
    fn uid_halves_and_threshold_results_remain_latched() {
        let mut r = Rig::new();
        let mut uid = [0; 16];
        uid[..8].fill(0xaaaa);
        r.init(&uid);
        assert_eq!(r.run.fault(), Some(Fault::Threshold));
        let row = &r.run.rows()[1];
        assert_eq!(row.words, uid);
        assert!(row.channels[0].passed);
        assert!(!row.channels[1].passed);
        assert_eq!(row.channels[1].value, None);
        r.measure(4, 51, 3000, &[1, 50]);
        r.measure(8, 1, 4200, &[1; 16]);
        assert_eq!(r.run.rows()[2].fault, Some(Fault::Threshold));
        assert_eq!(r.run.rows()[3].fault, None);
        assert_eq!(r.run.fault(), Some(Fault::Threshold));
        for (words, fault) in [
            (vec![0; 16], Fault::EmptyUid),
            (vec![1; 8], Fault::InvalidReply),
        ] {
            let mut r = Rig::new();
            r.init(&words);
            assert_eq!(r.run.fault(), Some(fault));
            r.finish();
        }
    }

    #[test]
    fn empty_short_and_failed_results_never_switch_to_app() {
        for (words, fault) in [
            (vec![], Fault::Unpublished),
            (vec![0], Fault::Initialization),
        ] {
            let mut r = Rig::new();
            r.enter();
            r.result(500, 1, &words);
            r.finish();
            assert_eq!(r.run.fault(), Some(fault));
        }
        for (words, fault) in [
            (vec![], Fault::Unpublished),
            (vec![9], Fault::InvalidReply),
            (vec![9, 9, 9], Fault::InvalidReply),
        ] {
            let mut r = Rig::new();
            r.init(&[1; 16]);
            r.measure(4, 51, 3000, &words);
            r.finish();
            assert_eq!(r.run.fault(), Some(fault));
            assert_eq!(r.run.rows()[2].words, words);
            assert!(
                r.run.rows()[2]
                    .channels
                    .iter()
                    .all(|c| c.value.is_none() && !c.passed)
            );
        }
    }

    #[test]
    fn invalid_owner_tables_or_excess_fg_width_are_rejected_before_start() {
        let mut bad = owner();
        bad.binding.device_id += 1;
        let mut t = tables();
        assert!(Run::new(bad, YAML, &t).is_err());
        assert!(Run::new(owner(), YAML, &t[..3]).is_err());
        let wide = std::str::from_utf8(YAML)
            .unwrap()
            .replace("channels: 16", "channels: 32");
        assert!(Run::new(owner(), wide.as_bytes(), &t).is_err());
        t.swap(0, 1);
        assert!(Run::new(owner(), YAML, &t).is_err());
        t.swap(0, 1);
        t[0].file.set_extension("ini");
        assert!(Run::new(owner(), YAML, &t).is_err());
    }

    #[test]
    fn cancellation_in_flight_waits_then_stops_exactly_once() {
        let mut r = Rig::new();
        r.init(&[1; 16]);
        r.download(4, 51);
        let ack = r.issue(
            100,
            Cmd::Switch {
                mask: TEST1,
                on: true,
            },
        );
        r.run.cancel(&r.o, r.now);
        r.run.poll(&r.o, r.now, |_| panic!());
        r.run.observe(&r.o, r.now, &ack);
        r.run.cancel(&r.o, r.now);
        r.send(
            100,
            Cmd::Switch {
                mask: TEST1,
                on: false,
            },
        );
        r.finish();
        assert_eq!(r.run.fault(), Some(Fault::Cancelled));
    }

    #[test]
    fn canceled_partial_table_and_rejected_end_are_quarantined() {
        for cancel in [true, false] {
            let mut r = Rig::new();
            r.init(&[1; 16]);
            r.send(100, Cmd::FactorySet { mode: 4 });
            r.send(100, Cmd::DownloadBegin);
            r.send(
                100,
                Cmd::RegList {
                    regs: (0..50).map(|i| (1, i)).collect(),
                },
            );
            if cancel {
                r.run.cancel(&r.o, r.now);
                assert_eq!(r.run.fault(), Some(Fault::Cancelled));
            } else {
                r.send(
                    100,
                    Cmd::RegList {
                        regs: vec![(1, 50)],
                    },
                );
                let mut ack = r.issue(100, Cmd::DownloadEnd);
                ack.phase = TypedPhase::Rejected;
                ack.value = Some(vec![3]);
                r.run.observe(&r.o, r.now, &ack);
                assert_eq!(r.run.last_rejection(), Some([3].as_slice()));
                assert_eq!(r.run.fault(), Some(Fault::Rejected));
            }
            assert_eq!(r.run.recovery(), Recovery::Unknown);
            r.run.poll(&r.o, r.now + 5000, |_| panic!("unsafe write"));
        }
    }

    #[test]
    fn stale_owner_and_request_ids_cannot_advance_or_extend_deadlines() {
        let mut r = Rig::new();
        let ack = r.issue(0, Cmd::WorkMode { mode: 2 });
        let mut old = r.o.clone();
        old.session.epoch += 1;
        r.run.cancel(&old, 7000);
        r.run.observe(&old, 7000, &ack);
        let mut wrong = ack.clone();
        wrong.request_id += 1;
        r.run.observe(&r.o, 7000, &wrong);
        assert_eq!(r.run.phase(), Phase::Enter);
        r.run.observe(&r.o, 2000, &ack);
        assert_eq!(r.run.fault(), Some(Fault::Transport));
        assert_eq!(r.run.recovery(), Recovery::Unknown);
        r.run.poll(&r.o, 2010, |_| panic!());
    }

    #[test]
    fn late_environment_confirmation_and_disconnected_exit_keep_both_faults() {
        let mut r = Rig::new();
        r.reach_gate();
        r.now += 120000;
        assert!(!r.run.confirm(&r.o, r.now));
        r.send(0, Cmd::StopAll);
        let ack = r.issue(100, Cmd::WorkMode { mode: 0 });
        r.run.disconnect(&r.o, r.now);
        r.run.observe(&r.o, r.now, &ack);
        assert_eq!(r.run.fault(), Some(Fault::EnvironmentTimeout));
        assert_eq!(r.run.cleanup_error(), Some(Fault::Disconnected));
        assert_eq!(r.run.recovery(), Recovery::Unknown)
    }
}
