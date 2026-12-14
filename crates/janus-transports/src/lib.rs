//! L0 transport layer for Janus.
//!
//! The transport layer owns one thing: bytes. It exposes a byte-level
//! [`Transport`] abstraction with serial and loopback TCP implementations, and it never
//! interprets protocols or touches the GPUI UI.

pub mod mqtt;
mod serial;
mod tcp;
pub use tcp::TcpTransport;

pub use serial::{SerialConfig, SerialError, SerialPortInfo, SerialTransport, list_serial_ports};

use parking_lot::Mutex;
use std::{
    sync::{Arc, mpsc},
    time::Instant,
};

use janus_core::Direction;
use thiserror::Error;

/// Errors shared by every transport implementation.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum TransportError {
    #[error("transport is not open")]
    NotOpen,
    #[error("transport is already open")]
    AlreadyOpen,
    #[error("invalid configuration: {0}")]
    InvalidConfiguration(String),
    #[error("open failed: {0}")]
    OpenFailed(String),
    #[error("serial error: {0}")]
    Serial(#[from] SerialError),
    #[error("operation failed: {0}")]
    Operation(String),
}

/// One chunk of bytes observed on a transport, in either direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataPacket {
    pub timestamp: Instant,
    pub direction: Direction,
    pub payload: Vec<u8>,
}

/// Notification delivered to subscribers when a reader hits end of life.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportEvent {
    Open,
    Disconnected { reason: String },
    Error(TransportError),
}

/// Byte oriented transport abstraction.
///
/// Implementations decode nothing: received bytes are handed to subscribers as
/// [`DataPacket`]s so an upper layer can apply a protocol decoder.
pub trait Transport {
    /// Opens the underlying device every implementation is responsible for.
    fn open(&mut self) -> Result<(), TransportError>;

    /// Writes raw bytes to the device. Requires an open transport.
    fn send(&mut self, data: &[u8]) -> Result<(), TransportError>;

    /// Stops I/O and releases the device. Safe to call more than once.
    fn close(&mut self) -> Result<(), TransportError>;

    /// Subscribes to received bytes; every call returns an independent stream.
    fn subscribe(&self) -> mpsc::Receiver<DataPacket>;

    /// Subscribes to lifecycle events. Only the latest subscription is kept.
    fn subscribe_events(&self) -> mpsc::Receiver<TransportEvent>;
}
/// Receivers that receive every byte observed by the transport.
#[derive(Clone)]
struct Subscribers<T: Clone + Send + 'static> {
    inner: Arc<Mutex<Vec<mpsc::Sender<T>>>>,
}

impl<T: Clone + Send + 'static> Default for Subscribers<T> {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl<T: Clone + Send + 'static> Subscribers<T> {
    fn subscribe(&self) -> mpsc::Receiver<T> {
        let (sender, receiver) = mpsc::channel();
        self.inner.lock().push(sender);
        receiver
    }

    fn publish(&self, value: &T) {
        self.inner
            .lock()
            .retain(|sender| sender.send(value.clone()).is_ok());
    }
}

#[cfg(feature = "ble-native")]
pub mod ble;
