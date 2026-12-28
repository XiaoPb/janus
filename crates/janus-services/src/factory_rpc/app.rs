//! Explicit GH3036 App path. Never entered as a side effect of a failed MCU request.
use super::*;
use crate::factory::capture::{Capture, CaptureAnalysis};

const MODE: u16 = 0x580;
const RDEN: u16 = 0x584;
const START: u16 = 0x58a;
const DONE: u16 = 0x5a6;
const DATA: u16 = 0x59e;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Op {
    #[default]
    Link,
    ProbeWrite,
    ProbeRead,
    ReadMode,
    Select,
    ReadEnable,
    Enable,
    ReadStart,
    Trigger,
    Poll,
    Data,
    Restore,
}
#[derive(Debug, Default)]
pub(super) struct App {
    op: Op,
    pub(super) sample: Option<Item>,
    selected: u16,
    original: Option<u16>,
    trigger: u16,
    deadline: u64,
    uid: Vec<u8>,
    pub(super) measurements: Vec<CaptureAnalysis>,
}
fn read(addr: u16, count: u8) -> Cmd {
    Cmd::RegRead { addr, count }
}
fn write(addr: u16, value: u16) -> Cmd {
    Cmd::RegWrite {
        regs: vec![(addr, value)],
    }
}
fn word(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}
impl App {
    pub(super) fn command(&self) -> Cmd {
        match self.op {
            Op::Link => Cmd::LinkStatus { kind: 0 },
            Op::ProbeWrite => write(0x20, 0x2919),
            Op::ProbeRead => read(0x20, 1),
            Op::ReadMode => read(MODE, 1),
            Op::Select => write(MODE, self.selected),
            Op::ReadEnable => read(RDEN, 1),
            Op::Enable => write(RDEN, self.original.expect("read before enable") | 1),
            Op::ReadStart => read(START, 1),
            Op::Trigger => write(START, self.trigger),
            Op::Poll => read(DONE, 1),
            Op::Data => read(DATA, 4),
            Op::Restore => write(RDEN, self.original.expect("restore exact saved word")),
        }
    }
    // The transaction layer enforces a 100 ms minimum spacing. Never issue
    // a poll past the 200 ms eFuse window, even after a stalled event loop.
    pub(super) fn poll_expired(&self, now: u64) -> bool {
        self.op == Op::Poll && now > self.deadline
    }
    pub(super) fn restoring(&self) -> bool {
        self.op == Op::Restore
    }
}
impl Run {
    pub(crate) fn new_sample(
        owner: Owner,
        yaml: &[u8],
        tables: &[Table],
        item: Item,
    ) -> Result<Self, String> {
        let mut run = Self::build(owner, yaml, tables, true)?;
        let index = run
            .downloads
            .iter()
            .position(|d| d.item == item)
            .ok_or("missing measurement table")?;
        Capture::new(&run.profile, item, (), 0, 0)?;
        run.index = index + 2;
        run.app.as_mut().unwrap().sample = Some(item);
        Ok(run)
    }
    pub fn planned_steps(&self) -> &[crate::factory::profile::Step] {
        if self.sample_item().is_some() {
            std::slice::from_ref(&self.profile.steps[self.index])
        } else {
            &self.profile.steps
        }
    }
    pub fn sample_item(&self) -> Option<Item> {
        self.app.as_ref()?.sample
    }
    #[cfg(test)]
    pub(crate) fn new_app(owner: Owner, yaml: &[u8], tables: &[Table]) -> Result<Self, String> {
        let run = Self::build(owner, yaml, tables, true)?;
        if run.downloads.is_empty() {
            return Err("App needs at least one measurement".into());
        }
        for step in run.profile.steps.iter().skip(2) {
            Capture::new(&run.profile, step.item, (), 0, 0)?;
        }
        Ok(run)
    }
    pub fn is_app(&self) -> bool {
        self.app.is_some()
    }
    pub fn app_measurements(&self) -> &[CaptureAnalysis] {
        self.app.as_ref().map_or(&[], |a| a.measurements.as_slice())
    }
    pub(crate) fn app_item(&self) -> Option<Item> {
        self.app.as_ref()?;
        self.profile.steps.get(self.index).map(|s| s.item)
    }
    pub(super) fn abort_identity(&mut self, reason: Fault) {
        self.fault_at(reason);
        let app = self.app.as_mut().unwrap();
        if app.original.is_some() {
            app.op = Op::Restore;
        } else {
            self.phase = Phase::Cleanup
        }
    }
    pub(super) fn identity_reply(&mut self, data: &[u8]) {
        use Op::*;
        let a = self.app.as_mut().unwrap();
        if !a.command().is_call() && !data.is_empty() {
            self.uncertain(Fault::InvalidReply);
            return;
        }
        a.op = match a.op {
            Link if data == [0] && a.sample.is_some() => {
                self.phase = if self.profile.steps[self.index].needs_environment {
                    self.wait_until = self.now.saturating_add(ENVIRONMENT_MS);
                    Phase::Environment
                } else {
                    Phase::Begin
                };
                return;
            }
            Link if data == [0] && cfg!(test) => ProbeWrite,
            ProbeWrite => ProbeRead,
            ProbeRead if word(data) == Some(0x2919) => {
                self.record(&1u16.to_le_bytes());
                if self.phase == Phase::Set {
                    self.item_start = self.now;
                    self.phase = Phase::Identity;
                    self.app.as_mut().unwrap().op = ReadMode
                }
                return;
            }
            ReadMode if word(data).is_some() => {
                let segment = (a.uid.len() / 8) as u16;
                a.selected = (word(data).unwrap() & 0xfff2) | (segment << 2);
                Select
            }
            Select => ReadEnable,
            ReadEnable if word(data).is_some() => {
                a.original = word(data);
                Enable
            }
            Enable => ReadStart,
            ReadStart if word(data).is_some() => {
                a.trigger = word(data).unwrap() | 1;
                Trigger
            }
            Trigger => {
                a.deadline = self.now.saturating_add(200);
                Poll
            }
            Poll if word(data).is_some() => {
                if self.now > a.deadline {
                    self.abort_identity(Fault::IdleTimeout);
                    return;
                }
                if word(data).unwrap() & 1 != 0 {
                    Data
                } else if self.now >= a.deadline {
                    self.abort_identity(Fault::IdleTimeout);
                    return;
                } else {
                    Poll
                }
            }
            Data if data.len() == 8 => {
                a.uid.extend_from_slice(data);
                Restore
            }
            Restore => {
                a.original = None;
                if self.terminal.is_some() {
                    self.phase = Phase::Cleanup;
                    return;
                }
                if a.uid.len() == 32 {
                    let uid = std::mem::take(&mut a.uid);
                    self.record(&uid);
                    return;
                }
                ReadMode
            }
            Link | ProbeRead => {
                self.abort_identity(Fault::Initialization);
                return;
            }
            _ => {
                self.abort_identity(Fault::InvalidReply);
                return;
            }
        };
    }
    pub(crate) fn collected(&mut self, owner: &Owner, now: u64, ready: Result<bool, ()>) {
        if self.phase != Phase::Collect || !self.advance(owner, now) {
            return;
        }
        match ready {
            Ok(true) => {}
            Ok(false) if now < self.wait_until => return,
            Ok(false) => self.fault_at(Fault::IdleTimeout),
            Err(()) => self.fault_at(Fault::InvalidReply),
        }
        self.phase = Phase::Stop;
        self.wait_until = now;
    }
    pub(crate) fn evaluated(&mut self, owner: &Owner, now: u64, result: Option<CaptureAnalysis>) {
        if self.phase != Phase::Evaluate || !self.advance(owner, now) {
            return;
        }
        if self.terminal.is_some() {
            self.phase = Phase::Cleanup;
            return;
        }
        let Some(result) = result.filter(|r| Some(r.analysis.item) == self.app_item()) else {
            self.cleanup(Fault::InvalidReply);
            return;
        };
        let a = &result.analysis;
        let fault = if a.invalid.iter().any(Option::is_some) {
            Some(Fault::InvalidReply)
        } else if a.channels.iter().any(|v| !v.passed) {
            Some(Fault::Threshold)
        } else {
            None
        };
        self.rows.push(Row {
            item: a.item,
            words: vec![],
            channels: a.channels.clone(),
            retried: false,
            fault,
            elapsed_ms: now.saturating_sub(self.item_start),
        });
        self.app.as_mut().unwrap().measurements.push(result);
        self.next_step(fault)
    }
}
