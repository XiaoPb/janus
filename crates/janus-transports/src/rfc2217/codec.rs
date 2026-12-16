//! Wire-only Telnet and RFC 2217. Never performs socket or serial I/O.
pub const COM_PORT: u8 = 44;
pub const BINARY: u8 = 0;
pub const SUPPRESS_GO_AHEAD: u8 = 3;
const IAC: u8 = 255;
const SB: u8 = 250;
const SE: u8 = 240;
pub const MAX_SUBNEGOTIATION: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Verb {
    Will = 251,
    Wont = 252,
    Do = 253,
    Dont = 254,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Data(u8),
    Option { verb: Verb, option: u8 },
    Subnegotiation { option: u8, data: Vec<u8> },
    Malformed,
}

#[derive(Default)]
enum State {
    #[default]
    Data,
    Command,
    Option(Verb),
    SubOption,
    Sub(u8),
    SubEscape(u8),
    Discard,
    DiscardEscape,
}

#[derive(Default)]
pub struct Decoder {
    state: State,
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(Event)) {
        use State::*;
        for &byte in bytes {
            self.state = match std::mem::take(&mut self.state) {
                Data if byte == IAC => Command,
                Data => {
                    emit(Event::Data(byte));
                    Data
                }
                Command if byte == IAC => {
                    emit(Event::Data(IAC));
                    Data
                }
                Command => match byte {
                    251 => Option(Verb::Will),
                    252 => Option(Verb::Wont),
                    253 => Option(Verb::Do),
                    254 => Option(Verb::Dont),
                    SB => SubOption,
                    // Well-formed one-byte Telnet commands do not enter serial data.
                    241..=249 => Data,
                    _ => {
                        emit(Event::Malformed);
                        Data
                    }
                },
                Option(verb) => {
                    emit(Event::Option { verb, option: byte });
                    Data
                }
                SubOption if byte == IAC => {
                    emit(Event::Malformed);
                    DiscardEscape
                }
                SubOption => Sub(byte),
                Sub(option) if byte == IAC => SubEscape(option),
                SubEscape(option) if self.buffer.len() < MAX_SUBNEGOTIATION && byte == IAC => {
                    self.buffer.push(byte);
                    Sub(option)
                }
                SubEscape(option) if byte == SE => {
                    emit(Event::Subnegotiation {
                        option,
                        data: std::mem::take(&mut self.buffer),
                    });
                    Data
                }
                Sub(_) | SubEscape(_) if self.buffer.len() == MAX_SUBNEGOTIATION => {
                    self.buffer.clear();
                    emit(Event::Malformed);
                    Discard
                }
                Sub(option) => {
                    self.buffer.push(byte);
                    Sub(option)
                }
                SubEscape(_) => {
                    self.buffer.clear();
                    emit(Event::Malformed);
                    Discard
                }
                Discard if byte == IAC => DiscardEscape,
                Discard => Discard,
                DiscardEscape if byte == SE => Data,
                DiscardEscape => Discard,
            }
        }
    }
    /// Closing mid-command is a framing error, never a serial payload.
    pub fn finish(&mut self) -> bool {
        self.buffer.clear();
        matches!(std::mem::take(&mut self.state), State::Data)
    }
}

pub fn encode_data(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    escape(data, &mut out);
    out
}
fn escape(data: &[u8], out: &mut Vec<u8>) {
    for &byte in data {
        out.push(byte);
        if byte == IAC {
            out.push(IAC)
        }
    }
}
pub fn encode_subnegotiation(option: u8, data: &[u8]) -> Result<Vec<u8>, WireError> {
    if option == IAC || data.len() > MAX_SUBNEGOTIATION {
        return Err(WireError::Malformed);
    }
    let mut out = vec![IAC, SB, option];
    escape(data, &mut out);
    out.extend([IAC, SE]);
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum OptionState {
    #[default]
    Idle,
    Pending,
    Enabled,
    Rejected,
}
struct Side {
    states: [OptionState; 256],
}
impl Default for Side {
    fn default() -> Self {
        Self {
            states: [OptionState::Idle; 256],
        }
    }
}

/// Fixed-policy Telnet negotiation. No dynamic enable/disable requests are
/// emitted by the owner; after a required refusal the adapter closes.
pub struct Negotiation {
    role: Role,
    local: Side,
    peer: Side,
}
impl Negotiation {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            local: Side::default(),
            peer: Side::default(),
        }
    }
    pub fn start(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        for (verb, option) in [
            (Verb::Will, BINARY),
            (Verb::Do, BINARY),
            (Verb::Will, SUPPRESS_GO_AHEAD),
            (Verb::Do, SUPPRESS_GO_AHEAD),
            (
                if self.role == Role::Client {
                    Verb::Will
                } else {
                    Verb::Do
                },
                COM_PORT,
            ),
        ] {
            let side = if verb == Verb::Will {
                &mut self.local
            } else {
                &mut self.peer
            };
            let state = &mut side.states[usize::from(option)];
            if *state == OptionState::Idle {
                *state = OptionState::Pending;
                out.extend([IAC, verb as u8, option]);
            }
        }
        out
    }
    pub fn receive(&mut self, verb: Verb, option: u8) -> Vec<u8> {
        let (side, on, off) = match verb {
            Verb::Do | Verb::Dont => (&mut self.local, Verb::Will, Verb::Wont),
            Verb::Will | Verb::Wont => (&mut self.peer, Verb::Do, Verb::Dont),
        };
        let state = &mut side.states[usize::from(option)];
        match (verb, *state) {
            (Verb::Will | Verb::Do, OptionState::Pending) => {
                *state = OptionState::Enabled;
                vec![]
            }
            (Verb::Will | Verb::Do, OptionState::Idle) => {
                // Some compliant peers propose COM-PORT both ways. Accept the
                // extra direction; required direction still depends on role.
                let allowed = matches!(option, BINARY | SUPPRESS_GO_AHEAD | COM_PORT);
                *state = if allowed {
                    OptionState::Enabled
                } else {
                    OptionState::Rejected
                };
                vec![IAC, if allowed { on } else { off } as u8, option]
            }
            (Verb::Wont | Verb::Dont, OptionState::Enabled) => {
                *state = OptionState::Rejected;
                vec![IAC, off as u8, option]
            }
            (Verb::Wont | Verb::Dont, OptionState::Pending) => {
                *state = OptionState::Rejected;
                vec![]
            }
            _ => vec![],
        }
    }
    fn required(&self) -> [OptionState; 3] {
        [
            self.local.states[BINARY as usize],
            self.peer.states[BINARY as usize],
            if self.role == Role::Client {
                self.local.states[COM_PORT as usize]
            } else {
                self.peer.states[COM_PORT as usize]
            },
        ]
    }
    pub fn ready(&self) -> bool {
        self.required().iter().all(|s| *s == OptionState::Enabled)
    }
    pub fn refused(&self) -> bool {
        self.required().contains(&OptionState::Rejected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    Malformed,
    Unsupported,
    UnexpectedReply,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Signature(Vec<u8>),
    Baud(u32),
    DataSize(u8),
    Parity(u8),
    StopSize(u8),
    Control(u8),
    LineState(u8),
    ModemState(u8),
    Suspend,
    Resume,
    LineMask(u8),
    ModemMask(u8),
    Purge(u8),
}
impl Command {
    /// Decode payload of option COM_PORT, from the given receiver's perspective.
    pub fn decode(receiver: Role, body: &[u8]) -> Result<Self, WireError> {
        let (&code, data) = body.split_first().ok_or(WireError::Malformed)?;
        let code = if receiver == Role::Client {
            code.checked_sub(100).ok_or(WireError::Malformed)?
        } else {
            code
        };
        let reply = receiver == Role::Client;
        let single = |lo: u8, hi: u8| match data {
            [v] if (lo..=hi).contains(v) => Ok(*v),
            _ => Err(WireError::Malformed),
        };
        Ok(match code {
            0 if data.len() < MAX_SUBNEGOTIATION => Self::Signature(data.into()),
            1 => Self::Baud(u32::from_be_bytes(
                data.try_into().map_err(|_| WireError::Malformed)?,
            )),
            2 => Self::DataSize(single(0, 8).and_then(|n| {
                if n == 0 || n >= 5 {
                    Ok(n)
                } else {
                    Err(WireError::Malformed)
                }
            })?),
            3 => Self::Parity(single(0, 5)?),
            4 => Self::StopSize(single(0, 3)?),
            5 => Self::Control(single(0, 19)?),
            6 if reply => Self::LineState(single(0, 255)?),
            // pySerial-compatible empty modem-state request; see client usage.
            7 if !reply && data.is_empty() => Self::ModemState(0),
            7 if reply => Self::ModemState(single(0, 255)?),
            8 if data.is_empty() => Self::Suspend,
            9 if data.is_empty() => Self::Resume,
            10 => Self::LineMask(single(0, 255)?),
            11 => Self::ModemMask(single(0, 255)?),
            12 => Self::Purge(single(1, 3)?),
            _ => return Err(WireError::Unsupported),
        })
    }
    /// Encode an option-44 frame; role identifies the sender.
    pub fn encode(&self, sender: Role) -> Result<Vec<u8>, WireError> {
        let (code, args) = match self {
            Self::Signature(v) if v.len() < MAX_SUBNEGOTIATION => (0, v.clone()),
            Self::Signature(_) => return Err(WireError::Malformed),
            Self::Baud(v) => (1, v.to_be_bytes().to_vec()),
            Self::DataSize(v) => (2, vec![*v]),
            Self::Parity(v) => (3, vec![*v]),
            Self::StopSize(v) => (4, vec![*v]),
            Self::Control(v) => (5, vec![*v]),
            Self::LineState(v) => (6, vec![*v]),
            Self::ModemState(_) if sender == Role::Client => (7, vec![]),
            Self::ModemState(v) => (7, vec![*v]),
            Self::Suspend => (8, vec![]),
            Self::Resume => (9, vec![]),
            Self::LineMask(v) => (10, vec![*v]),
            Self::ModemMask(v) => (11, vec![*v]),
            Self::Purge(v) => (12, vec![*v]),
        };
        let mut body = vec![code + if sender == Role::Server { 100 } else { 0 }];
        body.extend(args);
        Self::decode(
            if sender == Role::Server {
                Role::Client
            } else {
                Role::Server
            },
            &body,
        )?;
        encode_subnegotiation(COM_PORT, &body)
    }
    /// Verify a serial-framing response. The actual returned value stays in
    /// the decoded command; a different nonzero value does not imply success.
    pub fn check_config_reply(&self, actual: &Self) -> Result<(), WireError> {
        let (requested, applied) = match (self, actual) {
            (Self::Baud(a), Self::Baud(b)) => (*a, *b),
            (Self::DataSize(a), Self::DataSize(b))
            | (Self::Parity(a), Self::Parity(b))
            | (Self::StopSize(a), Self::StopSize(b)) => (u32::from(*a), u32::from(*b)),
            _ => return Err(WireError::UnexpectedReply),
        };
        if applied == 0 || requested != 0 && applied != requested {
            Err(WireError::Refused)
        } else {
            Ok(())
        }
    }
}
