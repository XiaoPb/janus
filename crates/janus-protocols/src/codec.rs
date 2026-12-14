//! Pure line codec for live sessions and offline protocol previews. No I/O or global state.
use crate::PlainTextProtocol;
use crate::plain_text::{MAX_PENDING_BYTES, PROTOCOL_ID};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolDescriptor {
    pub id: &'static str,
    pub version: u16,
    pub name: &'static str,
    pub max_frame_bytes: usize,
}

pub const PLAIN_TEXT_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: PROTOCOL_ID,
    version: 1,
    name: "Plain text",
    max_frame_bytes: MAX_PENDING_BYTES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    InvalidUtf8,
    InvalidNumber,
    InvalidField,
    FrameTooLong,
    IncompleteFrame,
    EmptyCommand,
    MultipleCommands,
    UnknownProtocol,
    DuplicateProtocol,
    InvalidHex,
    InvalidFrame,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUtf8 => "Invalid UTF-8",
            Self::InvalidNumber => "Expected a finite number",
            Self::InvalidField => "Expected a single line and valid field name",
            Self::FrameTooLong => "Frame exceeds byte limit",
            Self::IncompleteFrame => "Missing line terminator (LF)",
            Self::EmptyCommand => "Empty command",
            Self::MultipleCommands => "Expected a single command",
            Self::UnknownProtocol => "Unknown protocol version",
            Self::DuplicateProtocol => "Protocol version already registered",
            Self::InvalidFrame => "Malformed binary protocol frame",
            Self::InvalidHex => "Expected whole hexadecimal bytes",
        })
    }
}

impl std::error::Error for CodecError {}

#[derive(Debug, Clone, PartialEq)]
pub enum DecodeEvent {
    Sample { channel: String, value: f64 },
    Text(String),
    Diagnostic(CodecError),
}

/// Each stream, binding revision or preview must have its own instance.
pub trait Codec: Send {
    fn feed(&mut self, bytes: &[u8]) -> Vec<DecodeEvent>;
    /// On EOF, a gap or a binding change, never promote partial text to a sample.
    fn finish(&mut self) -> Option<DecodeEvent>;
    fn encode(&self, command: &str) -> Result<Vec<u8>, CodecError>;
}

type Factory = fn() -> Box<dyn Codec>;

/// Built-in factories only. Exact identity, with no version fallback.
/// Descriptors are contiguous so the UI can borrow the catalog without cloning it.
pub struct Registry {
    descriptors: Vec<ProtocolDescriptor>,
    factories: Vec<Factory>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            descriptors: vec![PLAIN_TEXT_V1],
            factories: vec![|| Box::<TextCodec>::default()],
        }
    }
}

impl Registry {
    pub fn descriptors(&self) -> &[ProtocolDescriptor] {
        &self.descriptors
    }

    fn index(&self, id: &str, version: u16) -> Option<usize> {
        self.descriptors
            .iter()
            .position(|d| d.id == id && d.version == version)
    }

    pub fn register(
        &mut self,
        descriptor: ProtocolDescriptor,
        factory: Factory,
    ) -> Result<(), CodecError> {
        if self.index(descriptor.id, descriptor.version).is_some() {
            return Err(CodecError::DuplicateProtocol);
        }
        if descriptor.id.trim().is_empty()
            || descriptor.name.trim().is_empty()
            || descriptor.max_frame_bytes == 0
            || descriptor.version == 0
        {
            return Err(CodecError::InvalidField);
        }
        self.descriptors.push(descriptor);
        self.factories.push(factory);
        Ok(())
    }

    pub fn create(&self, id: &str, version: u16) -> Result<Box<dyn Codec>, CodecError> {
        let index = self.index(id, version).ok_or(CodecError::UnknownProtocol)?;
        Ok((self.factories[index])())
    }
}

/// Decode exactly one transport-framed line, with or without its LF/CRLF.
/// The caller retains the unmodified bytes for logging. For arbitrary chunks
/// use a per-session [TextCodec] instead; an unfinished chunk is not a line.
pub fn decode_plain_line(bytes: &[u8]) -> DecodeEvent {
    let body = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(bytes);
    decode_body(body)
}

fn decode_body(body: &[u8]) -> DecodeEvent {
    if body.len() > MAX_PENDING_BYTES {
        return DecodeEvent::Diagnostic(CodecError::FrameTooLong);
    }
    let Ok(line) = std::str::from_utf8(body) else {
        return DecodeEvent::Diagnostic(CodecError::InvalidUtf8);
    };
    match parse_body(line) {
        Ok(Some((key, value))) => DecodeEvent::Sample {
            channel: key.to_owned(),
            value,
        },
        Ok(None) => DecodeEvent::Text(line.to_owned()),
        Err(error) => DecodeEvent::Diagnostic(error),
    }
}

/// Borrow the channel name from one complete line without allocating.
pub fn parse_key_value(line: &str) -> Option<(&str, f64)> {
    let body = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line);
    if body.len() > MAX_PENDING_BYTES {
        return None;
    }
    parse_body(body).ok().flatten()
}

fn parse_body(line: &str) -> Result<Option<(&str, f64)>, CodecError> {
    if line.contains(['\r', '\n']) {
        return Err(CodecError::InvalidField);
    }
    let Some((key, number)) = line.split_once('=') else {
        return Ok(None);
    };
    let key = key.trim();
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(CodecError::InvalidField);
    }
    match number.trim().parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(Some((key, value))),
        _ => Err(CodecError::InvalidNumber),
    }
}

/// Unlike the lossy terminal display, a damaged frame must never yield a numeric suffix.
#[derive(Default)]
pub struct TextCodec {
    pending: Vec<u8>,
    discarding: bool,
}

impl TextCodec {
    pub(crate) fn feed_lines(
        &mut self,
        bytes: &[u8],
        decode: impl Fn(&[u8]) -> DecodeEvent,
    ) -> Vec<DecodeEvent> {
        let mut events = Vec::new();
        for &byte in bytes {
            if self.discarding {
                if byte == b'\n' {
                    self.discarding = false;
                }
            } else if byte == b'\n' {
                let data = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
                events.push(decode(data));
                self.pending.clear();
            } else if self.pending.len() < MAX_PENDING_BYTES
                || (self.pending.len() == MAX_PENDING_BYTES && byte == b'\r')
            {
                // One extra byte is allowed only for the CR in CRLF.
                self.pending.push(byte);
            } else {
                self.pending.clear();
                self.discarding = true;
                events.push(DecodeEvent::Diagnostic(CodecError::FrameTooLong));
            }
        }
        events
    }
}

impl Codec for TextCodec {
    fn feed(&mut self, bytes: &[u8]) -> Vec<DecodeEvent> {
        self.feed_lines(bytes, decode_body)
    }

    fn finish(&mut self) -> Option<DecodeEvent> {
        self.discarding = false;
        let incomplete = !self.pending.is_empty();
        self.pending.clear();
        incomplete.then_some(DecodeEvent::Diagnostic(CodecError::IncompleteFrame))
    }

    fn encode(&self, command: &str) -> Result<Vec<u8>, CodecError> {
        let body = command
            .strip_suffix("\r\n")
            .or_else(|| command.strip_suffix('\n'))
            .unwrap_or(command);
        if body.trim().is_empty() {
            return Err(CodecError::EmptyCommand);
        }
        if body.contains(['\r', '\n']) {
            return Err(CodecError::MultipleCommands);
        }
        if body.len() > MAX_PENDING_BYTES {
            return Err(CodecError::FrameTooLong);
        }
        Ok(PlainTextProtocol::default().encode(command))
    }
}
