//! Deterministic, in-memory protocol workspace for the UI-only release.
//! No device handles, clocks, files or network endpoints are resolved here.
use crate::{AppFacade, LiveSource, MockFacade, SessionKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: &'static str,
    pub label: &'static str,
    pub rx: &'static str,
    pub tx: Option<&'static str>,
}

pub const TARGETS: [Target; 5] = [
    Target {
        id: "uart",
        label: "UART · COM3",
        rx: "serial/rx",
        tx: Some("serial/tx"),
    },
    Target {
        id: "ble",
        label: "BLE · Sensor A",
        rx: "gatt/notify/fff1",
        tx: Some("gatt/write/fff2"),
    },
    Target {
        id: "tcp",
        label: "TCP · Bench TCP",
        rx: "peer/demo/rx",
        tx: Some("peer/demo/tx"),
    },
    Target {
        id: "mqtt",
        label: "MQTT · lab/a/data",
        rx: "lab/a/data",
        tx: None,
    },
    Target {
        id: "mqtt",
        label: "MQTT · lab/b/data",
        rx: "lab/b/data",
        tx: None,
    },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    #[default]
    Temperature,
    HeartRate,
    Voltage,
    DualTemperature,
}
impl Field {
    pub const ALL: [Self; 4] = [
        Self::Temperature,
        Self::HeartRate,
        Self::Voltage,
        Self::DualTemperature,
    ];

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    // One publication per versioned route. Its key identifies the entire
    // decoded projection, never two independently published scalar sources.
    pub fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Temperature => &["temp"],
            Self::HeartRate => &["hr"],
            Self::Voltage => &["voltage"],
            Self::DualTemperature => &["temp_a", "temp_b"],
        }
    }
    pub fn label(self) -> String {
        self.columns().join(" + ")
    }

    /// Deterministic decoded Mock values, in schema order, on one 10 Hz clock.
    pub fn sample(self, tick: u64) -> Vec<f64> {
        let t = tick as f64;
        match self {
            Self::Temperature => vec![25. + (t * 0.17).sin() * 2.5],
            Self::HeartRate => vec![74. + (t * 0.17).sin() * 8.],
            Self::Voltage => vec![3.3 + (t * 0.17).sin() * 0.05],
            Self::DualTemperature => {
                vec![25. + (t * 0.17).sin() * 2.5, 24. + (t * 0.09).cos() * 1.4]
            }
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Temperature => "temp",
            Self::HeartRate => "hr",
            Self::Voltage => "voltage",
            Self::DualTemperature => "temp_pair",
        }
    }
    pub fn unit(self) -> &'static str {
        match self {
            Self::Temperature | Self::DualTemperature => "°C",
            Self::HeartRate => "bpm",
            Self::Voltage => "V",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub revision: u64,
    pub request_reply: bool,
    pub field: Field,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionError {
    StaleBinding,
    ReadOnlyRoute,
    RevisionExhausted,
    NoHistory,
    Busy,
    UnknownResult,
    InvalidCommand,
    Unbound,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandState {
    #[default]
    Idle,
    Waiting {
        ticket: u64,
        revision: u64,
    },
    Replied {
        ticket: u64,
    },
    TimedOut {
        ticket: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub target: Target,
    pub revision: u64,
    pub bytes: Vec<u8>,
    pub expects: &'static str,
}

#[derive(Debug, Default)]
pub struct Scope {
    selected: usize,
    applied: [Option<Binding>; TARGETS.len()],
    previous: [Option<Binding>; TARGETS.len()],
    versions: [u64; TARGETS.len()],
    revision: u64,
    states: [CommandState; TARGETS.len()],
    submitted: u64,
}

impl Scope {
    pub fn index(&self) -> usize {
        self.selected
    }
    pub fn target(&self) -> Target {
        TARGETS[self.selected]
    }
    pub fn current(&self) -> Option<Binding> {
        self.applied[self.selected]
    }
    pub fn previous(&self) -> Option<Binding> {
        self.previous[self.selected]
    }
    pub fn version(&self) -> u64 {
        self.versions[self.selected]
    }
    pub fn state(&self) -> CommandState {
        self.states[self.selected]
    }
    pub fn select(&mut self, ix: usize) -> bool {
        if ix >= TARGETS.len() {
            return false;
        }
        self.selected = ix;
        true
    }
    fn publish(&mut self, expected: u64, next: Option<Binding>) -> Result<u64, ActionError> {
        if expected != self.version() {
            return Err(ActionError::StaleBinding);
        }
        if matches!(self.state(), CommandState::Waiting { .. }) {
            return Err(ActionError::Busy);
        }
        if next.is_some_and(|b| b.request_reply) && self.target().tx.is_none() {
            return Err(ActionError::ReadOnlyRoute);
        }
        let rev = self
            .revision
            .checked_add(1)
            .ok_or(ActionError::RevisionExhausted)?;
        let ix = self.selected;
        if self.current().is_some() {
            self.previous[ix] = self.current();
        }
        self.applied[ix] = next.map(|binding| Binding {
            revision: rev,
            ..binding
        });
        self.revision = rev;
        self.versions[ix] = rev;
        self.states[ix] = CommandState::Idle;
        Ok(rev)
    }
    pub fn apply(
        &mut self,
        expected: u64,
        request_reply: bool,
        field: Field,
    ) -> Result<u64, ActionError> {
        self.publish(
            expected,
            Some(Binding {
                revision: 0,
                request_reply,
                field,
            }),
        )
    }
    pub fn rollback(&mut self, expected: u64) -> Result<u64, ActionError> {
        let old = self.previous().ok_or(ActionError::NoHistory)?;
        self.publish(expected, Some(old))
    }
    pub fn clear(&mut self, expected: u64) -> Result<u64, ActionError> {
        if self.current().is_none() {
            return Err(ActionError::Unbound);
        }
        self.publish(expected, None)
    }
    pub fn plot_sources(&self) -> Vec<LiveSource> {
        self.applied
            .iter()
            .enumerate()
            .filter_map(|(i, binding)| {
                let b = (*binding)?;
                let t = TARGETS[i];
                Some(LiveSource {
                    session: SessionKey {
                        session_id: (i.min(3) + 1) as u64,
                        epoch: 1,
                    },
                    endpoint: t.id.into(),
                    route: t.rx.into(),
                    binding_id: (i + 1) as u64,
                    revision: b.revision,
                    channel: b.field.key().into(),
                })
            })
            .collect()
    }

    /// STATUS? and RATE=<1..1000> are local fixture commands, not device-specific protocols.
    pub fn preview(&self, input: &str) -> Result<Preview, ActionError> {
        let target = self.target();
        let binding = self.current().ok_or(ActionError::Unbound)?;
        if !binding.request_reply || target.tx.is_none() {
            return Err(ActionError::ReadOnlyRoute);
        }
        let expects = if input == "STATUS?" {
            "status=OK"
        } else {
            let rate = input
                .strip_prefix("RATE=")
                .ok_or(ActionError::InvalidCommand)?;
            if !rate.bytes().all(|b| b.is_ascii_digit())
                || !rate.parse::<u16>().is_ok_and(|v| (1..=1000).contains(&v))
            {
                return Err(ActionError::InvalidCommand);
            }
            "rate=OK"
        };
        let bytes = MockFacade::default()
            .preview_command(input)
            .map_err(|_| ActionError::InvalidCommand)?;
        Ok(Preview {
            target,
            revision: binding.revision,
            bytes,
            expects,
        })
    }
    pub fn confirm(&mut self, preview: &Preview, input: &str) -> Result<u64, ActionError> {
        if self.preview(input)? != *preview {
            return Err(ActionError::StaleBinding);
        }
        match self.state() {
            CommandState::Waiting { .. } => return Err(ActionError::Busy),
            CommandState::TimedOut { .. } => return Err(ActionError::UnknownResult),
            _ => {}
        }
        let ticket = self
            .submitted
            .checked_add(1)
            .ok_or(ActionError::RevisionExhausted)?;
        self.submitted = ticket;
        self.states[self.selected] = CommandState::Waiting {
            ticket,
            revision: preview.revision,
        };
        Ok(ticket)
    }
    /// Synthetic clock for the no-correlation-id fixture. Never retries on timeout.
    pub fn resolve(&mut self, ticket: u64, revision: u64, elapsed_ms: u64, reply: bool) -> bool {
        if self.state() != (CommandState::Waiting { ticket, revision }) {
            return false;
        }
        self.states[self.selected] = if elapsed_ms >= 100 {
            CommandState::TimedOut { ticket }
        } else if reply {
            CommandState::Replied { ticket }
        } else {
            return false;
        };
        true
    }
}
