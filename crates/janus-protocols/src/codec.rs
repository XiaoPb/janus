//! Shared descriptors, codec interface and registry.
use crate::{PLAIN_TEXT_V1, TextCodec};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolDescriptor {
    pub id: &'static str,
    pub version: u16,
    pub name: &'static str,
    pub max_frame_bytes: usize,
}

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
