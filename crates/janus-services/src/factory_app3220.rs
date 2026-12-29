//! GH3220 App offline state machine. Actions are trace markers, not device
//! requests. No wire encoder, live scheduler or authorization path exists here.
//! Link and load carry offline payload fixtures only. Readback is independent
//! evidence supplied by the simulator, never inferred from an ACK.
use crate::{
    factory::{
        FailAction, Item,
        capture::{Admission, Capture, CaptureAnalysis},
        compute::Window,
        profile::{Chip, Pathway, Profile},
        registers::{self, Table},
    },
    factory_mpt::{Owner, Recovery},
};
use janus_protocols::session::StructuredEvent;
use std::path::Path;

const QUERY: [Action; 7] = [
    Action::Version(1),
    Action::Version(14),
    Action::Version(17),
    Action::Version(16),
    Action::MaxLength,
    Action::Opened,
    Action::Link,
];
const REQUEST_MS: u64 = 2000;
const ENVIRONMENT_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Version(u8),
    MaxLength,
    Opened,
    Link,
    Load {
        batch: usize,
        count: usize,
    },
    /// Ordinary work mode 2, mask 3.
    Mode,
    /// Ordinary start, slot_en 0, mask 3.
    Start,
    /// Ordinary stop, mask 3.
    Stop,
    /// Chip control, soft reset C2.
    Reset,
}
impl Action {
    pub fn op(self) -> u8 {
        match self {
            Self::Version(_) => 0x19,
            Self::MaxLength => 0xa0,
            Self::Opened => 0x25,
            Self::Link => 0x1a,
            Self::Load { .. } => 0xa1,
            Self::Mode => 0x10,
            Self::Start | Self::Stop => 0x0c,
            Self::Reset => 0x17,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    owner: Owner,
    payload: Option<Vec<u8>>,
    pub serial: u64,
    pub action: Action,
    pub item: Item,
}
impl Request {
    pub fn payload(&self) -> Option<&[u8]> {
        self.payload.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Initialization,
    Rejected,
    InvalidReply,
    Timeout,
    Cancelled,
    Disconnected,
    Capture,
    Threshold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Query(usize),
    Environment,
    Load(usize),
    Readback(usize),
    Mode,
    Start,
    Capture,
    Stop,
    Reset,
    Finished,
}

#[derive(Debug, Default)]
pub struct DeviceInfo {
    pub versions: [String; 4],
    pub max_length: u8,
    pub opened_mask: u32,
    pub link: Option<u8>,
}

pub struct Run {
    owner: Owner,
    profile: Profile,
    tables: Vec<Table>,
    index: usize,
    phase: Phase,
    info: DeviceInfo,
    now: u64,
    deadline: u64,
    serial: u64,
    ordinal: u64,
    pending: Option<Request>,
    capture: Option<Capture<(Owner, Item)>>,
    results: Vec<CaptureAnalysis>,
    terminal: Option<Fault>,
    recovery: Recovery,
    cleanup_error: Option<Fault>,
}

impl Run {
    /// Freeze all enabled measurements before the first simulated query.
    /// register::load checks each declared table length and SensorType,
    /// excludes compact sections and rejects missing or ambiguous INI files.
    pub fn offline(owner: Owner, yaml: &[u8], dir: &Path) -> Result<Self, String> {
        let mut profile = Profile::parse(yaml, Chip::Gh3220)?;
        if owner.binding.protocol.id != "gh-uprotocol"
            || owner.route.is_empty()
            || profile.pathway != Pathway::App
            || profile.steps.len() < 2
        {
            return Err("expected GH3220 App binding and at least one measurement".into());
        }
        for step in &mut profile.steps[1..] {
            let timeout = match step.item {
                Item::BaseNoise | Item::PpgNoise => 3000,
                Item::Lpctr | Item::Lplctr => 1500,
                _ => return Err("unexpected App step".into()),
            };
            step.compute.timeout_ms.get_or_insert(timeout);
        }
        for step in &profile.steps[1..] {
            Window::new(&profile, step.item)?;
        }
        let tables = registers::load(&profile, dir)?;
        Ok(Self {
            owner,
            profile,
            tables,
            index: 0,
            phase: Phase::Query(0),
            info: DeviceInfo::default(),
            now: 0,
            deadline: 0,
            serial: 0,
            ordinal: 0,
            pending: None,
            capture: None,
            results: vec![],
            terminal: None,
            recovery: Recovery::NotEntered,
            cleanup_error: None,
        })
    }

    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }
    pub fn results(&self) -> &[CaptureAnalysis] {
        &self.results
    }
    pub fn recovery(&self) -> Recovery {
        self.recovery
    }
    pub fn cleanup_error(&self) -> Option<Fault> {
        self.cleanup_error
    }
    pub fn finished(&self) -> bool {
        self.phase == Phase::Finished
    }
    pub fn awaiting_environment(&self) -> bool {
        self.phase == Phase::Environment
    }
    pub fn fault(&self) -> Option<Fault> {
        self.terminal.or_else(|| {
            self.results
                .iter()
                .any(|r| r.analysis.channels.iter().any(|ch| !ch.passed))
                .then_some(Fault::Threshold)
        })
    }
    fn item(&self) -> Item {
        if matches!(self.phase, Phase::Query(_)) {
            Item::ChipInit
        } else {
            self.tables[self.index].item
        }
    }
    fn cleanup(&mut self, fault: Fault) {
        self.terminal.get_or_insert(fault);
        self.capture = None;
        self.phase = match self.phase {
            Phase::Capture | Phase::Stop => Phase::Stop,
            _ if self.recovery == Recovery::NotEntered => Phase::Finished,
            _ => Phase::Reset,
        };
    }
    fn uncertain(&mut self, fault: Fault) {
        if matches!(self.phase, Phase::Stop | Phase::Reset) {
            self.cleanup_error.get_or_insert(fault);
        }
        self.terminal.get_or_insert(fault);
        if self.recovery != Recovery::NotEntered {
            self.recovery = Recovery::Unknown;
        }
        self.capture = None;
        self.pending = None;
        self.phase = Phase::Finished;
    }
    fn advance(&mut self, owner: &Owner, now: u64) -> bool {
        if &self.owner != owner || self.finished() || now < self.now {
            return false;
        }
        self.now = now;
        if now >= self.deadline {
            if self.pending.is_some() {
                // Without invoke IDs, a late response cannot be assigned to
                // a fresh request, even a stop with the same 0C opcode.
                self.uncertain(Fault::Timeout);
            } else if matches!(self.phase, Phase::Environment | Phase::Capture) {
                self.cleanup(Fault::Timeout);
            }
        }
        !self.finished()
    }
    pub fn disconnect(&mut self, owner: &Owner, now: u64) {
        if self.advance(owner, now) {
            self.uncertain(Fault::Disconnected);
        }
    }
    pub fn cancel(&mut self, owner: &Owner, now: u64) {
        if !self.advance(owner, now) || matches!(self.phase, Phase::Reset) {
            return;
        }
        self.terminal.get_or_insert(Fault::Cancelled);
        self.capture = None;
        if self.pending.is_none() {
            self.cleanup(Fault::Cancelled);
        }
    }
    pub fn confirm(&mut self, owner: &Owner, now: u64) -> bool {
        if !self.advance(owner, now) || self.phase != Phase::Environment {
            return false;
        }
        self.phase = Phase::Load(0);
        true
    }
    fn prepare(&mut self) {
        if self.profile.steps[self.index + 1].needs_environment {
            self.phase = Phase::Environment;
            self.deadline = self.now.saturating_add(ENVIRONMENT_MS);
        } else {
            self.phase = Phase::Load(0);
        }
    }
    pub fn next(&mut self, owner: &Owner, now: u64) -> Option<Request> {
        if !self.advance(owner, now) || self.pending.is_some() {
            return None;
        }
        let action = match self.phase {
            Phase::Query(n) => QUERY[n],
            Phase::Load(batch) => {
                self.recovery = Recovery::Required;
                Action::Load {
                    batch,
                    count: self.tables[self.index].batch_sizes[batch],
                }
            }
            Phase::Mode => Action::Mode,
            Phase::Start => Action::Start,
            Phase::Stop => Action::Stop,
            Phase::Reset => Action::Reset,
            _ => return None,
        };
        self.serial += 1;
        self.deadline = now.saturating_add(REQUEST_MS);
        let request = Request {
            owner: owner.clone(),
            payload: match action {
                Action::Link => Some(vec![0xff]),
                Action::Load { batch, .. } => Some(
                    self.tables[self.index]
                        .batches()
                        .nth(batch)
                        .unwrap()
                        .iter()
                        .flat_map(|(address, value)| {
                            address.to_be_bytes().into_iter().chain(value.to_be_bytes())
                        })
                        .collect(),
                ),
                _ => None,
            },
            serial: self.serial,
            action,
            item: self.item(),
        };
        self.pending = Some(request.clone());
        Some(request)
    }
    fn query(&mut self, n: usize, data: &[u8]) -> bool {
        match (QUERY[n], data) {
            (Action::Version(kind), [ty, len, bytes @ ..])
                if *ty == kind && usize::from(*len) == bytes.len() =>
            {
                let Ok(text) = std::str::from_utf8(bytes) else {
                    return false;
                };
                if n == 0
                    && text
                        .trim_matches(|c: char| c.is_whitespace() || c == '\0')
                        .is_empty()
                {
                    return false;
                }
                self.info.versions[n] = text.to_owned();
            }
            (Action::MaxLength, [length]) if *length != 0 => self.info.max_length = *length,
            (Action::Opened, [0, a, b, c, d]) => {
                self.info.opened_mask = u32::from_be_bytes([*a, *b, *c, *d]);
                if self.info.opened_mask != 0 {
                    return false;
                }
            }
            (Action::Link, [code]) => {
                self.info.link = Some(*code);
                if *code != 0 {
                    return false;
                }
                if !self.profile.steps[0]
                    .evaluate(&[Some(1.)])
                    .is_ok_and(|v| v[0].passed)
                {
                    return false;
                }
                self.prepare();
                return true;
            }
            _ => return false,
        }
        self.phase = Phase::Query(n + 1);
        true
    }

    /// Only decoded, independently delimited offline response fixtures enter
    /// here. A matching payload alone is not evidence of a live ACK.
    pub fn reply(
        &mut self,
        owner: &Owner,
        now: u64,
        request: &Request,
        op: u8,
        data: &[u8],
        ordinal: u64,
    ) -> bool {
        if !self.advance(owner, now)
            || self.pending.as_ref() != Some(request)
            || matches!(self.phase, Phase::Readback(_))
            || op != request.action.op()
            || ordinal <= self.ordinal
            || request.payload() == Some(data)
            || (request.action == Action::Link && !matches!(data, [0] | [1]))
        {
            return false;
        }
        self.pending = None;
        self.ordinal = ordinal;
        if let Phase::Query(n) = self.phase {
            if self.terminal.is_some() {
                self.phase = Phase::Finished;
            } else if !self.query(n, data) {
                self.cleanup(Fault::Initialization);
            }
            return true;
        }
        if matches!(self.phase, Phase::Load(_)) && !matches!(data, [0] | [1]) {
            self.uncertain(Fault::InvalidReply);
            return true;
        }
        if data != [0] {
            let fault = if data.len() == 1 {
                Fault::Rejected
            } else {
                Fault::InvalidReply
            };
            if matches!(self.phase, Phase::Stop | Phase::Reset) {
                self.cleanup_error.get_or_insert(fault);
            }
            if self.phase == Phase::Reset || data.len() != 1 {
                self.uncertain(fault);
            } else {
                self.cleanup(fault);
                self.phase = Phase::Reset;
            }
            return true;
        }
        if self.terminal.is_some()
            && !matches!(self.phase, Phase::Start | Phase::Stop | Phase::Reset)
        {
            self.phase = Phase::Reset;
            return true;
        }
        match self.phase {
            Phase::Load(batch) => {
                self.phase = Phase::Readback(batch);
                self.pending = Some(request.clone());
                self.deadline = now.saturating_add(REQUEST_MS);
            }
            Phase::Mode => self.phase = Phase::Start,
            Phase::Start => {
                self.phase = Phase::Capture;
                if self.terminal.is_some() {
                    self.phase = Phase::Stop;
                } else {
                    let item = self.item();
                    match Capture::new(&self.profile, item, (owner.clone(), item), now, ordinal) {
                        Ok(capture) => {
                            self.deadline = capture.deadline_ms();
                            self.capture = Some(capture);
                        }
                        Err(_) => self.cleanup(Fault::Capture),
                    }
                }
            }
            Phase::Stop => self.stopped(),
            Phase::Reset => {
                self.phase = Phase::Finished;
                self.recovery = if self.cleanup_error.is_some() {
                    Recovery::Unknown
                } else {
                    Recovery::Confirmed
                };
            }
            _ => unreachable!("pending requests exist only for command phases"),
        }
        true
    }
    /// Compare a complete, ordered simulator register snapshot for this batch.
    /// This is independent backend evidence, not a 03 response. An address
    /// outside the readable range (e.g. virtual 0x1234) cannot be verified
    /// by 03. Missing evidence must leave the batch pending until timeout.
    pub fn readback(
        &mut self,
        owner: &Owner,
        now: u64,
        request: &Request,
        pairs: &[(u16, u16)],
        ordinal: u64,
    ) -> bool {
        if !self.advance(owner, now)
            || self.pending.as_ref() != Some(request)
            || ordinal <= self.ordinal
        {
            return false;
        }
        let Phase::Readback(batch) = self.phase else {
            return false;
        };
        self.pending = None;
        self.ordinal = ordinal;
        let table = &self.tables[self.index];
        if table.batches().nth(batch) != Some(pairs) {
            self.cleanup(Fault::InvalidReply);
        } else if self.terminal.is_some() {
            self.phase = Phase::Reset;
        } else if batch + 1 == table.batch_sizes.len() {
            self.phase = Phase::Mode;
        } else {
            self.phase = Phase::Load(batch + 1);
        }
        true
    }
    fn stopped(&mut self) {
        self.phase = Phase::Reset;
        let Some(capture) = self.capture.take() else {
            return;
        };
        let Ok(result) = capture.finish() else {
            self.cleanup(Fault::Capture);
            return;
        };
        let failed = result.analysis.channels.iter().any(|ch| !ch.passed);
        self.results.push(result);
        if failed && self.profile.fail_action == FailAction::Stop {
            self.cleanup(Fault::Threshold);
        } else if self.index + 1 < self.tables.len() {
            self.index += 1;
            self.prepare();
        }
    }
    pub fn sample(
        &mut self,
        owner: &Owner,
        now: u64,
        ordinal: u64,
        event: &StructuredEvent,
    ) -> bool {
        if !self.advance(owner, now) || self.phase != Phase::Capture || ordinal <= self.ordinal {
            return false;
        }
        self.ordinal = ordinal;
        let scope = (owner.clone(), self.item());
        let capture = self
            .capture
            .as_mut()
            .expect("capture established by start ACK");
        match capture.push(&scope, ordinal, now, event) {
            Ok(Admission::Ready) => self.phase = Phase::Stop,
            Ok(_) => (),
            Err(_) => self.cleanup(Fault::Capture),
        }
        true
    }
}

#[cfg(test)]
mod tests;
