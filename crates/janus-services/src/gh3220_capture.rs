//! Offline GH3220 capture replay. This module has no transport, writer or
//! AppService access. The 25 mask and the local 0C history cannot establish
//! exclusive ownership. Fixture evidence must supply that premise separately.

use crate::{
    Gh3220Command as Command, ProtocolCsvStatus, TypedPhase, TypedStatus, factory_mpt::Owner,
};
use janus_protocols::{capabilities::preview_gh3220, function_mask, profile};

#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub mask: u32,
    /// Ordinary mode and slot mask. None means record an existing stream only.
    pub start: Option<(u8, u8)>,
    pub auto_stop: bool,
    pub csv: bool,
    /// Changing live column shape is unsupported without a verified layout.
    pub channels_override: Option<u8>,
}

pub struct Evidence {
    pub owner: Owner,
    /// Synthetic exclusive use of this binding through the entire replay.
    pub exclusive: bool,
    pub drained_echo_free: bool,
    pub csv_idle: bool,
    pub started_mask: Option<u32>,
    pub opened: TypedStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Mode,
    Start,
    Opening,
    Running,
    Stop,
    Finalizing,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Unchanged,
    External,
    ModeChanged,
    Started,
    Stopped,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Rejected,
    Unconfirmed,
    Timeout,
    Recording,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Device(Command),
    OpenCsv(Vec<u8>),
    CloseCsv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    owner: Owner,
    /// Replay-local request ID. It is never encoded on the GH3220 wire.
    pub serial: u64,
    pub action: Action,
}

pub struct OfflineRun {
    owner: Owner,
    plan: Plan,
    functions: Vec<u8>,
    phase: Phase,
    device: Device,
    fault: Option<Fault>,
    csv_fault: bool,
    writer: bool,
    stopping: bool,
    serial: u64,
    now: u64,
    last_command: Option<u64>,
    pending: Option<Request>,
}

impl OfflineRun {
    pub fn new(owner: Owner, plan: Plan, evidence: &Evidence) -> Result<Self, &'static str> {
        let binding = owner.binding;
        let status = &evidence.opened;
        // A replay can issue at most mode, start, open, stop and close.
        if plan.channels_override.is_some() || status.request_id.checked_add(5).is_none() {
            return Err("unsupported layout or exhausted request IDs");
        }
        if owner != evidence.owner
            || owner.run_id == 0
            || owner.route.is_empty()
            || owner.session.session_id != binding.device_id
            || binding.protocol.id != "gh-uprotocol"
            || binding.protocol.version != 1
            || !evidence.exclusive
            || !evidence.drained_echo_free
            || !evidence.csv_idle
            || status.id != "gh3220.opened_func"
            || status.request_id == 0
            || status.phase != TypedPhase::Matched
            || status.elapsed_ms >= 2_000
        {
            return Err("missing capture evidence");
        }
        let Some([_, a, b, c, d]) = status.value.as_deref() else {
            return Err("invalid opened-functions response");
        };
        let opened = u32::from_be_bytes([*a, *b, *c, *d]);
        let (selected, unknown) = function_mask::selected(binding.protocol.id, plan.mask);
        if selected.is_empty()
            || unknown != 0
            || function_mask::selected(binding.protocol.id, opened).1 != 0
        {
            return Err("invalid function selection");
        }
        let profile = profile::builtin(binding.protocol.id).map_err(|_| "invalid profile")?;
        let functions = selected.iter().map(|f| f.id).collect::<Vec<_>>();
        if plan.csv
            && functions
                .iter()
                .any(|id| !profile.functions.iter().any(|f| f.id == *id))
        {
            return Err("missing CSV mapping");
        }
        let (phase, device) = if let Some((mode, slot_en)) = plan.start {
            if opened != 0 || evidence.started_mask.is_some() {
                return Err("device may already be sampling");
            }
            for cmd in [
                Command::WorkMode {
                    mode,
                    mask: plan.mask,
                },
                Command::Start {
                    slot_en,
                    mask: plan.mask,
                },
                Command::Stop { mask: plan.mask },
            ] {
                preview_gh3220(&profile, &cmd).map_err(|_| "unsupported command")?;
            }
            (Phase::Mode, Device::Unchanged)
        } else {
            if plan.auto_stop || !plan.csv || opened & plan.mask != plan.mask {
                return Err("existing sampling may only be recorded");
            }
            (Phase::Opening, Device::External)
        };
        Ok(Self {
            owner,
            plan,
            functions,
            phase,
            device,
            fault: None,
            csv_fault: false,
            writer: false,
            stopping: false,
            serial: status.request_id,
            now: 0,
            last_command: None,
            pending: None,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn device(&self) -> Device {
        self.device
    }
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }
    pub fn csv_failed(&self) -> bool {
        self.csv_fault
    }

    fn advance(&mut self, now: u64) -> bool {
        if now < self.now || self.phase == Phase::Finished {
            return false;
        }
        self.now = now;
        if self.pending_device() && self.last_command.is_some_and(|at| now - at >= 2_000) {
            self.uncertain(Fault::Timeout);
            return false;
        }
        true
    }

    fn pending_device(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|r| matches!(r.action, Action::Device(_)))
    }

    pub fn next(&mut self, owner: &Owner, now: u64) -> Option<Request> {
        if owner != &self.owner || !self.advance(now) || self.pending.is_some() {
            return None;
        }
        let mask = self.plan.mask;
        let action = match self.phase {
            Phase::Mode => Action::Device(Command::WorkMode {
                mode: self.plan.start?.0,
                mask,
            }),
            Phase::Start => Action::Device(Command::Start {
                slot_en: self.plan.start?.1,
                mask,
            }),
            Phase::Stop => Action::Device(Command::Stop { mask }),
            Phase::Opening => Action::OpenCsv(self.functions.clone()),
            Phase::Finalizing => Action::CloseCsv,
            Phase::Running | Phase::Finished => return None,
        };
        if matches!(action, Action::Device(_)) {
            if self.last_command.is_some_and(|at| now - at < 100) {
                return None;
            }
            self.last_command = Some(now);
        }
        self.serial += 1;
        let request = Request {
            owner: owner.clone(),
            serial: self.serial,
            action,
        };
        self.pending = Some(request.clone());
        Some(request)
    }

    pub fn reply(&mut self, request: &Request, now: u64, status: &TypedStatus) -> bool {
        let Action::Device(cmd) = &request.action else {
            return false;
        };
        if self.pending.as_ref() != Some(request)
            || status.id != cmd.id()
            || request.serial != status.request_id
            || !self.advance(now)
        {
            return false;
        }
        match (&status.phase, status.value.as_deref()) {
            (TypedPhase::Queued | TypedPhase::Transmitted, _) => return false,
            (TypedPhase::Matched, Some([0])) => {}
            (TypedPhase::Rejected, Some([1 | 0xff])) => {
                self.pending = None;
                self.fault.get_or_insert(Fault::Rejected);
                if self.phase == Phase::Stop {
                    self.device = Device::Unknown;
                }
                self.finish();
                return true;
            }
            (TypedPhase::TimedOut, _) => {
                self.uncertain(Fault::Timeout);
                return true;
            }
            _ => {
                self.uncertain(Fault::Unconfirmed);
                return true;
            }
        }
        self.pending = None;
        match self.phase {
            Phase::Mode => {
                self.device = Device::ModeChanged;
                self.phase = Phase::Start;
            }
            Phase::Start => {
                self.device = Device::Started;
                self.phase = if self.plan.csv {
                    Phase::Opening
                } else {
                    Phase::Running
                };
            }
            Phase::Stop => self.device = Device::Stopped,
            _ => return false,
        }
        if self.stopping || self.phase == Phase::Stop {
            self.finish();
        }
        true
    }

    pub fn csv_opened(&mut self, request: &Request, success: bool) -> bool {
        if self.pending.as_ref() != Some(request) || self.phase != Phase::Opening {
            return false;
        }
        self.pending = None;
        self.writer = success;
        if !success {
            self.csv_fault = true;
            self.fault.get_or_insert(Fault::Recording);
        }
        if self.stopping || !success {
            self.finish();
        } else {
            self.phase = Phase::Running;
        }
        true
    }

    pub fn stop(&mut self, owner: &Owner) -> bool {
        if owner != &self.owner || self.stopping || self.phase == Phase::Finished {
            return false;
        }
        self.stopping = true;
        if self.pending.is_none() {
            self.finish();
        }
        true
    }

    pub fn disconnect(&mut self, owner: &Owner) {
        if owner != &self.owner || self.phase == Phase::Finished {
            return;
        }
        self.stopping = true;
        self.fault.get_or_insert(Fault::Disconnected);
        if matches!(self.device, Device::Started | Device::ModeChanged) || self.pending_device() {
            self.device = Device::Unknown;
        }
        // An already-issued writer operation must still settle on its own
        // ticket, including a successful open racing the disconnect.
        if self.pending.is_none() || self.pending_device() {
            self.pending = None;
            self.finish();
        }
    }

    fn uncertain(&mut self, fault: Fault) {
        self.pending = None;
        self.device = Device::Unknown;
        self.fault.get_or_insert(fault);
        self.finish();
    }

    fn finish(&mut self) {
        self.stopping = true;
        self.phase = if self.device == Device::Started && (self.plan.auto_stop || self.csv_fault) {
            Phase::Stop
        } else if self.writer {
            Phase::Finalizing
        } else {
            Phase::Finished
        };
    }

    pub fn csv_finished(&mut self, request: &Request, status: &ProtocolCsvStatus) -> bool {
        if self.pending.as_ref() != Some(request)
            || self.phase != Phase::Finalizing
            || !status.finished
            || status.active
            || status.selected != self.functions
        {
            return false;
        }
        self.pending = None;
        self.writer = false;
        self.csv_fault = status.failure.is_some()
            || status.error.is_some()
            || status.publish_failed
            || status.first_gap.is_some()
            || status.unmapped != 0
            || status.missing_function != 0
            || status.queued != status.written
            || status.written != status.synced
            || (status.queued > 0 && status.files.is_empty());
        if self.csv_fault {
            self.fault.get_or_insert(Fault::Recording);
        }
        self.phase = Phase::Finished;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SessionKey, StreamBinding, TransportType};
    use janus_protocols::session::SessionRegistry;

    fn owner() -> Owner {
        Owner {
            session: SessionKey {
                session_id: 1,
                epoch: 3,
            },
            binding: StreamBinding {
                device_id: 1,
                generation: 2,
                transport: TransportType::Tcp,
                protocol: SessionRegistry::descriptor("gh-uprotocol", 1).unwrap(),
            },
            route: "fixture".into(),
            run_id: 42,
        }
    }

    fn evidence() -> Evidence {
        Evidence {
            owner: owner(),
            exclusive: true,
            drained_echo_free: true,
            csv_idle: true,
            started_mask: None,
            opened: TypedStatus {
                id: "gh3220.opened_func".into(),
                request_id: 1,
                elapsed_ms: 0,
                phase: TypedPhase::Matched,
                value: Some(vec![0; 5]),
            },
        }
    }

    fn plan() -> Plan {
        Plan {
            mask: 2,
            start: Some((2, 0)),
            auto_stop: true,
            csv: true,
            channels_override: None,
        }
    }

    fn run() -> OfflineRun {
        OfflineRun::new(owner(), plan(), &evidence()).unwrap()
    }

    fn reply(run: &mut OfflineRun, now: u64, command: Command, phase: TypedPhase) {
        let request = run.next(&owner(), now).unwrap();
        assert_eq!(request.action, Action::Device(command.clone()));
        let status = TypedStatus {
            id: command.id().into(),
            request_id: request.serial,
            elapsed_ms: 1,
            value: Some(vec![u8::from(phase != TypedPhase::Matched)]),
            phase,
        };
        assert!(run.reply(&request, now + 1, &status));
    }

    fn started() -> OfflineRun {
        let mut run = run();
        reply(
            &mut run,
            0,
            Command::WorkMode { mode: 2, mask: 2 },
            TypedPhase::Matched,
        );
        reply(
            &mut run,
            100,
            Command::Start {
                slot_en: 0,
                mask: 2,
            },
            TypedPhase::Matched,
        );
        run
    }

    #[test]
    fn no_idle_inference_from_local_masks_or_unowned_opened_reply() {
        for item in [
            Evidence {
                exclusive: false,
                ..evidence()
            },
            Evidence {
                drained_echo_free: false,
                ..evidence()
            },
            Evidence {
                csv_idle: false,
                ..evidence()
            },
            Evidence {
                started_mask: Some(2),
                ..evidence()
            },
            Evidence {
                opened: TypedStatus {
                    value: Some(vec![0, 0, 0, 0, 2]),
                    ..evidence().opened
                },
                ..evidence()
            },
            Evidence {
                opened: TypedStatus {
                    value: Some(vec![0]),
                    ..evidence().opened
                },
                ..evidence()
            },
            Evidence {
                owner: Owner {
                    run_id: 99,
                    ..owner()
                },
                ..evidence()
            },
        ] {
            assert!(OfflineRun::new(owner(), plan(), &item).is_err());
        }
        for invalid in [
            Plan { mask: 0, ..plan() },
            Plan {
                mask: 1 << 16,
                ..plan()
            },
            Plan {
                start: Some((7, 0)),
                ..plan()
            },
            Plan {
                channels_override: Some(32),
                ..plan()
            },
        ] {
            assert!(OfflineRun::new(owner(), invalid, &evidence()).is_err());
        }
        let mut overflow = evidence();
        overflow.opened.request_id = u64::MAX;
        assert!(OfflineRun::new(owner(), plan(), &overflow).is_err());
    }

    #[test]
    fn stop_racing_start_requires_its_exact_ack_and_ignores_late_replies() {
        let mut run = run();
        reply(
            &mut run,
            0,
            Command::WorkMode { mode: 2, mask: 2 },
            TypedPhase::Matched,
        );
        assert!(run.next(&owner(), 99).is_none());
        let start = run.next(&owner(), 100).unwrap();
        assert!(run.stop(&owner()));
        assert!(!run.stop(&owner()));
        assert!(run.next(&owner(), 120).is_none());
        let mut status = TypedStatus {
            id: "gh3220.start".into(),
            request_id: start.serial,
            elapsed_ms: 35,
            phase: TypedPhase::Matched,
            value: Some(vec![0]),
        };
        let mut stale = start.clone();
        stale.owner.run_id += 1;
        assert!(!run.reply(&stale, 135, &status));
        assert!(run.reply(&start, 135, &status));
        let stop = run.next(&owner(), 200).unwrap();
        assert_eq!(stop.action, Action::Device(Command::Stop { mask: 2 }));
        assert!(!run.reply(&start, 205, &status));
        assert!(!run.reply(&stop, 205, &status));
        status.id = "gh3220.stop".into();
        status.request_id = stop.serial;
        assert!(run.reply(&stop, 205, &status));
        assert_eq!(run.device(), Device::Stopped);
        assert_eq!(run.phase(), Phase::Finished);
    }

    #[test]
    fn timeout_cannot_issue_an_ambiguous_stop_with_the_same_opcode() {
        let mut run = run();
        reply(
            &mut run,
            0,
            Command::WorkMode { mode: 2, mask: 2 },
            TypedPhase::Matched,
        );
        let start = run.next(&owner(), 100).unwrap();
        assert!(run.stop(&owner()));
        assert!(run.next(&owner(), 2100).is_none());
        assert_eq!(run.phase(), Phase::Finished);
        assert_eq!(run.device(), Device::Unknown);
        assert_eq!(run.fault(), Some(Fault::Timeout));
        let late = TypedStatus {
            id: "gh3220.start".into(),
            request_id: start.serial,
            elapsed_ms: 2001,
            phase: TypedPhase::Matched,
            value: Some(vec![0]),
        };
        assert!(!run.reply(&start, 2101, &late));
    }

    #[test]
    fn stop_and_writer_outcomes_are_independent() {
        let mut run = started();
        let open = run.next(&owner(), 101).unwrap();
        assert!(run.csv_opened(&open, true));
        assert!(run.stop(&owner()));
        reply(
            &mut run,
            200,
            Command::Stop { mask: 2 },
            TypedPhase::Rejected,
        );
        let close = run.next(&owner(), 201).unwrap();
        let status = ProtocolCsvStatus {
            selected: vec![1],
            finished: true,
            queued: 1,
            written: 1,
            synced: 0,
            first_gap: Some(1),
            ..Default::default()
        };
        assert!(run.csv_finished(&close, &status));
        assert_eq!(run.phase(), Phase::Finished);
        assert_eq!(run.fault(), Some(Fault::Rejected));
        assert_eq!(run.device(), Device::Unknown);
        assert!(run.csv_failed());
    }

    #[test]
    fn auto_stop_off_leaves_the_started_mask_running() {
        let mut run = OfflineRun::new(
            owner(),
            Plan {
                auto_stop: false,
                csv: false,
                ..plan()
            },
            &evidence(),
        )
        .unwrap();
        reply(
            &mut run,
            0,
            Command::WorkMode { mode: 2, mask: 2 },
            TypedPhase::Matched,
        );
        reply(
            &mut run,
            100,
            Command::Start {
                slot_en: 0,
                mask: 2,
            },
            TypedPhase::Matched,
        );
        assert!(run.stop(&owner()));
        assert!(run.next(&owner(), 200).is_none());
        assert_eq!(run.device(), Device::Started);
        assert_eq!(run.phase(), Phase::Finished);
    }

    #[test]
    fn rejected_start_never_stops_unowned_sampling() {
        let mut run = run();
        reply(
            &mut run,
            0,
            Command::WorkMode { mode: 2, mask: 2 },
            TypedPhase::Matched,
        );
        reply(
            &mut run,
            100,
            Command::Start {
                slot_en: 0,
                mask: 2,
            },
            TypedPhase::Rejected,
        );
        assert!(run.next(&owner(), 200).is_none());
        assert_eq!(run.phase(), Phase::Finished);
        assert_eq!(run.device(), Device::ModeChanged);
        assert_eq!(run.fault(), Some(Fault::Rejected));
    }

    #[test]
    fn failed_csv_after_owned_start_stops_only_that_mask() {
        let mut run = started();
        let open = run.next(&owner(), 101).unwrap();
        assert_eq!(open.action, Action::OpenCsv(vec![1]));
        assert!(run.csv_opened(&open, false));
        reply(
            &mut run,
            200,
            Command::Stop { mask: 2 },
            TypedPhase::Matched,
        );
        assert_eq!(run.device(), Device::Stopped);
        assert_eq!(run.fault(), Some(Fault::Recording));
        assert_eq!(run.phase(), Phase::Finished);
        assert!(run.next(&owner(), 300).is_none());
    }

    #[test]
    fn existing_sampling_never_gets_a_device_command_and_waits_for_publication() {
        let mut evidence = evidence();
        evidence.opened.value = Some(vec![0, 0, 0, 0, 6]);
        let mut config = Plan {
            start: None,
            auto_stop: false,
            ..plan()
        };
        let mut run = OfflineRun::new(owner(), config, &evidence).unwrap();
        config.auto_stop = true;
        assert!(OfflineRun::new(owner(), config, &evidence).is_err());
        let open = run.next(&owner(), 0).unwrap();
        assert_eq!(open.action, Action::OpenCsv(vec![1]));
        assert!(run.csv_opened(&open, true));
        assert!(run.stop(&owner()));
        let close = run.next(&owner(), 3).unwrap();
        assert_eq!(close.action, Action::CloseCsv);
        let mut status = ProtocolCsvStatus {
            selected: vec![1],
            queued: 1,
            written: 1,
            synced: 1,
            ..Default::default()
        };
        assert!(!run.csv_finished(&close, &status));
        status.finished = true;
        status.files.push("fixture.csv".into());
        assert!(run.csv_finished(&close, &status));
        assert_eq!(run.device(), Device::External);
        assert_eq!(run.phase(), Phase::Finished);
        assert!(!run.csv_finished(&close, &status));
    }

    #[test]
    fn selected_csv_is_only_finished_after_the_real_writer_publishes() {
        use crate::protocol_csv::Sink;
        use janus_protocols::session::{Session, StructuredEvent};
        use std::time::{Duration, Instant};

        let mut run = started();
        let open = run.next(&owner(), 101).unwrap();
        let Action::OpenCsv(ids) = &open.action else {
            panic!()
        };
        let dir = std::env::temp_dir().join(format!(
            "gh3220-{}-{}",
            std::process::id(),
            janus_core::time::unix_now_ms()
        ));
        std::fs::create_dir(&dir).unwrap();
        let profile = profile::builtin("gh-uprotocol").unwrap();
        let (mut sink, monitor) = Sink::start_with_session(
            &dir,
            owner().binding,
            Some(owner().session),
            profile.into(),
            ids,
            "",
            None,
        )
        .unwrap();
        assert!(run.csv_opened(&open, true));
        let Session::Structured(mut decoder) =
            SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
        else {
            panic!()
        };
        for function in [0, 1] {
            let packet = janus_protocols::gh3220::encode_command(
                0x0b,
                &[
                    function, 4, 0, 0, 0, 1, 0, 10, 1, 0, 129, 0, 0, 1, 12, 1, 0, 0,
                ],
            )
            .unwrap();
            let event = decoder
                .feed(&packet)
                .into_iter()
                .find(|e| matches!(e, StructuredEvent::GhSample(_)))
                .unwrap();
            sink.offer(&event, 1);
        }
        assert!(run.stop(&owner()));
        reply(
            &mut run,
            200,
            Command::Stop { mask: 2 },
            TypedPhase::Matched,
        );
        let close = run.next(&owner(), 201).unwrap();
        assert!(!run.csv_finished(&close, &monitor.status()));
        sink.stop(None);
        let until = Instant::now() + Duration::from_secs(3);
        while !monitor.finished() {
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        let status = monitor.status();
        assert_eq!(status.queued, 1);
        assert_eq!(status.synced, 1);
        assert_eq!(status.files.len(), 1);
        assert!(run.csv_finished(&close, &status));
        assert_eq!(run.fault(), None);
        assert_eq!(run.phase(), Phase::Finished);
        let file = &status.files[0];
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(file.parent().unwrap()).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn reconnect_cannot_send_old_stop_or_consume_old_request() {
        let mut run = started();
        let open = run.next(&owner(), 101).unwrap();
        assert!(run.csv_opened(&open, true));
        let mut stale = owner();
        stale.session.epoch += 1;
        assert!(!run.stop(&stale));
        run.disconnect(&owner());
        assert!(run.next(&stale, 200).is_none());
        let close = run.next(&owner(), 200).unwrap();
        assert_eq!(close.action, Action::CloseCsv);
        let status = ProtocolCsvStatus {
            selected: vec![1],
            finished: true,
            ..Default::default()
        };
        assert!(!run.csv_finished(&open, &status));
        assert!(run.csv_finished(&close, &status));
        assert_eq!(run.device(), Device::Unknown);
        assert_eq!(run.fault(), Some(Fault::Disconnected));
    }
}
