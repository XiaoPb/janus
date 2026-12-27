//! Local, explicitly started MCU jobs. Never select a route from the active UI tab.
use super::*;
use crate::{
    SessionKey,
    factory_mpt::{Owner, Phase, Recovery, Run},
};
use std::collections::VecDeque;

struct Job {
    owner: Owner,
    run: Run,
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
        let busy = || Error::Operation("factory session unavailable".into());
        let session = self.session_key(binding.device_id).ok_or_else(busy)?;
        if !self.can_prepare_gh3220(binding)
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
        let run = Run::new(owner.clone(), yaml).map_err(Error::InvalidConfiguration)?;
        // Check the production profile and the previous mode's settling guard
        // before reserving. No command is submitted during preflight.
        self.prepare_gh3220(binding, &crate::Gh3220Command::MptEnter)?;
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
                || !self.can_prepare_gh3220(b)
                || self.protocol_route(b).ok().as_ref() != Some(&owner.route)
            {
                job.run.disconnect(owner, job.elapsed())
            } else {
                if let Some(status) = self.typed_status(b) {
                    job.run.observe(owner, job.elapsed(), &status)
                }
                job.run.poll(owner, job.elapsed(), |command| {
                    // The exclusive &mut AppService borrow prevents interleaving;
                    // restore the reservation even when preparation or enqueue fails.
                    let tx = &mut self.checked_stream(b).ok()?.history.transactions;
                    if !tx.factory_reserved {
                        return None;
                    }
                    tx.factory_reserved = false;
                    let sent = self
                        .prepare_gh3220(b, command)
                        .and_then(|ticket| self.submit_typed(ticket));
                    self.checked_stream(b)
                        .ok()?
                        .history
                        .transactions
                        .factory_reserved = true;
                    sent.ok()
                });
            }
            if job.run.phase() == Phase::Finished {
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
    const PLAN: &[u8] = br#"
project: job
version: "1.1"
chip: gh3220
compute_mode: mcu
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
"#;
    fn connect(app: &mut AppService) -> (StreamBinding, TcpStream) {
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
    fn full_mcu_run_is_command_only_through_environment_and_exit() {
        let yaml = [
            PLAN,
            br#"
  base_noise: {enabled: true, mode: 4, global_threshold: {value: 2}}
  ppg_noise: {enabled: true, mode: 8, global_threshold: {value: 2}}
  lpctr: {enabled: true, mode: 16, global_threshold: {value: 2}}
  lplctr: {enabled: true, mode: 32, global_threshold: {value: 2}}
"#,
        ]
        .concat();
        let mut app = AppService::new();
        let (binding, mut peer) = connect(&mut app);
        let owner = app.start_factory_mcu(binding, &yaml).unwrap();
        assert!(!app.confirm_factory_environment(&owner));
        let worker = thread::spawn(move || {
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
            for (item, n) in [1u8, 16, 4, 24, 24, 24].into_iter().enumerate() {
                exchange(0x80, item as u8, &[0]);
                exchange(0x83, 0, &[0xff, 0]);
                let mut result = vec![item as u8, n];
                result.extend([1, 0].repeat(n.into()));
                exchange(0x81, 0, &result);
            }
            exchange(0x10, 3, &[0]);
            peer
        });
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
