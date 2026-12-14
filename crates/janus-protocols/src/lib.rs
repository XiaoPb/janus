//! L1 protocol layer for Janus.
//!
//! Protocols interpret bytes. They never open transports, publish app events or
//! hold UI state: the service layer drives them and forwards results.

pub mod plain_text;

pub use plain_text::PlainTextProtocol;

mod codec;
pub use codec::{
    Codec, CodecError, DecodeEvent, PLAIN_TEXT_V1, ProtocolDescriptor, Registry, TextCodec,
    decode_plain_line, parse_key_value,
};
pub mod gh3220;
pub mod gh_rpc;
pub mod json_lines;
pub mod line_rules;
pub mod rpc;
pub mod session;

pub mod capabilities;
pub mod csv_projection;
pub mod profile;
