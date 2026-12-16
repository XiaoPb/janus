mod client;
pub use client::Rfc2217Client;

mod codec;
pub use codec::*;

mod server;
mod server_serial;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod tests;
pub use server::{Rfc2217Server, SerialEndpoint, ServerStatus};
