//! Narrow UI contract for local protocol exploration. No device or binding state.
use janus_protocols::{Codec, CodecError, DecodeEvent, ProtocolDescriptor, Registry, TextCodec};

/// A preview starts with a fresh decoder, never with a live stream's partial frame.
pub trait AppFacade {
    fn protocols(&self) -> &[ProtocolDescriptor];
    fn preview_text(&self, bytes: &[u8]) -> Vec<DecodeEvent>;
    fn preview_command(&self, command: &str) -> Result<Vec<u8>, CodecError>;
}

/// In-memory only. Intentionally exposes no send, discovery or file operations.
#[derive(Default)]
pub struct MockFacade {
    registry: Registry,
}

impl AppFacade for MockFacade {
    fn protocols(&self) -> &[ProtocolDescriptor] {
        self.registry.descriptors()
    }

    fn preview_text(&self, bytes: &[u8]) -> Vec<DecodeEvent> {
        let mut codec = TextCodec::default();
        let mut result = codec.feed(bytes);
        result.extend(codec.finish());
        result
    }

    fn preview_command(&self, command: &str) -> Result<Vec<u8>, CodecError> {
        TextCodec::default().encode(command)
    }
}

/// Parse whole hexadecimal bytes. Whitespace may separate bytes but not nibbles.
/// Reject incomplete input rather than silently returning a valid prefix.
pub fn decode_hex(input: &str) -> Result<Vec<u8>, CodecError> {
    let mut bytes = Vec::new();
    for token in input.split_whitespace() {
        let (pairs, remainder) = token.as_bytes().as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(CodecError::InvalidHex);
        }
        for pair in pairs {
            let hi = (pair[0] as char)
                .to_digit(16)
                .ok_or(CodecError::InvalidHex)?;
            let lo = (pair[1] as char)
                .to_digit(16)
                .ok_or(CodecError::InvalidHex)?;
            bytes.push(((hi << 4) | lo) as u8);
        }
    }
    if bytes.is_empty() {
        return Err(CodecError::InvalidHex);
    }
    Ok(bytes)
}
