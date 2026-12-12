//! L1 protocol layer for Janus.
//!
//! Protocols interpret bytes. They never open transports, publish app events or
//! hold UI state: the service layer drives them and forwards results.

pub mod plain_text;

pub use plain_text::PlainTextProtocol;
