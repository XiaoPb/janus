//! L1 protocol layer for Janus.
//!
//! Protocols interpret bytes. They never open transports, publish app events or
//! hold UI state: the service layer drives them and forwards results.

pub mod plain_text;

pub use plain_text::PlainTextProtocol;

mod codec;
pub use codec::{Codec, CodecError, DecodeEvent, ProtocolDescriptor, Registry};
pub use plain_text::codec::{PLAIN_TEXT_V1, TextCodec, decode_plain_line, parse_key_value};

pub mod function_mask;
pub mod gh3220;
pub mod gh_rpc;
pub mod json_lines;
pub mod line_rules;
pub mod rpc;
pub mod session;
pub mod waveform;

pub mod capabilities;
pub mod command_schema;
pub mod csv_projection;
pub mod ota;
pub mod profile;
pub mod simple_schema;

pub mod modbus;

pub mod ble_gatt;
