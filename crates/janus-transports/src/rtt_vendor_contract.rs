//! Development contract only; not linked into a Janus application.
//! A synthetic implementation is not proof of vendor ABI, licence or safe USB attach.
use std::io;

pub const MAX_IO: usize = 16 * 1024;
pub const MAX_CHANNELS: usize = 16;
pub const MAX_FRAME: usize = MAX_IO + 8;
pub const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Resolve,
    DisableFirmwareUpgrade,
    SelectProbe,
    OpenProbe,
    ForceAttach,
    InhibitRetries,
    DisableStopMode,
    PreserveRunState,
    InterfaceAndRate,
    SelectDevice,
    Connect,
    SetAddress,
    StartRtt,
    Catalog,
    StopRtt,
    CloseProbe,
}
const OPEN_ORDER: [Stage; 13] = [
    Stage::Resolve,
    Stage::DisableFirmwareUpgrade,
    Stage::SelectProbe,
    Stage::OpenProbe,
    Stage::ForceAttach,
    Stage::InhibitRetries,
    Stage::DisableStopMode,
    Stage::PreserveRunState,
    Stage::InterfaceAndRate,
    Stage::SelectDevice,
    Stage::Connect,
    Stage::SetAddress,
    Stage::StartRtt,
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unverified,
    InvalidConfig,
    StageFailed(Stage),
    CleanupFailed { operation: Stage, cleanup: Stage },
    InvalidCatalog,
    InvalidCount,
    NotReady,
    DownDisabled,
    Vendor(i32),
    Closed,
}
/// Synthetic inputs only. Future actual backend requires a reviewed, immutable vendor
/// profile and independently verified evidence, NOT these caller-supplied booleans.
#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    pub distribution_permission: bool,
    pub abi_verified: bool,
    pub pre_open_firmware_safe: bool,
    pub attach_nonintrusive: bool,
    pub close_preserves_state: bool,
}
impl Evidence {
    fn confirmed(self) -> bool {
        self.distribution_permission
            && self.abi_verified
            && self.pre_open_firmware_safe
            && self.attach_nonintrusive
            && self.close_preserves_state
    }
}
#[derive(Clone, Debug)]
pub struct Config {
    pub serial: u32,
    pub device: String,
    pub speed_khz: u32,
    pub address: u32,
    pub up: u8,
    pub down: Option<u8>,
}
impl Config {
    fn valid(&self) -> bool {
        self.serial != 0
            && self.device.len() <= 128
            && !self.device.is_empty()
            && self
                .device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && (100..=50_000).contains(&self.speed_khz)
            && self.address != 0
            && self.address % 4 == 0
            && self.address.checked_add(24).is_some()
            && usize::from(self.up) < MAX_CHANNELS
            && self.down.is_none_or(|n| usize::from(n) < MAX_CHANNELS)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub number: u8,
    pub name: String,
    pub capacity: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub up: Vec<Channel>,
    pub down: Vec<Channel>,
}
impl Catalog {
    fn allows(&self, config: &Config) -> bool {
        fn valid(list: &[Channel]) -> bool {
            list.len() <= MAX_CHANNELS
                && list.iter().enumerate().all(|(i, channel)| {
                    channel.capacity > 0
                        && channel.name.len() <= 128
                        && usize::from(channel.number) < MAX_CHANNELS
                        && list[..i].iter().all(|old| old.number != channel.number)
                })
        }
        valid(&self.up)
            && valid(&self.down)
            && self.up.iter().any(|c| c.number == config.up)
            && config
                .down
                .is_none_or(|n| self.down.iter().any(|c| c.number == n))
    }
}
pub trait Vendor {
    fn action(&mut self, stage: Stage, config: &Config) -> Result<(), ()>;
    fn catalog(&mut self) -> Result<Catalog, i32>;
    fn read(&mut self, channel: u8, buf: &mut [u8]) -> i32;
    fn write(&mut self, channel: u8, buf: &[u8]) -> i32;
}
pub struct Session<'a, V: Vendor> {
    vendor: &'a mut V,
    config: Config,
    attempted_open: bool,
    attempted_start: bool,
    closed: bool,
    close_result: Option<Result<(), Stage>>,
    fault: Option<Error>,
    ready: bool,
}
impl<V: Vendor> std::fmt::Debug for Session<'_, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("ready", &self.ready)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}
pub fn open<'a, V: Vendor>(
    vendor: &'a mut V,
    config: &Config,
    evidence: Evidence,
) -> Result<Session<'a, V>, Error> {
    if !evidence.confirmed() {
        return Err(Error::Unverified);
    }
    if !config.valid() {
        return Err(Error::InvalidConfig);
    }
    let mut session = Session {
        vendor,
        config: config.clone(),
        attempted_open: false,
        attempted_start: false,
        closed: false,
        close_result: None,
        fault: None,
        ready: false,
    };
    for stage in OPEN_ORDER {
        // Even a failed foreign call may have partially acquired state.
        if stage == Stage::OpenProbe {
            session.attempted_open = true;
        }
        if stage == Stage::StartRtt {
            session.attempted_start = true;
        }
        if session.vendor.action(stage, &session.config).is_err() {
            return Err(match session.close() {
                Ok(()) => Error::StageFailed(stage),
                Err(cleanup) => Error::CleanupFailed {
                    operation: stage,
                    cleanup,
                },
            });
        }
    }
    // Start is not confirmation that the control block exists. Data is gated by catalog().
    Ok(session)
}
impl<V: Vendor> Session<'_, V> {
    pub fn catalog(&mut self) -> Result<Catalog, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        match self.vendor.catalog() {
            Ok(catalog) if catalog.allows(&self.config) => {
                self.ready = true;
                Ok(catalog)
            }
            Ok(_) => {
                self.ready = false;
                self.fault = Some(Error::InvalidCatalog);
                Err(Error::InvalidCatalog)
            }
            Err(-2) => {
                self.ready = false;
                Err(Error::NotReady)
            }
            Err(code) => {
                self.ready = false;
                self.fault = Some(Error::Vendor(code));
                Err(Error::Vendor(code))
            }
        }
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        if !self.ready {
            return Err(Error::NotReady);
        }
        if buf.is_empty() || buf.len() > MAX_IO {
            return Err(Error::InvalidCount);
        }
        let n = self.vendor.read(self.config.up, buf);
        self.count(n, buf.len())
    }
    pub fn write(&mut self, buf: &[u8]) -> Result<usize, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        if !self.ready {
            return Err(Error::NotReady);
        }
        let channel = self.config.down.ok_or(Error::DownDisabled)?;
        if buf.is_empty() || buf.len() > MAX_IO {
            return Err(Error::InvalidCount);
        }
        let n = self.vendor.write(channel, buf);
        self.count(n, buf.len())
    }
    fn count(&mut self, n: i32, requested: usize) -> Result<usize, Error> {
        if n == -2 {
            self.ready = false;
            return Err(Error::NotReady);
        }
        let Ok(n) = usize::try_from(n) else {
            self.ready = false;
            self.fault = Some(Error::Vendor(n));
            return Err(Error::Vendor(n));
        };
        if n > requested {
            self.ready = false;
            self.fault = Some(Error::InvalidCount);
            Err(Error::InvalidCount)
        } else {
            Ok(n)
        }
    }
    /// Always try both releases exactly once. No reset/halt/go or retry command exists here.
    pub fn close(&mut self) -> Result<(), Stage> {
        if let Some(result) = self.close_result {
            return result;
        }
        self.closed = true;
        self.ready = false;
        let stop = if self.attempted_start {
            self.vendor
                .action(Stage::StopRtt, &self.config)
                .map_err(|_| Stage::StopRtt)
        } else {
            Ok(())
        };
        let close = if self.attempted_open {
            self.vendor
                .action(Stage::CloseProbe, &self.config)
                .map_err(|_| Stage::CloseProbe)
        } else {
            Ok(())
        };
        // A close failure means probe release isn't established and has precedence.
        let result = close.and(stop);
        self.close_result = Some(result);
        result
    }
}
impl<V: Vendor> Drop for Session<'_, V> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// A private pipe format sketch. Strict framing before allocation, no text commands,
/// filenames, raw vendor API invocations, sockets or arbitrary device memory requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Opcode {
    Catalog = 1,
    Read = 2,
    Write = 3,
    Close = 4,
}
impl TryFrom<u8> for Opcode {
    type Error = io::Error;
    fn try_from(n: u8) -> io::Result<Self> {
        match n {
            1 => Ok(Self::Catalog),
            2 => Ok(Self::Read),
            3 => Ok(Self::Write),
            4 => Ok(Self::Close),
            _ => Err(invalid()),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub seq: u32,
    pub reply: bool,
    pub opcode: Opcode,
    pub payload: Vec<u8>,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid RTT worker frame")
}
impl Frame {
    fn valid(&self) -> bool {
        if self.seq == 0 || self.payload.len() > MAX_FRAME {
            return false;
        }
        if self.reply {
            return self.valid_reply();
        }
        match self.opcode {
            Opcode::Catalog | Opcode::Close => self.payload.is_empty(),
            Opcode::Read => self
                .payload
                .as_slice()
                .try_into()
                .ok()
                .map(u32::from_le_bytes)
                .is_some_and(|n| n > 0 && n as usize <= MAX_IO),
            Opcode::Write => !self.payload.is_empty() && self.payload.len() <= MAX_IO,
        }
    }
    fn valid_reply(&self) -> bool {
        let Some((&status, body)) = self.payload.split_first() else {
            return false;
        };
        if status == 1 {
            return body
                .try_into()
                .ok()
                .map(i32::from_le_bytes)
                .is_some_and(|code| code < 0);
        }
        if status != 0 {
            return false;
        }
        match self.opcode {
            Opcode::Catalog => valid_catalog_payload(body),
            Opcode::Read => body.len() <= MAX_IO,
            Opcode::Write => body
                .try_into()
                .ok()
                .map(u32::from_le_bytes)
                .is_some_and(|n| n as usize <= MAX_IO),
            Opcode::Close => body.is_empty(),
        }
    }
    fn count(&self) -> Option<usize> {
        match (self.reply, self.opcode) {
            (false, Opcode::Read) => {
                Some(u32::from_le_bytes(self.payload.as_slice().try_into().ok()?) as usize)
            }
            (false, Opcode::Write) => Some(self.payload.len()),
            (true, Opcode::Read) if self.payload.first() == Some(&0) => {
                Some(self.payload.len() - 1)
            }
            (true, Opcode::Write) if self.payload.first() == Some(&0) => {
                Some(u32::from_le_bytes(self.payload[1..].try_into().ok()?) as usize)
            }
            _ => None,
        }
    }
    pub fn put(&self, mut w: impl io::Write) -> io::Result<()> {
        if !self.valid() {
            return Err(invalid());
        }
        let mut h = [0u8; 16];
        h[..4].copy_from_slice(b"JRTT");
        h[4] = VERSION;
        h[5] = u8::from(self.reply);
        h[6] = self.opcode as u8;
        h[8..12].copy_from_slice(&self.seq.to_le_bytes());
        h[12..16].copy_from_slice(&(self.payload.len() as u32).to_le_bytes());
        w.write_all(&h)?;
        w.write_all(&self.payload)
    }
    pub fn get(mut r: impl io::Read) -> io::Result<Self> {
        let mut h = [0u8; 16];
        r.read_exact(&mut h)?;
        if &h[..4] != b"JRTT" || h[4] != VERSION || h[5] > 1 || h[7] != 0 {
            return Err(invalid());
        }
        let opcode = Opcode::try_from(h[6])?;
        let seq = u32::from_le_bytes(h[8..12].try_into().unwrap());
        let len = u32::from_le_bytes(h[12..16].try_into().unwrap()) as usize;
        if seq == 0 || len > MAX_FRAME {
            return Err(invalid());
        }
        let mut payload = vec![0u8; len];
        r.read_exact(&mut payload)?;
        let frame = Self {
            seq,
            reply: h[5] == 1,
            opcode,
            payload,
        };
        if !frame.valid() {
            return Err(invalid());
        }
        Ok(frame)
    }
}
// Wire catalog: count(up), count(down), then each number, little-endian
// capacity, UTF8 byte length and name. No implicit or duplicate channel IDs.
fn valid_catalog_payload(body: &[u8]) -> bool {
    if body.len() < 2 {
        return false;
    }
    let counts = [body[0], body[1]];
    let mut rest = &body[2..];
    for count in counts {
        if usize::from(count) > MAX_CHANNELS {
            return false;
        }
        let mut seen = [false; MAX_CHANNELS];
        for _ in 0..count {
            if rest.len() < 6 {
                return false;
            }
            let channel = usize::from(rest[0]);
            let cap = u32::from_le_bytes(rest[1..5].try_into().unwrap());
            let len = usize::from(rest[5]);
            if channel >= MAX_CHANNELS
                || seen[channel]
                || cap == 0
                || len > 128
                || rest.len() < 6 + len
                || std::str::from_utf8(&rest[6..6 + len]).is_err()
            {
                return false;
            }
            seen[channel] = true;
            rest = &rest[6 + len..];
        }
    }
    rest.is_empty()
}

/// Single in-flight request; wrong direction, reused sequence or opcode mismatch
/// invalidates the whole pipe. Never auto-retry a write with uncertain outcome.
#[derive(Debug, Default)]
pub struct Sequence {
    next: u32,
    pending: Option<(u32, Opcode, Option<usize>)>,
    failed: bool,
    retired: bool,
}
impl Sequence {
    pub fn request(&mut self, opcode: Opcode, payload: Vec<u8>) -> io::Result<Frame> {
        if self.failed || self.retired || self.pending.is_some() {
            return Err(invalid());
        }
        let seq = self.next.checked_add(1).ok_or_else(invalid)?;
        let frame = Frame {
            seq,
            reply: false,
            opcode,
            payload,
        };
        if !frame.valid() {
            return Err(invalid());
        }
        self.next = seq;
        self.pending = Some((seq, opcode, frame.count()));
        Ok(frame)
    }
    pub fn reply(&mut self, frame: &Frame) -> io::Result<()> {
        if self.failed
            || self.retired
            || !frame.reply
            || !frame.valid()
            || !self.pending.is_some_and(|(seq, op, limit)| {
                seq == frame.seq
                    && op == frame.opcode
                    && frame
                        .count()
                        .is_none_or(|n| limit.is_some_and(|max| n <= max))
            })
        {
            self.failed = true;
            self.pending = None;
            return Err(invalid());
        }
        self.pending = None;
        if frame.opcode == Opcode::Close {
            self.retired = true;
        }
        Ok(())
    }
    pub fn abandon(&mut self) {
        self.failed = true;
        self.pending = None;
    }
}
