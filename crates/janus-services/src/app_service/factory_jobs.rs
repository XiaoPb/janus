//! Local, explicitly started MCU jobs. Never select a route from the active UI tab.
use super::*;
use crate::{
    SessionKey,
    factory_mpt::{Owner, Phase, Recovery, Run},
};
use crate::{
    factory::registers::Table,
    factory_mpt::{Fault, Row},
    factory_rpc,
};
use std::collections::VecDeque;

mod archive;
#[cfg(test)]
mod dual_chip;
mod engineering_csv;
#[cfg(test)]
mod gh3036_app;

enum Mode {
    Mcu,
    Sample(crate::factory::Item),
    // Untagged register FINs cannot prove which eFuse read they belong to.
    #[cfg(test)]
    SyntheticIdentity,
}

/// A bounded, process-local summary of a terminal engineering run. Deliberately
/// excludes the owner route, device session, raw measurements and UID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FactoryHistoryEntry {
    pub run_id: u64,
    pub source: &'static str,
    pub fault: Option<Fault>,
    pub recovery: Recovery,
    pub cleanup_error: Option<Fault>,
    pub rows: usize,
    pub planned_rows: usize,
}

pub enum FactoryTask {
    Mpt(Run),
    Rpc(factory_rpc::Run),
}
impl FactoryTask {
    pub fn phase(&self) -> Phase {
        match self {
            Self::Mpt(r) => r.phase(),
            Self::Rpc(r) => r.ui_phase(),
        }
    }
    pub fn recovery(&self) -> Recovery {
        match self {
            Self::Mpt(r) => r.recovery(),
            Self::Rpc(r) => r.recovery(),
        }
    }
    pub fn fault(&self) -> Option<Fault> {
        match self {
            Self::Mpt(r) => r.fault(),
            Self::Rpc(r) => r.fault(),
        }
    }
    pub fn rows(&self) -> &[Row] {
        match self {
            Self::Mpt(r) => r.rows(),
            Self::Rpc(r) => r.rows(),
        }
    }
    pub fn engineering_report(&self) -> Option<Vec<u8>> {
        match self {
            Self::Mpt(r) => r.engineering_report(),
            Self::Rpc(r) => r.engineering_report(),
        }
    }
    fn disconnect(&mut self, o: &Owner, now: u64) {
        match self {
            Self::Mpt(r) => r.disconnect(o, now),
            Self::Rpc(r) => r.disconnect(o, now),
        }
    }
    fn cancel(&mut self, o: &Owner, now: u64) {
        match self {
            Self::Mpt(r) => r.cancel(o, now),
            Self::Rpc(r) => r.cancel(o, now),
        }
    }
    fn confirm(&mut self, o: &Owner, now: u64) -> bool {
        match self {
            Self::Mpt(r) => r.confirm(o, now),
            Self::Rpc(r) => r.confirm(o, now),
        }
    }
}

struct Job {
    owner: Owner,
    run: FactoryTask,
    started: Instant,
}
impl Job {
    fn elapsed(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}
#[derive(Default)]
pub(super) struct Jobs {
    serial: u64,
    archive_instance: Option<crate::factory::archive::ArchiveInstance>,
    active: HashMap<SessionKey, Job>,
    completed: VecDeque<Job>,
}
impl Jobs {
    pub(super) fn owns(&self, key: SessionKey) -> bool {
        self.active.contains_key(&key)
            || self
                .completed
                .iter()
                .any(|j| j.owner.session == key && j.run.recovery() == Recovery::Unknown)
    }
    pub(super) fn disconnected(&mut self, key: SessionKey) {
        if let Some(mut job) = self.active.remove(&key) {
            job.run.disconnect(&job.owner, job.elapsed());
            self.finish(job);
        }
    }
    fn finish(&mut self, job: Job) {
        if self.completed.len() >= 32 {
            self.completed.pop_front();
        }
        self.completed.push_back(job)
    }
}
impl AppService {
    /// A successful start reserves the current concrete session. The caller
    /// must keep pumping even after cancellation, until the run has finished.
    pub fn start_factory_mcu(
        &mut self,
        binding: StreamBinding,
        yaml: &[u8],
    ) -> Result<Owner, Error> {
        self.reserve_factory(binding, yaml, None, Mode::Mcu)
    }
    pub fn start_factory_rpc(
        &mut self,
        binding: StreamBinding,
        yaml: &[u8],
        tables: &[Table],
    ) -> Result<Owner, Error> {
        self.reserve_factory(binding, yaml, Some(tables), Mode::Mcu)
    }
    /// One explicitly selected measurement on a drained, echo-free link.
    /// No chip initialization, UID claim or fallback from an MCU failure.
    pub fn start_factory_rpc_sample(
        &mut self,
        binding: StreamBinding,
        yaml: &[u8],
        tables: &[Table],
        item: crate::factory::Item,
    ) -> Result<Owner, Error> {
        self.reserve_factory(binding, yaml, Some(tables), Mode::Sample(item))
    }
    fn reserve_factory(
        &mut self,
        binding: StreamBinding,
        yaml: &[u8],
        rpc: Option<&[Table]>,
        mode: Mode,
    ) -> Result<Owner, Error> {
        let busy = || Error::Operation("factory session unavailable".into());
        let session = self.session_key(binding.device_id).ok_or_else(busy)?;
        let compatible = if rpc.is_some() {
            self.can_prepare_gh_rpc(binding)
        } else {
            self.can_prepare_gh3220(binding)
        };
        if !compatible
            || !self.automation_ready(session)
            || self.automation.active(session)
            || self.lua_owns_session(session)
            || self.factory_jobs.owns(session)
            || self.modbus_claimed(session)
        {
            return Err(busy());
        }
        let run_id = self.factory_jobs.serial.checked_add(1).ok_or_else(busy)?;
        let owner = Owner {
            session,
            binding,
            route: self.protocol_route(binding)?,
            run_id,
        };
        self.require_idle_csv(binding.device_id)?;
        let run = if let Some(tables) = rpc {
            let run = match mode {
                Mode::Mcu => factory_rpc::Run::new(owner.clone(), yaml, tables),
                Mode::Sample(item) => {
                    factory_rpc::Run::new_sample(owner.clone(), yaml, tables, item)
                }
                #[cfg(test)]
                Mode::SyntheticIdentity => factory_rpc::Run::new_app(owner.clone(), yaml, tables),
            }
            .map_err(Error::InvalidConfiguration)?;
            let profile = self.bound_profile(binding)?;
            // Validate the whole command set and invoke budget before M2, even
            // on a custom binding that omits later capabilities.
            use crate::GhRpcCommand::*;
            let mut commands = vec![WorkMode { mode: 2 }, StopAll, WorkMode { mode: 0 }];
            if run.sample_item().is_some() {
                commands.push(LinkStatus { kind: 0 });
            } else if run.is_app() {
                commands.extend([
                    LinkStatus { kind: 0 },
                    RegRead {
                        addr: 0x20,
                        count: 1,
                    },
                    RegRead {
                        addr: 0x59e,
                        count: 4,
                    },
                    RegWrite {
                        regs: vec![(0x20, 0x2919)],
                    },
                ]);
            } else {
                commands.extend([FactorySet { mode: 1 }, FactoryGet { mode: 1 }]);
            }
            for cmd in commands {
                janus_protocols::capabilities::preview_gh_rpc(&profile, &cmd, 1)
                    .map_err(Error::InvalidConfiguration)?;
            }
            for table in tables {
                for cmd in [
                    DownloadBegin,
                    DownloadEnd,
                    Switch { mask: 64, on: true },
                    Switch {
                        mask: 64,
                        on: false,
                    },
                ]
                .into_iter()
                .chain(table.batches().map(|batch| RegList {
                    regs: batch.to_vec(),
                })) {
                    janus_protocols::capabilities::preview_gh_rpc(&profile, &cmd, 1)
                        .map_err(Error::InvalidConfiguration)?;
                }
            }
            if self
                .checked_stream(binding)?
                .history
                .transactions
                .rpc_budget()
                < run.required_invokes()
            {
                return Err(Error::Operation(
                    "insufficient RPC invokes; reconnect".into(),
                ));
            }
            self.prepare_gh_rpc(binding, &WorkMode { mode: 2 })?;
            FactoryTask::Rpc(run)
        } else {
            let run = Run::new(owner.clone(), yaml).map_err(Error::InvalidConfiguration)?;
            self.prepare_gh3220(binding, &crate::Gh3220Command::MptEnter)?;
            FactoryTask::Mpt(run)
        };
        let h = &mut self.checked_stream(binding)?.history;
        if h.transactions.blocks_reset()
            || h.transactions.busy()
            || h.last_command
                .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return Err(busy());
        }
        h.transactions.factory_reserved = true;
        self.factory_jobs.serial = run_id;
        self.factory_jobs.active.insert(
            session,
            Job {
                owner: owner.clone(),
                run,
                started: Instant::now(),
            },
        );
        Ok(owner)
    }
    pub fn factory_run(&self, owner: &Owner) -> Option<&Run> {
        match self.factory_task(owner)? {
            FactoryTask::Mpt(r) => Some(r),
            _ => None,
        }
    }
    pub fn factory_rpc_run(&self, owner: &Owner) -> Option<&factory_rpc::Run> {
        match self.factory_task(owner)? {
            FactoryTask::Rpc(r) => Some(r),
            _ => None,
        }
    }
    pub fn factory_task(&self, owner: &Owner) -> Option<&FactoryTask> {
        self.factory_jobs
            .active
            .get(&owner.session)
            .filter(|j| &j.owner == owner)
            .or_else(|| {
                self.factory_jobs
                    .completed
                    .iter()
                    .find(|j| &j.owner == owner)
            })
            .map(|j| &j.run)
    }
    /// Newest-first, already-completed engineering runs only. Does not look
    /// up a device or route, pump I/O, or expose an active run.
    pub fn factory_history(&self) -> Vec<FactoryHistoryEntry> {
        self.factory_jobs
            .completed
            .iter()
            .rev()
            .filter(|job| job.run.phase() == Phase::Finished)
            .map(|job| {
                let (source, planned_rows, cleanup_error) = match &job.run {
                    FactoryTask::Mpt(run) => (
                        "engineering_mpt",
                        run.profile().steps.len(),
                        run.cleanup_error(),
                    ),
                    FactoryTask::Rpc(run) => (
                        if run.sample_item().is_some() {
                            "engineering_rpc_sample"
                        } else if run.is_app() {
                            "engineering_rpc_app"
                        } else {
                            "engineering_rpc_mcu"
                        },
                        run.planned_steps().len(),
                        run.cleanup_error(),
                    ),
                };
                FactoryHistoryEntry {
                    run_id: job.owner.run_id,
                    source,
                    fault: job.run.fault(),
                    recovery: job.run.recovery(),
                    cleanup_error,
                    rows: job.run.rows().len(),
                    planned_rows,
                }
            })
            .collect()
    }

    /// Exact immutable terminal snapshot, even after the originating binding
    /// or connection is gone. A process-local ID cannot address a new run
    /// after eviction; no fallback to the latest or active task.
    pub fn factory_history_report(&self, run_id: u64) -> Option<Vec<u8>> {
        self.factory_jobs
            .completed
            .iter()
            .find(|job| job.owner.run_id == run_id && job.run.phase() == Phase::Finished)?
            .run
            .engineering_report()
    }

    pub fn factory_busy(&self) -> bool {
        !self.factory_jobs.active.is_empty()
    }
    pub fn cancel_factory(&mut self, owner: &Owner) -> bool {
        let Some(j) = self
            .factory_jobs
            .active
            .get_mut(&owner.session)
            .filter(|j| &j.owner == owner)
        else {
            return false;
        };
        j.run.cancel(owner, j.elapsed());
        true
    }
    pub fn confirm_factory_environment(&mut self, owner: &Owner) -> bool {
        let Some(j) = self
            .factory_jobs
            .active
            .get_mut(&owner.session)
            .filter(|j| &j.owner == owner)
        else {
            return false;
        };
        j.run.confirm(owner, j.elapsed())
    }
    pub fn tick_factory_jobs(&mut self) {
        if self.factory_jobs.active.is_empty() {
            return;
        }
        let keys = self.factory_jobs.active.keys().copied().collect::<Vec<_>>();
        for key in keys {
            let Some(mut job) = self.factory_jobs.active.remove(&key) else {
                continue;
            };
            let owner = &job.owner;
            let b = owner.binding;
            if self.session_key(b.device_id) != Some(key)
                || !(self.can_prepare_gh3220(b) || self.can_prepare_gh_rpc(b))
                || self.protocol_route(b).ok().as_ref() != Some(&owner.route)
            {
                job.run.disconnect(owner, job.elapsed())
            } else {
                let now = job.elapsed();
                let status = self.typed_status(b);
                let ready = self.factory_dispatch_ready(b);
                match &mut job.run {
                    FactoryTask::Mpt(run) => {
                        if let Some(status) = status {
                            run.observe(owner, now, &status)
                        }
                        if ready {
                            run.poll(owner, now, |cmd| {
                                self.submit_factory(b, false, |app| app.prepare_gh3220(b, cmd))
                            });
                        }
                    }
                    FactoryTask::Rpc(run) => {
                        if let Some(status) = status {
                            run.observe(owner, now, &status)
                        }
                        use factory_rpc::Phase as Rpc;
                        if run.phase() == Rpc::Collect
                            && let Some(item) = run.app_item()
                        {
                            let state = self
                                .checked_stream(b)
                                .map_err(|_| ())
                                .and_then(|s| s.history.capture_ready(owner, item));
                            run.collected(owner, now, state);
                        }
                        if run.phase() == Rpc::Evaluate {
                            let result = self
                                .checked_stream(b)
                                .ok()
                                .and_then(|s| s.history.retire_capture(owner))
                                .and_then(|a| a.finish().ok());
                            run.evaluated(owner, now, result);
                        }
                        if ready {
                            let mut start = None;
                            run.poll(owner, now, |cmd| {
                                let request =
                                    self.submit_factory(b, true, |app| app.prepare_gh_rpc(b, cmd))?;
                                if matches!(cmd, crate::GhRpcCommand::Switch { mask: 64, on: true })
                                {
                                    start = Some(request);
                                }
                                Some(request)
                            });
                            // Even if arming fails, wait for the exact ACK and stop TEST1.
                            // Already enqueued bytes cannot be rolled back.
                            if let (Some(request), Some(item)) = (start, run.app_item())
                                && let Ok(s) = self.checked_stream(b)
                            {
                                let _ = s.history.arm_capture(owner, item, request, run.profile());
                            }
                        }
                    }
                }
            }
            if job.run.phase() == Phase::Finished {
                if let Ok(s) = self.checked_stream(b) {
                    s.history.retire_capture(owner);
                }
                if job.run.recovery() != Recovery::Unknown
                    && self.session_key(b.device_id) == Some(key)
                    && let Ok(s) = self.checked_stream(b)
                {
                    s.history.transactions.factory_reserved = false
                }
                self.factory_jobs.finish(job)
            } else {
                self.factory_jobs.active.insert(key, job);
            }
        }
    }
    fn submit_factory(
        &mut self,
        b: StreamBinding,
        rpc: bool,
        prepare: impl FnOnce(&mut Self) -> Result<TypedPreview, Error>,
    ) -> Option<u64> {
        // Exclusive borrow: no outside ticket can enter during this call.
        let tx = &mut self.checked_stream(b).ok()?.history.transactions;
        if !tx.factory_reserved {
            return None;
        }
        tx.factory_reserved = false;
        tx.factory_rpc_internal = rpc;
        let sent = prepare(self).and_then(|ticket| self.submit_typed(ticket));
        let tx = &mut self.checked_stream(b).ok()?.history.transactions;
        tx.factory_reserved = true;
        tx.factory_rpc_internal = false;
        sent.ok()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Gh3220Command, factory_mpt::Fault};
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
    };
    pub(super) const PLAN: &[u8] = br#"
project: job
version: "1.1"
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
"#;
    pub(super) fn connect(app: &mut AppService) -> (StreamBinding, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let b = app
            .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        (b, peer)
    }
    fn wait(app: &mut AppService, owner: &Owner) {
        let until = Instant::now() + Duration::from_secs(5);
        while app.factory_run(owner).unwrap().phase() != Phase::Finished {
            assert!(Instant::now() < until);
            app.pump();
            thread::sleep(Duration::from_millis(3))
        }
        app.pump()
    }
    #[test]
    fn rpc_job_preflight_reserves_only_the_selected_binding() {
        let mut app = AppService::new();
        let (b, mut peer) = connect(&mut app);
        let b = app.bind_protocol(b, "gh-rpc", 1, None).unwrap();
        let yaml = std::str::from_utf8(PLAN)
            .unwrap()
            .replace("gh3220", "gh3036")
            .replace("mcu", "probe");
        assert!(app.start_factory_mcu(b, PLAN).is_err());
        assert!(app.start_factory_rpc(b, PLAN, &[]).is_err());
        let owner = app.start_factory_rpc(b, yaml.as_bytes(), &[]).unwrap();
        assert!(app.factory_run(&owner).is_none());
        assert!(app.factory_rpc_run(&owner).is_some());
        assert!(app.send(b.device_id, b"external").is_err());
        assert!(
            app.start_protocol_csv(b, &std::env::temp_dir(), &[6])
                .is_err()
        );
        assert!(app.cancel_factory(&owner));
        app.pump();
        assert_eq!(
            app.factory_task(&owner).unwrap().fault(),
            Some(Fault::Cancelled)
        );
        assert!(app.automation_ready(owner.session));
        let entry = app.factory_history()[0];
        assert_eq!(entry.source, "engineering_rpc_mcu");
        assert_eq!(entry.run_id, owner.run_id);
        assert_eq!(entry.fault, Some(Fault::Cancelled));
        let snapshot = app.factory_history_report(owner.run_id).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(report["source"], entry.source);
        assert_eq!(report["run_id"], owner.run_id);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn engineering_history_retains_completed_snapshots_across_binding_and_disconnect() {
        let mut app = AppService::new();
        let (binding, mut peer) = connect(&mut app);
        let owner = app.start_factory_mcu(binding, PLAN).unwrap();
        assert!(app.factory_history().is_empty());
        assert!(app.factory_history_report(owner.run_id).is_none());
        assert!(app.cancel_factory(&owner));
        app.pump();
        let before = app.factory_history_report(owner.run_id).unwrap();
        let entry = app.factory_history()[0];
        assert_eq!(entry.fault, Some(Fault::Cancelled));
        assert_eq!(entry.recovery, Recovery::NotEntered);
        assert_eq!(entry.source, "engineering_mpt");
        assert_eq!(entry.planned_rows, 2);
        assert_eq!(entry.rows, 0);
        app.disconnect(binding.device_id).unwrap();
        assert_eq!(app.factory_history_report(owner.run_id), Some(before));
        assert_eq!(app.factory_history(), [entry]);
        peer.set_nonblocking(true).unwrap();
        // Cancellation before dispatch and history inspection never sent a command.
        assert!(match peer.read(&mut [0; 1]) {
            Ok(0) => true,
            Err(e) => e.kind() == std::io::ErrorKind::WouldBlock,
            _ => false,
        });
    }

    #[test]
    fn engineering_history_caps_retention_and_rejects_active_or_evicted_ids() {
        let mut app = AppService::new();
        let (binding, mut peer) = connect(&mut app);
        let mut ids = Vec::new();
        for _ in 0..33 {
            let owner = app.start_factory_mcu(binding, PLAN).unwrap();
            ids.push(owner.run_id);
            assert!(app.factory_history_report(owner.run_id).is_none());
            assert!(app.cancel_factory(&owner));
            app.pump();
        }
        let records = app.factory_history();
        assert_eq!(records.len(), 32);
        assert_eq!(
            records.iter().map(|r| r.run_id).collect::<Vec<_>>(),
            ids[1..].iter().rev().copied().collect::<Vec<_>>()
        );
        assert!(app.factory_history_report(ids[0]).is_none());
        for (id, record) in ids[1..].iter().rev().zip(records) {
            let bytes = app.factory_history_report(*id).unwrap();
            let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(report["run_id"], *id);
            assert_eq!(report["source"], record.source);
        }
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn unknown_factory_recovery_blocks_csv_after_history_eviction() {
        let mut app = AppService::new();
        let (binding, mut peer) = connect(&mut app);
        let owner = app.start_factory_mcu(binding, PLAN).unwrap();
        app.pump();
        let mut enter = [0; 6];
        peer.read_exact(&mut enter).unwrap();
        assert_eq!(enter, [170, 17, 16, 1, 7, 196]);
        // No response: physical mode is unknown. Keep the transport open.
        wait(&mut app, &owner);
        assert_eq!(
            app.factory_run(&owner).unwrap().recovery(),
            Recovery::Unknown
        );
        assert!(app.factory_jobs.owns(owner.session));
        assert!(
            app.checked_stream(binding)
                .unwrap()
                .history
                .transactions
                .factory_reserved
        );
        let (other, _other_peer) = connect(&mut app);
        // Evict the unknown report using the normal history retention path.
        for _ in 0..32 {
            let next = app.start_factory_mcu(other, PLAN).unwrap();
            assert!(app.cancel_factory(&next));
            app.pump();
        }
        assert_eq!(app.factory_history().len(), 32);
        assert!(app.factory_history_report(owner.run_id).is_none());
        assert!(!app.factory_jobs.owns(owner.session));
        assert!(
            app.checked_stream(binding)
                .unwrap()
                .history
                .transactions
                .factory_reserved
        );
        assert!(app.send(binding.device_id, b"outside").is_err());
        assert!(app.bind_protocol(binding, "gh-rpc", 1, None).is_err());
        let dir = std::env::temp_dir().join(format!(
            "janus-factory-reserved-{}-{}",
            std::process::id(),
            janus_core::time::unix_now_ms()
        ));
        std::fs::create_dir(&dir).unwrap();
        let attempt = app.start_protocol_csv(binding, &dir, &[0]);
        if attempt.is_ok() {
            app.stop_protocol_csv(binding).unwrap();
        }
        app.start_protocol_csv(other, &dir, &[0]).unwrap();
        app.stop_protocol_csv(other).unwrap();
        app.disconnect(binding.device_id).unwrap();
        app.disconnect(other.device_id).unwrap();
        assert!(
            attempt.is_err(),
            "evicting a report must not release a live reservation"
        );
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn simultaneous_sessions_exclude_external_writes_and_stale_owners() {
        let mut app = AppService::new();
        let (a, mut left) = connect(&mut app);
        let (b, mut right) = connect(&mut app);
        assert!(app.start_factory_mcu(a, b"invalid").is_err());
        assert!(!app.factory_busy());
        let x = app.start_factory_mcu(a, PLAN).unwrap();
        let y = app.start_factory_mcu(b, PLAN).unwrap();
        assert!(app.start_factory_mcu(a, PLAN).is_err());
        assert!(app.send(a.device_id, b"external").is_err());
        assert!(!app.automation_ready(x.session));
        assert!(app.prepare_gh3220(a, &Gh3220Command::MptEnter).is_err());
        assert!(app.bind_protocol(a, "gh-rpc", 1, None).is_err());
        assert!(app.cancel_factory(&x));
        app.pump();
        assert_eq!(app.factory_run(&x).unwrap().fault(), Some(Fault::Cancelled));
        assert!(app.automation_ready(x.session));
        assert!(app.factory_busy());
        let x2 = app.start_factory_mcu(a, PLAN).unwrap();
        assert!(!app.cancel_factory(&x));
        assert!(!app.confirm_factory_environment(&x));
        assert_ne!(x.run_id, x2.run_id);
        assert!(app.cancel_factory(&x2));
        app.pump();
        app.send(a.device_id, b"ok").unwrap();
        let mut bytes = [0; 2];
        left.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
        let mut enter = [0; 6];
        right.read_exact(&mut enter).unwrap();
        assert_eq!(enter, [170, 17, 16, 1, 7, 196]);
        app.disconnect(b.device_id).unwrap();
        assert_eq!(app.factory_run(&y).unwrap().recovery(), Recovery::Unknown);
        assert!(!app.factory_busy())
    }
    #[test]
    fn factory_waits_for_precise_mode_deadline_before_polling_start() {
        let mut app = AppService::new();
        let (b, mut peer) = connect(&mut app);
        let owner = app.start_factory_mcu(b, PLAN).unwrap();
        app.pump();
        let mut wire = [0; 6];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, [170, 17, 16, 1, 7, 196]);
        peer.write_all(&janus_protocols::gh3220::encode_command(16, &[0]).unwrap())
            .unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while app.factory_run(&owner).unwrap().phase() == Phase::Enter {
            assert!(Instant::now() < until);
            app.pump();
            thread::yield_now();
        }
        // Advance just the integer clock so the scheduler reaches its next
        // command while the precise transaction deadline is still in force.
        app.factory_jobs
            .active
            .get_mut(&owner.session)
            .unwrap()
            .started -= Duration::from_millis(300);
        app.tick_factory_jobs();
        assert_eq!(app.factory_run(&owner).unwrap().phase(), Phase::Start);
        assert_eq!(app.factory_run(&owner).unwrap().fault(), None);
        assert!(app.factory_busy());
        while !app.factory_dispatch_ready(b) {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        app.pump();
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(
            wire.to_vec(),
            janus_protocols::gh3220::encode_command(128, &[0]).unwrap()
        );
    }
    pub(super) fn six_items() -> Vec<u8> {
        [
            PLAN,
            br#"
  base_noise: {enabled: true, mode: 4, global_threshold: {value: 2}}
  ppg_noise: {enabled: true, mode: 8, global_threshold: {value: 2}}
  lpctr: {enabled: true, mode: 16, global_threshold: {value: 2}}
  lplctr: {enabled: true, mode: 32, global_threshold: {value: 2}}
"#,
        ]
        .concat()
    }
    pub(super) fn mpt_peer(mut peer: TcpStream, items: usize) -> TcpStream {
        let mut exchange = |op, arg, reply: &[u8]| {
            let mut frame = [0; 6];
            peer.read_exact(&mut frame).unwrap();
            assert_eq!(
                frame.to_vec(),
                janus_protocols::gh3220::encode_command(op, &[arg]).unwrap()
            );
            peer.write_all(&janus_protocols::gh3220::encode_command(op, reply).unwrap())
                .unwrap();
        };
        exchange(0x10, 7, &[0]);
        for (item, n) in [1u8, 16, 4, 24, 24, 24].into_iter().take(items).enumerate() {
            exchange(0x80, item as u8, &[0]);
            exchange(0x83, 0, &[0xff, 0]);
            let mut result = vec![item as u8, n];
            result.extend([1, 0].repeat(n.into()));
            exchange(0x81, 0, &result);
        }
        exchange(0x10, 3, &[0]);
        peer
    }
    #[test]
    fn full_mcu_run_is_command_only_through_environment_and_exit() {
        let yaml = six_items();
        let mut app = AppService::new();
        let (binding, peer) = connect(&mut app);
        let owner = app.start_factory_mcu(binding, &yaml).unwrap();
        assert!(!app.confirm_factory_environment(&owner));
        let worker = thread::spawn(move || mpt_peer(peer, 6));
        let until = Instant::now() + Duration::from_secs(10);
        let mut gates = 0;
        while app.factory_run(&owner).unwrap().phase() != Phase::Finished {
            assert!(Instant::now() < until);
            app.pump();
            let run = app.factory_run(&owner).unwrap();
            if run.phase() == Phase::Environment {
                assert_eq!(run.rows().len(), 5);
                assert!(app.confirm_factory_environment(&owner));
                assert!(!app.confirm_factory_environment(&owner));
                gates += 1;
            }
            thread::sleep(Duration::from_millis(3));
        }
        let mut peer = worker.join().unwrap();
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let run = app.factory_run(&owner).unwrap();
        assert_eq!(gates, 1);
        assert_eq!(
            run.rows().iter().map(|r| r.words.len()).collect::<Vec<_>>(),
            [1, 16, 4, 24, 24, 24]
        );
        assert_eq!(run.recovery(), Recovery::Confirmed);
        assert_eq!(run.fault(), None);
        assert!(app.automation_ready(owner.session));
    }
    #[test]
    fn mcu_sends_only_mpt_commands_and_releases_after_exit() {
        let mut app = AppService::new();
        let (binding, mut peer) = connect(&mut app);
        let owner = app.start_factory_mcu(binding, PLAN).unwrap();
        let worker = thread::spawn(move || {
            for (op, arg, reply) in [
                (16, 7, vec![0]),
                (128, 0, vec![0]),
                (131, 0, vec![255, 0]),
                (129, 0, vec![0, 1, 1, 0]),
                (128, 1, vec![0]),
                (131, 0, vec![255, 0]),
                (129, 0, [vec![1, 16], vec![1; 32]].concat()),
                (16, 3, vec![0]),
            ] {
                let mut bytes = [0; 6];
                peer.read_exact(&mut bytes).unwrap();
                assert_eq!(
                    bytes.to_vec(),
                    janus_protocols::gh3220::encode_command(op, &[arg]).unwrap()
                );
                peer.write_all(&janus_protocols::gh3220::encode_command(op, &reply).unwrap())
                    .unwrap()
            }
            peer
        });
        wait(&mut app, &owner);
        let _peer = worker.join().unwrap();
        let run = app.factory_run(&owner).unwrap();
        assert_eq!(run.rows().len(), 2);
        assert_eq!(run.fault(), None);
        assert_eq!(run.recovery(), Recovery::Confirmed);
        assert!(app.automation_ready(owner.session));
        assert!(!app.factory_busy());
    }
}
