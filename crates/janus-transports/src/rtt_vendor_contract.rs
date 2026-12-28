//! Bounded private protocol and lifecycle contract for the installed vendor worker.
//! A synthetic implementation is not proof of vendor ABI, licence or safe USB attach.
use std::io;

pub const MAX_IO: usize = 16 * 1024;
pub const MAX_CATALOG_CHANNELS: usize = 255; // u8::MAX is absent-selection sentinel
pub const MAX_SELECTED_UP: usize = 16;
const MAX_NAME: usize = 128;
pub const MAX_CATALOG_FRAME: usize = 3 + 2 * MAX_CATALOG_CHANNELS * (6 + MAX_NAME);
// Frame ceiling is a catalog reply only; all other kinds have exact lower limits.
pub const MAX_FRAME: usize = MAX_CATALOG_FRAME;
pub const VERSION: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Resolve,
    DisableFirmwareUpgrade,
    SelectProbe,
    OpenProbe,
    ForceAttach,
    InhibitRetries,
    DisableStopMode,
    PreserveRunState,
    VerifyFirmware,
    InterfaceAndRate,
    SelectDevice,
    Connect,
    SetAddress,
    StartRtt,
    Catalog,
    StopRtt,
    CloseProbe,
}
pub const OPEN_ORDER: [Stage; 19] = [
    Stage::Resolve,
    Stage::DisableFirmwareUpgrade,
    Stage::ForceAttach,
    Stage::InhibitRetries,
    Stage::DisableStopMode,
    Stage::PreserveRunState,
    Stage::SelectProbe,
    Stage::OpenProbe,
    Stage::DisableFirmwareUpgrade,
    Stage::ForceAttach,
    Stage::InhibitRetries,
    Stage::DisableStopMode,
    Stage::PreserveRunState,
    Stage::VerifyFirmware,
    Stage::InterfaceAndRate,
    Stage::SelectDevice,
    Stage::Connect,
    Stage::SetAddress,
    Stage::StartRtt,
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unverified,
    CandidateChanged,
    LibraryLoad,
    AbiSymbolMissing,
    AbiSymbolOwner,
    RuntimeVersionMismatch,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub serial: u32,
    pub device: String,
    pub speed_khz: u32,
    pub address: u32,
    pub up: Option<u8>,
    pub additional_up: Vec<u8>,
    pub inspect_only: bool,
    pub down: Option<u8>,
}
impl Config {
    pub fn valid(&self) -> bool {
        let mut channels = self
            .up
            .into_iter()
            .chain(self.additional_up.iter().copied());
        let mut seen = [false; MAX_CATALOG_CHANNELS];
        let valid_up = channels.all(|channel| {
            let Some(slot) = seen.get_mut(usize::from(channel)) else {
                return false;
            };
            let unique = !*slot;
            *slot = true;
            unique
        });
        self.serial != 0
            && self.device.len() <= 128
            && !self.device.is_empty()
            && self
                .device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && (1..=50_000).contains(&self.speed_khz)
            && self
                .additional_up
                .len()
                .saturating_add(usize::from(self.up.is_some()))
                <= MAX_SELECTED_UP
            && self.address != 0
            && self.address % 4 == 0
            && self.address.checked_add(24).is_some()
            && valid_up
            && self
                .down
                .is_none_or(|n| usize::from(n) < MAX_CATALOG_CHANNELS)
            && if self.inspect_only {
                self.up.is_none() && self.additional_up.is_empty() && self.down.is_none()
            } else {
                self.up.is_some() || !self.additional_up.is_empty() || self.down.is_some()
            }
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
            list.len() <= MAX_CATALOG_CHANNELS
                && list.iter().enumerate().all(|(i, channel)| {
                    channel.capacity > 0
                        && channel.name.len() <= MAX_NAME
                        && !channel.name.chars().any(char::is_control)
                        && usize::from(channel.number) < MAX_CATALOG_CHANNELS
                        && list[..i].iter().all(|old| old.number != channel.number)
                })
        }
        valid(&self.up)
            && valid(&self.down)
            && config
                .up
                .into_iter()
                .chain(config.additional_up.iter().copied())
                .all(|n| self.up.iter().any(|c| c.number == n))
            && config
                .down
                .is_none_or(|n| self.down.iter().any(|c| c.number == n))
    }
}
pub trait Vendor {
    /// Positive actual runtime version from the verified installed library;
    /// unavailable is not authorization to enter the opening sequence.
    fn runtime_version(&self) -> u32;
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
    close_result: Option<CloseReceipt>,
    fault: Option<Error>,
    ready: bool,
    trace: Vec<(Stage, u32)>,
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
    open_admitted(vendor, config)
}
pub(super) fn open_admitted<'a, V: Vendor>(
    vendor: &'a mut V,
    config: &Config,
) -> Result<Session<'a, V>, Error> {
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
        trace: vec![],
    };
    for stage in OPEN_ORDER {
        // Even a failed foreign call may have partially acquired state.
        if stage == Stage::OpenProbe {
            session.attempted_open = true;
        }
        if stage == Stage::StartRtt {
            session.attempted_start = true;
        }
        let started = std::time::Instant::now();
        let result = session.vendor.action(stage, &session.config);
        session.trace.push((
            stage,
            started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
        ));
        if result.is_err() {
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
        let start = std::time::Instant::now();
        let result = self.vendor.catalog();
        self.trace.push((
            Stage::Catalog,
            start.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
        ));
        match result {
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
    pub fn open_receipt(&self, actual_version: u32) -> Vec<u8> {
        let mut out = vec![0];
        out.extend(actual_version.to_le_bytes());
        for (stage, ms) in &self.trace {
            out.push(*stage as u8);
            out.extend(ms.to_le_bytes())
        }
        out
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let channel = self.config.up.ok_or(Error::InvalidConfig)?;
        self.read_channel(channel, buf)
    }
    pub fn read_channel(&mut self, channel: u8, buf: &mut [u8]) -> Result<usize, Error> {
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
        if self.config.inspect_only
            || (self.config.up != Some(channel) && !self.config.additional_up.contains(&channel))
        {
            return Err(Error::InvalidConfig);
        }
        let n = self.vendor.read(channel, buf);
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
    /// Always try both releases exactly once. The evidence for stopping RTT
    /// (including the runtime-state check) is separate from probe release.
    pub fn close_receipt(&mut self) -> CloseReceipt {
        if let Some(receipt) = self.close_result {
            return receipt;
        }
        self.closed = true;
        self.ready = false;
        let stopped =
            !self.attempted_start || self.vendor.action(Stage::StopRtt, &self.config).is_ok();
        let released =
            !self.attempted_open || self.vendor.action(Stage::CloseProbe, &self.config).is_ok();
        let receipt = CloseReceipt { stopped, released };
        self.close_result = Some(receipt);
        receipt
    }

    /// Preserve the existing API and failure precedence for ordinary callers.
    pub fn close(&mut self) -> Result<(), Stage> {
        self.close_receipt().result()
    }
}
/// Private V6 close receipt. Stop failure is not a successful cleanup, even
/// if the exact probe has been closed. Unknown/malformed receipts never
/// establish release. Only the parent may combine this with clean child exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseReceipt {
    pub stopped: bool,
    pub released: bool,
}
impl CloseReceipt {
    pub fn result(self) -> Result<(), Stage> {
        if !self.released {
            Err(Stage::CloseProbe)
        } else if !self.stopped {
            Err(Stage::StopRtt)
        } else {
            Ok(())
        }
    }
    pub fn encode(self) -> Vec<u8> {
        let code: i32 = match (self.stopped, self.released) {
            (true, true) => return vec![0],
            (false, true) => -1015,
            (true, false) => -1016,
            (false, false) => -1017,
        };
        let mut payload = vec![1];
        payload.extend(code.to_le_bytes());
        payload
    }
    pub fn decode(payload: &[u8]) -> Option<Self> {
        match payload {
            [0] => Some(Self {
                stopped: true,
                released: true,
            }),
            [1, a, b, c, d] => match i32::from_le_bytes([*a, *b, *c, *d]) {
                -1015 => Some(Self {
                    stopped: false,
                    released: true,
                }),
                -1016 => Some(Self {
                    stopped: true,
                    released: false,
                }),
                -1017 => Some(Self {
                    stopped: false,
                    released: false,
                }),
                _ => None,
            },
            _ => None,
        }
    }
}

impl<V: Vendor> Drop for Session<'_, V> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// The parent sends an exact selected device and profile ID only after hello. No
/// path, command string, permissions or safety/evidence assertions cross the pipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    /// Windows: exact expected version from protected DLL metadata.
    /// POSIX: exact version when available, or absent only for a protected
    /// versionless explicit native candidate. This is not a permission;
    /// the worker independently verifies identity and runtime version.
    pub expected_version: Option<u32>,
    pub expected_digest: [u8; 32],
    /// Exact host-pinned platform file identity. Never logged.
    pub expected_file: [u8; 24],
    pub explicit: bool,
    pub vendor: u16,
    pub product: u16,
    pub interface: Option<u8>,
    pub usb_serial: String,
    pub config: Config,
}
impl OpenRequest {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        if self
            .expected_version
            .is_some_and(|v| v == 0 || v > i32::MAX as u32)
            || self.expected_version.is_none() && !(cfg!(unix) && self.explicit)
            || self.expected_digest == [0; 32]
            || self.expected_file == [0; 24]
            || self.vendor != 0x1366
            || self.product == 0
            || self.usb_serial.is_empty()
            || self.usb_serial.len() > 16
            || !self.usb_serial.bytes().all(|n| n.is_ascii_digit())
            || self.usb_serial.parse::<u32>().ok() != Some(self.config.serial)
            || !self.config.valid()
        {
            return Err(invalid());
        }
        let c = &self.config;
        let mut out =
            Vec::with_capacity(85 + c.additional_up.len() + c.device.len() + self.usb_serial.len());
        out.extend(self.expected_version.unwrap_or(0).to_le_bytes());
        out.extend(self.vendor.to_le_bytes());
        out.extend(self.product.to_le_bytes());
        out.push(u8::from(self.interface.is_some()));
        out.push(self.interface.unwrap_or(0));
        out.extend(c.serial.to_le_bytes());
        out.extend(c.address.to_le_bytes());
        out.extend(c.speed_khz.to_le_bytes());
        out.push(u8::from(c.inspect_only));
        out.push(c.up.unwrap_or(255));
        out.push(c.down.unwrap_or(255));
        out.push(c.additional_up.len() as u8);
        out.push(c.device.len() as u8);
        out.push(self.usb_serial.len() as u8);
        out.extend(self.expected_digest);
        out.extend(self.expected_file);
        out.push(u8::from(self.explicit));
        out.extend(&c.additional_up);
        out.extend(c.device.as_bytes());
        out.extend(self.usb_serial.as_bytes());
        Ok(out)
    }
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < 85
            || bytes[84] > 1
            || bytes[8] > 1
            || (bytes[8] == 0 && bytes[9] != 0)
            || bytes[22] > 1
        {
            return Err(invalid());
        }
        let more = usize::from(bytes[25]);
        let name = usize::from(bytes[26]);
        let id_len = usize::from(bytes[27]);
        if more > MAX_SELECTED_UP
            || name > 128
            || id_len > 16
            || bytes.len() != 85 + more + name + id_len
        {
            return Err(invalid());
        }
        let request = Self {
            expected_version: match u32::from_le_bytes(bytes[0..4].try_into().unwrap()) {
                0 => None,
                value => Some(value),
            },
            expected_digest: bytes[28..60].try_into().unwrap(),
            expected_file: bytes[60..84].try_into().unwrap(),
            explicit: bytes[84] == 1,
            vendor: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            product: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
            interface: (bytes[8] == 1).then_some(bytes[9]),
            usb_serial: std::str::from_utf8(&bytes[85 + more + name..])
                .map_err(|_| invalid())?
                .to_owned(),
            config: Config {
                serial: u32::from_le_bytes(bytes[10..14].try_into().unwrap()),
                address: u32::from_le_bytes(bytes[14..18].try_into().unwrap()),
                speed_khz: u32::from_le_bytes(bytes[18..22].try_into().unwrap()),
                inspect_only: bytes[22] == 1,
                up: (bytes[23] != 255).then_some(bytes[23]),
                down: (bytes[24] != 255).then_some(bytes[24]),
                additional_up: bytes[85..85 + more].to_vec(),
                device: std::str::from_utf8(&bytes[85 + more..85 + more + name])
                    .map_err(|_| invalid())?
                    .to_owned(),
            },
        };
        request.encode()?;
        Ok(request)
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
    Open = 5,
}
impl TryFrom<u8> for Opcode {
    type Error = io::Error;
    fn try_from(n: u8) -> io::Result<Self> {
        match n {
            1 => Ok(Self::Catalog),
            2 => Ok(Self::Read),
            3 => Ok(Self::Write),
            4 => Ok(Self::Close),
            5 => Ok(Self::Open),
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
fn payload_limit(reply: bool, opcode: Opcode) -> usize {
    match (reply, opcode) {
        (false, Opcode::Open) => 85 + MAX_SELECTED_UP + MAX_NAME + 16,
        (false, Opcode::Catalog | Opcode::Close) => 0,
        (false, Opcode::Read) => 5,
        (false, Opcode::Write) => MAX_IO,
        (true, Opcode::Open) => 1 + 4 + (OPEN_ORDER.len() + 1) * 5,
        (true, Opcode::Catalog) => MAX_FRAME,
        (true, Opcode::Read) => MAX_IO + 1,
        (true, Opcode::Close | Opcode::Write) => 5,
    }
}
impl Frame {
    fn valid(&self) -> bool {
        if self.seq == 0 || self.payload.len() > payload_limit(self.reply, self.opcode) {
            return false;
        }
        if self.reply {
            return self.valid_reply();
        }
        match self.opcode {
            Opcode::Catalog | Opcode::Close => self.payload.is_empty(),
            Opcode::Open => OpenRequest::decode(&self.payload).is_ok(),
            Opcode::Read => {
                self.payload.len() == 5
                    && usize::from(self.payload[0]) < MAX_CATALOG_CHANNELS
                    && u32::from_le_bytes(self.payload[1..5].try_into().unwrap()) > 0
                    && u32::from_le_bytes(self.payload[1..5].try_into().unwrap()) as usize <= MAX_IO
            }
            Opcode::Write => !self.payload.is_empty() && self.payload.len() <= MAX_IO,
        }
    }
    fn valid_reply(&self) -> bool {
        let Some((&status, body)) = self.payload.split_first() else {
            return false;
        };
        if status == 1 {
            if self.opcode == Opcode::Open {
                return decode_open_failure(body).is_some();
            }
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
            Opcode::Open => decode_open_receipt(body).is_some(),
        }
    }
    fn count(&self) -> Option<usize> {
        match (self.reply, self.opcode) {
            (false, Opcode::Read) => {
                Some(u32::from_le_bytes(self.payload.get(1..5)?.try_into().ok()?) as usize)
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
        if seq == 0 || len > payload_limit(h[5] == 1, opcode) {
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
/// V5 Open failures preserve the verified runtime version when available.
/// Factory/pre-verification failures use the reserved zero sentinel; other
/// opcode failures retain the original code-only body.
pub fn decode_open_failure(body: &[u8]) -> Option<(bool, i32, Option<u32>)> {
    if body.len() != 9 || body[0] > 1 {
        return None;
    }
    let is_vendor = body[0] == 1;
    let code = i32::from_le_bytes(body[1..5].try_into().ok()?);
    let version = u32::from_le_bytes(body[5..].try_into().ok()?);
    if code >= 0 || version > i32::MAX as u32 {
        return None;
    }
    let version = (version != 0).then_some(version);
    if is_vendor {
        // A raw native Catalog failure is only possible after runtime validation.
        version?;
    } else {
        // Typed codes are intentionally separate from arbitrary SDK integers.
        let admissible = if version.is_none() {
            matches!(code, -3005..=-3001 | -1003 | -1006)
        } else {
            matches!(code, -2 | -1001 | -1005 | -1006)
                || OPEN_ORDER
                    .iter()
                    .any(|stage| code == -2000 - i32::from(*stage as u8))
        };
        if !admissible {
            return None;
        }
    }
    Some((is_vendor, code, version))
}
/// V5 requires an actual positively identified library version in every
/// successful Open reply, followed by the exact ordered opening stages.
pub fn decode_open_receipt(body: &[u8]) -> Option<(u32, Vec<(u8, u32)>)> {
    let version = u32::from_le_bytes(body.get(..4)?.try_into().ok()?);
    if version == 0 || version > i32::MAX as u32 {
        return None;
    }
    Some((version, decode_stage_trace(body.get(4..)?)?))
}
/// Strict known ordered opening stages plus one successful catalog. No arbitrary
/// strings or vendor payloads may enter the application diagnostic log.
pub fn decode_stage_trace(body: &[u8]) -> Option<Vec<(u8, u32)>> {
    let expected = OPEN_ORDER.into_iter().chain([Stage::Catalog]);
    if body.len() != (OPEN_ORDER.len() + 1) * 5 {
        return None;
    }
    let mut out = vec![];
    for (chunk, stage) in body.chunks_exact(5).zip(expected) {
        if chunk[0] != stage as u8 {
            return None;
        }
        out.push((chunk[0], u32::from_le_bytes(chunk[1..].try_into().ok()?)))
    }
    Some(out)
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
        if usize::from(count) > MAX_CATALOG_CHANNELS {
            return false;
        }
        let mut seen = [false; MAX_CATALOG_CHANNELS];
        for _ in 0..count {
            if rest.len() < 6 {
                return false;
            }
            let channel = usize::from(rest[0]);
            let cap = u32::from_le_bytes(rest[1..5].try_into().unwrap());
            let len = usize::from(rest[5]);
            if channel >= MAX_CATALOG_CHANNELS
                || seen[channel]
                || cap == 0
                || len > MAX_NAME
                || rest.len() < 6 + len
                || !std::str::from_utf8(&rest[6..6 + len])
                    .is_ok_and(|name| !name.chars().any(char::is_control))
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
