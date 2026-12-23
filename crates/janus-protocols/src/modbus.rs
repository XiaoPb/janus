//! Strict, bounded Modbus read-only request/reply codec (FC01–04).
//! Addresses are zero-based wire addresses; register values are raw u16.
//! Each decoder belongs to exactly one request and transport epoch; discard it
//! on timeout/disconnect. No scanning/resynchronization or write functions.
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Tcp,
    Rtu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFunction {
    Coils,
    DiscreteInputs,
    HoldingRegisters,
    InputRegisters,
}

impl ReadFunction {
    pub const fn code(self) -> u8 {
        match self {
            Self::Coils => 1,
            Self::DiscreteInputs => 2,
            Self::HoldingRegisters => 3,
            Self::InputRegisters => 4,
        }
    }
    const fn bits(self) -> bool {
        matches!(self, Self::Coils | Self::DiscreteInputs)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadRequest {
    pub unit: u8,
    pub function: ReadFunction,
    pub address: u16,
    pub quantity: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Bits(Vec<bool>),
    Registers(Vec<u16>),
    Exception(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModbusError {
    InvalidUnit,
    InvalidQuantity,
    AddressOverflow,
    InvalidHeader,
    InvalidLength,
    UnexpectedTransaction,
    UnexpectedUnit,
    UnexpectedFunction,
    InvalidPadding,
    InvalidCrc,
    ExtraData,
    DecoderFinished,
}

impl fmt::Display for ModbusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUnit => "Invalid Modbus unit identifier",
            Self::InvalidQuantity => "Invalid Modbus read quantity",
            Self::AddressOverflow => "Modbus read address range exceeds 65535",
            Self::InvalidHeader => "Invalid Modbus TCP header",
            Self::InvalidLength => "Invalid Modbus frame length or byte count",
            Self::UnexpectedTransaction => "Unexpected Modbus transaction identifier",
            Self::UnexpectedUnit => "Unexpected Modbus response unit",
            Self::UnexpectedFunction => "Unexpected Modbus response function",
            Self::InvalidPadding => "Nonzero Modbus bit-response padding",
            Self::InvalidCrc => "Invalid Modbus RTU CRC",
            Self::ExtraData => "Unexpected extra Modbus response data",
            Self::DecoderFinished => "Modbus request decoder already finished",
        })
    }
}
impl std::error::Error for ModbusError {}

impl ReadRequest {
    pub fn validate(&self, mode: Mode) -> Result<(), ModbusError> {
        if !valid_unit(mode, self.unit) {
            return Err(ModbusError::InvalidUnit);
        }
        let max = if self.function.bits() { 2000 } else { 125 };
        if !(1..=max).contains(&self.quantity) {
            return Err(ModbusError::InvalidQuantity);
        }
        if u32::from(self.address) + u32::from(self.quantity) > 65536 {
            return Err(ModbusError::AddressOverflow);
        }
        Ok(())
    }
    pub fn encode(&self, mode: Mode, transaction_id: u16) -> Result<Vec<u8>, ModbusError> {
        self.validate(mode)?;
        let mut bytes = Vec::with_capacity(12);
        if mode == Mode::Tcp {
            bytes.extend(transaction_id.to_be_bytes());
            bytes.extend([0, 0, 0, 6]);
        }
        bytes.extend([self.unit, self.function.code()]);
        bytes.extend(self.address.to_be_bytes());
        bytes.extend(self.quantity.to_be_bytes());
        if mode == Mode::Rtu {
            bytes.extend(crc16(&bytes).to_le_bytes());
        }
        Ok(bytes)
    }
    fn response_bytes(self) -> usize {
        if self.function.bits() {
            usize::from(self.quantity).div_ceil(8)
        } else {
            usize::from(self.quantity) * 2
        }
    }
}

fn valid_unit(mode: Mode, unit: u8) -> bool {
    (1..=247).contains(&unit) || mode == Mode::Tcp && unit == 255
}
fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &b in bytes {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// A single-request decoder, storing at most one ADU (TCP 260, RTU 256).
/// A malformed frame, matching reply, or RTU trailing data terminates it.
/// TCP IDs are allocated monotonically from 1 without wrapping for a connection.
/// Only structurally valid replies to lower, nonzero IDs are treated as stale.
#[derive(Debug)]
pub struct ReplyDecoder {
    mode: Mode,
    request: ReadRequest,
    transaction_id: u16,
    frame: Vec<u8>,
    finished: bool,
}
impl ReplyDecoder {
    pub fn new(mode: Mode, request: ReadRequest, transaction_id: u16) -> Result<Self, ModbusError> {
        request.validate(mode)?;
        if mode == Mode::Tcp && transaction_id == 0 {
            return Err(ModbusError::UnexpectedTransaction);
        }
        Ok(Self {
            mode,
            request,
            transaction_id,
            frame: Vec::with_capacity(260),
            finished: false,
        })
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<Option<Reply>, ModbusError> {
        if self.finished {
            return Err(ModbusError::DecoderFinished);
        }
        let result = match self.mode {
            Mode::Tcp => self.push_tcp(bytes),
            Mode::Rtu => self.push_rtu(bytes),
        };
        if !matches!(result, Ok(None)) {
            self.finished = true;
        }
        result
    }

    fn fill(&mut self, bytes: &mut &[u8], target: usize) -> bool {
        let count = target.saturating_sub(self.frame.len()).min(bytes.len());
        self.frame.extend_from_slice(&bytes[..count]);
        *bytes = &bytes[count..];
        self.frame.len() >= target
    }

    fn push_tcp(&mut self, mut bytes: &[u8]) -> Result<Option<Reply>, ModbusError> {
        let mut result = None;
        while !bytes.is_empty() {
            if !self.fill(&mut bytes, 6) {
                break;
            }
            if self.frame[2..4] != [0, 0] {
                return Err(ModbusError::InvalidHeader);
            }
            let len = usize::from(u16::from_be_bytes([self.frame[4], self.frame[5]]));
            if !(2..=254).contains(&len) {
                return Err(ModbusError::InvalidLength);
            }
            if !self.fill(&mut bytes, 6 + len) {
                break;
            }
            let id = u16::from_be_bytes([self.frame[0], self.frame[1]]);
            let unit = self.frame[6];
            let pdu = &self.frame[7..];
            if id == self.transaction_id {
                if result.is_some() {
                    return Err(ModbusError::ExtraData);
                }
                result = Some(self.parse(unit, pdu)?);
            } else if id > 0 && id < self.transaction_id {
                validate_stale(unit, pdu)?;
            } else {
                return Err(ModbusError::UnexpectedTransaction);
            }
            self.frame.clear();
        }
        // No unowned partial ADU may be dropped after completing this decoder.
        if result.is_some() && !self.frame.is_empty() {
            return Err(ModbusError::ExtraData);
        }
        Ok(result)
    }

    fn push_rtu(&mut self, mut bytes: &[u8]) -> Result<Option<Reply>, ModbusError> {
        if !self.fill(&mut bytes, 2) {
            return Ok(None);
        }
        if self.frame[0] != self.request.unit {
            return Err(ModbusError::UnexpectedUnit);
        }
        let fc = self.request.function.code();
        let total = if self.frame[1] == fc | 0x80 {
            5
        } else if self.frame[1] == fc {
            if !self.fill(&mut bytes, 3) {
                return Ok(None);
            }
            let count = self.request.response_bytes();
            if usize::from(self.frame[2]) != count {
                return Err(ModbusError::InvalidLength);
            }
            5 + count
        } else {
            return Err(ModbusError::UnexpectedFunction);
        };
        if !self.fill(&mut bytes, total) {
            return Ok(None);
        }
        if !bytes.is_empty() {
            return Err(ModbusError::ExtraData);
        }
        if crc16(&self.frame[..total - 2]).to_le_bytes() != self.frame[total - 2..] {
            return Err(ModbusError::InvalidCrc);
        }
        Ok(Some(self.parse(self.frame[0], &self.frame[1..total - 2])?))
    }

    fn parse(&self, unit: u8, pdu: &[u8]) -> Result<Reply, ModbusError> {
        if unit != self.request.unit {
            return Err(ModbusError::UnexpectedUnit);
        }
        let fc = self.request.function.code();
        let function = *pdu.first().ok_or(ModbusError::InvalidLength)?;
        if function == fc | 0x80 {
            return if pdu.len() == 2 {
                Ok(Reply::Exception(pdu[1]))
            } else {
                Err(ModbusError::InvalidLength)
            };
        }
        if function != fc {
            return Err(ModbusError::UnexpectedFunction);
        }
        let count = self.request.response_bytes();
        if pdu.len() != count + 2 || usize::from(pdu[1]) != count {
            return Err(ModbusError::InvalidLength);
        }
        let data = &pdu[2..];
        if self.request.function.bits() {
            let n = usize::from(self.request.quantity);
            let rest = n % 8;
            if rest != 0 && data[count - 1] >> rest != 0 {
                return Err(ModbusError::InvalidPadding);
            }
            Ok(Reply::Bits(
                (0..n).map(|i| data[i / 8] & (1 << (i % 8)) != 0).collect(),
            ))
        } else {
            Ok(Reply::Registers(
                data.chunks_exact(2)
                    .map(|b| u16::from_be_bytes([b[0], b[1]]))
                    .collect(),
            ))
        }
    }
}

// A stale read reply cannot be checked against a previous request's quantity,
// but its unit, supported function, PDU layout and count still must be valid.
fn validate_stale(unit: u8, pdu: &[u8]) -> Result<(), ModbusError> {
    if !valid_unit(Mode::Tcp, unit) {
        return Err(ModbusError::InvalidUnit);
    }
    let function = *pdu.first().ok_or(ModbusError::InvalidLength)?;
    if (0x81..=0x84).contains(&function) {
        return if pdu.len() == 2 {
            Ok(())
        } else {
            Err(ModbusError::InvalidLength)
        };
    }
    if !(1..=4).contains(&function) {
        return Err(ModbusError::UnexpectedFunction);
    }
    let count = usize::from(*pdu.get(1).ok_or(ModbusError::InvalidLength)?);
    if !(1..=250).contains(&count) || pdu.len() != count + 2 || function >= 3 && count % 2 != 0 {
        return Err(ModbusError::InvalidLength);
    }
    Ok(())
}
