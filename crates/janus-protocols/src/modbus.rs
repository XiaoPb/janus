//! Strict, bounded Modbus request/reply codec (FC01–06, FC0F, FC10).
//! Addresses are zero-based wire addresses; register values are raw u16.
//! Each decoder belongs to exactly one request and transport epoch; discard it
//! on timeout/disconnect. No scanning/resynchronization or automatic retry.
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
pub struct WriteRequest {
    pub unit: u8,
    pub address: u16,
    pub values: WriteValues,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteValues {
    SingleCoil(bool),
    SingleRegister(u16),
    MultipleCoils(Vec<bool>),
    MultipleRegisters(Vec<u16>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Read(ReadRequest),
    Write(WriteRequest),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteAck {
    pub function: u8,
    pub address: u16,
    /// The exact value for FC05/06, or count for FC0F/10.
    pub echo: u16,
}

impl WriteRequest {
    pub fn function(&self) -> u8 {
        match self.values {
            WriteValues::SingleCoil(_) => 5,
            WriteValues::SingleRegister(_) => 6,
            WriteValues::MultipleCoils(_) => 15,
            WriteValues::MultipleRegisters(_) => 16,
        }
    }

    pub fn quantity(&self) -> usize {
        match &self.values {
            WriteValues::SingleCoil(_) | WriteValues::SingleRegister(_) => 1,
            WriteValues::MultipleCoils(values) => values.len(),
            WriteValues::MultipleRegisters(values) => values.len(),
        }
    }

    pub fn validate(&self, mode: Mode) -> Result<(), ModbusError> {
        if !valid_unit(mode, self.unit) {
            return Err(ModbusError::InvalidUnit);
        }
        let max = match self.values {
            WriteValues::SingleCoil(_) | WriteValues::SingleRegister(_) => 1,
            WriteValues::MultipleCoils(_) => 1968,
            WriteValues::MultipleRegisters(_) => 123,
        };
        let count = self.quantity();
        if !(1..=max).contains(&count) {
            return Err(ModbusError::InvalidQuantity);
        }
        if usize::from(self.address) + count > 65536 {
            return Err(ModbusError::AddressOverflow);
        }
        Ok(())
    }

    fn expected_ack(&self) -> WriteAck {
        let echo = match self.values {
            WriteValues::SingleCoil(value) => {
                if value {
                    0xff00
                } else {
                    0
                }
            }
            WriteValues::SingleRegister(value) => value,
            _ => self.quantity() as u16,
        };
        WriteAck {
            function: self.function(),
            address: self.address,
            echo,
        }
    }

    pub fn encode(&self, mode: Mode, transaction_id: u16) -> Result<Vec<u8>, ModbusError> {
        self.validate(mode)?;
        let ack = self.expected_ack();
        // Build a bounded PDU; multiple writes add an explicit byte count.
        let mut pdu = Vec::with_capacity(253);
        pdu.push(ack.function);
        pdu.extend(ack.address.to_be_bytes());
        pdu.extend(ack.echo.to_be_bytes());
        match &self.values {
            WriteValues::MultipleCoils(values) => {
                let count = values.len().div_ceil(8);
                pdu.push(count as u8);
                for chunk in values.chunks(8) {
                    let packed = chunk
                        .iter()
                        .enumerate()
                        .fold(0u8, |b, (i, value)| b | (u8::from(*value) << i));
                    pdu.push(packed);
                }
            }
            WriteValues::MultipleRegisters(values) => {
                pdu.push((values.len() * 2) as u8);
                for v in values {
                    pdu.extend(v.to_be_bytes());
                }
            }
            _ => {}
        }
        let mut bytes = Vec::with_capacity(260);
        if mode == Mode::Tcp {
            bytes.extend(transaction_id.to_be_bytes());
            bytes.extend([0, 0]);
            bytes.extend(((pdu.len() + 1) as u16).to_be_bytes());
        }
        bytes.push(self.unit);
        bytes.extend(pdu);
        if mode == Mode::Rtu {
            bytes.extend(crc16(&bytes).to_le_bytes());
        }
        Ok(bytes)
    }
}

impl Operation {
    pub fn validate(&self, mode: Mode) -> Result<(), ModbusError> {
        match self {
            Self::Read(request) => request.validate(mode),
            Self::Write(request) => request.validate(mode),
        }
    }
    pub fn encode(&self, mode: Mode, transaction_id: u16) -> Result<Vec<u8>, ModbusError> {
        match self {
            Self::Read(request) => request.encode(mode, transaction_id),
            Self::Write(request) => request.encode(mode, transaction_id),
        }
    }
    pub fn unit(&self) -> u8 {
        match self {
            Self::Read(r) => r.unit,
            Self::Write(r) => r.unit,
        }
    }
    pub fn address(&self) -> u16 {
        match self {
            Self::Read(r) => r.address,
            Self::Write(r) => r.address,
        }
    }
    pub fn function(&self) -> u8 {
        match self {
            Self::Read(r) => r.function.code(),
            Self::Write(r) => r.function(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Bits(Vec<bool>),
    Registers(Vec<u16>),
    WriteAck(WriteAck),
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
    UnexpectedEcho,
    InvalidPadding,
    InvalidCrc,
    ExtraData,
    DecoderFinished,
}

impl fmt::Display for ModbusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUnit => "Invalid Modbus unit identifier",
            Self::InvalidQuantity => "Invalid Modbus quantity",
            Self::AddressOverflow => "Modbus address range exceeds 65535",
            Self::InvalidHeader => "Invalid Modbus TCP header",
            Self::InvalidLength => "Invalid Modbus frame length or byte count",
            Self::UnexpectedTransaction => "Unexpected Modbus transaction identifier",
            Self::UnexpectedUnit => "Unexpected Modbus response unit",
            Self::UnexpectedFunction => "Unexpected Modbus response function",
            Self::UnexpectedEcho => "Unexpected Modbus write acknowledgement echo",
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
    operation: Operation,
    transaction_id: u16,
    frame: Vec<u8>,
    finished: bool,
}
impl ReplyDecoder {
    pub fn new(mode: Mode, request: ReadRequest, transaction_id: u16) -> Result<Self, ModbusError> {
        Self::new_operation(mode, Operation::Read(request), transaction_id)
    }
    pub fn new_operation(
        mode: Mode,
        operation: Operation,
        transaction_id: u16,
    ) -> Result<Self, ModbusError> {
        operation.validate(mode)?;
        if mode == Mode::Tcp && transaction_id == 0 {
            return Err(ModbusError::UnexpectedTransaction);
        }
        Ok(Self {
            mode,
            operation,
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
        if self.frame[0] != self.operation.unit() {
            return Err(ModbusError::UnexpectedUnit);
        }
        let fc = self.operation.function();
        let total = if self.frame[1] == fc | 0x80 {
            5
        } else if self.frame[1] == fc {
            match self.operation {
                Operation::Read(request) => {
                    if !self.fill(&mut bytes, 3) {
                        return Ok(None);
                    }
                    let count = request.response_bytes();
                    if usize::from(self.frame[2]) != count {
                        return Err(ModbusError::InvalidLength);
                    }
                    5 + count
                }
                Operation::Write(_) => 8,
            }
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
        if unit != self.operation.unit() {
            return Err(ModbusError::UnexpectedUnit);
        }
        let fc = self.operation.function();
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
        let request = match &self.operation {
            Operation::Write(request) => {
                if pdu.len() != 5 {
                    return Err(ModbusError::InvalidLength);
                }
                let expected = request.expected_ack();
                let actual = WriteAck {
                    function,
                    address: u16::from_be_bytes([pdu[1], pdu[2]]),
                    echo: u16::from_be_bytes([pdu[3], pdu[4]]),
                };
                return if actual == expected {
                    Ok(Reply::WriteAck(actual))
                } else {
                    Err(ModbusError::UnexpectedEcho)
                };
            }
            Operation::Read(request) => *request,
        };
        let count = request.response_bytes();
        if pdu.len() != count + 2 || usize::from(pdu[1]) != count {
            return Err(ModbusError::InvalidLength);
        }
        let data = &pdu[2..];
        if request.function.bits() {
            let n = usize::from(request.quantity);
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

// A stale reply cannot be checked against a previous request's exact echo or quantity,
// but its unit, supported function, PDU layout and count still must be valid.
fn validate_stale(unit: u8, pdu: &[u8]) -> Result<(), ModbusError> {
    if !valid_unit(Mode::Tcp, unit) {
        return Err(ModbusError::InvalidUnit);
    }
    let function = *pdu.first().ok_or(ModbusError::InvalidLength)?;
    if matches!(function, 0x81..=0x86 | 0x8f | 0x90) {
        return if pdu.len() == 2 {
            Ok(())
        } else {
            Err(ModbusError::InvalidLength)
        };
    }
    if matches!(function, 5 | 6 | 15 | 16) {
        if pdu.len() != 5 {
            return Err(ModbusError::InvalidLength);
        }
        let address = u16::from_be_bytes([pdu[1], pdu[2]]);
        let echo = u16::from_be_bytes([pdu[3], pdu[4]]);
        match function {
            5 if !matches!(echo, 0 | 0xff00) => return Err(ModbusError::UnexpectedEcho),
            15 | 16 => {
                let max = if function == 15 { 1968 } else { 123 };
                if !(1..=max).contains(&echo) {
                    return Err(ModbusError::InvalidQuantity);
                }
                if u32::from(address) + u32::from(echo) > 65536 {
                    return Err(ModbusError::AddressOverflow);
                }
            }
            _ => {}
        }
        return Ok(());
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
