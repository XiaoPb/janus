//! L0 transport layer for Janus.
//!
//! Use [`session::Session`] for ordered, nonblocking transport I/O across
//! serial, TCP, BLE and MQTT. [`Transport`] is the legacy synchronous byte
//! driver interface; application consumers subscribe through the service bus.

mod driver;
pub mod mqtt;
pub mod rtt;
pub mod session;
pub use session::Transport as SessionTransport;
mod serial;
mod tcp;
mod udp;
pub use tcp::TcpTransport;
pub use udp::{MAX_UDP_PAYLOAD, UdpConfig, UdpTransport};

#[cfg(all(windows, feature = "mcp-serial-unconfigured-open"))]
pub use serial::WindowsUnconfiguredSerial;
pub use serial::{SerialConfig, SerialError, SerialPortInfo, SerialTransport, list_serial_ports};
#[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
pub use serial::{WindowsConfiguredSerial, WindowsSerialCleanupWitness, WindowsSerialHandoffOwner};
#[cfg(all(windows, feature = "mcp-serial-identity"))]
pub use serial::{WindowsSerialIdentity, WindowsSerialIdentityError};

use parking_lot::Mutex;
use std::{
    sync::{Arc, mpsc},
    time::Instant,
};

use janus_core::Direction;
use thiserror::Error;

/// Outbound dial policy for a trusted local MCP client's direct connections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialScope {
    Local,
    Public,
}

impl DialScope {
    /// Apply to the exact numeric address passed to connect, including mapped IPv4.
    pub fn allows(self, address: std::net::IpAddr) -> bool {
        use std::net::IpAddr;
        let ip = address.to_canonical();
        if ip.is_unspecified() || ip.is_multicast() {
            return false;
        }
        let local = match ip {
            IpAddr::V4(ip) => {
                if ip.is_link_local()
                    || ip.is_broadcast()
                    || ip.octets()[0] == 0
                    || ip.octets()[0] >= 240
                {
                    return false;
                }
                ip.is_loopback() || ip.is_private()
            }
            IpAddr::V6(ip) => {
                if ip.is_unicast_link_local() {
                    return false;
                }
                ip.is_loopback() || ip.is_unique_local()
            }
        };
        local || self == Self::Public
    }
}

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
    #[error("{1}")]
    Io(std::io::ErrorKind, String),
    #[error("unsupported transport operation")]
    Unsupported,
    #[error("transport queue full")]
    QueueFull,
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

/// Manual UART output line changes. Opening a device never issues these commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialLineControl {
    Dtr(bool),
    Rts(bool),
    /// Assert or clear the break signal, not a byte in the TX stream.
    Break(bool),
}

/// UART modem input line levels, as reported by the underlying device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialLineStatus {
    pub cts: bool,
    pub dsr: bool,
    pub dcd: bool,
    pub ri: bool,
}

/// Byte oriented transport abstraction.
///
/// Implementations decode nothing: received bytes are handed to subscribers as
/// [`DataPacket`]s so an upper layer can apply a protocol decoder.
pub trait Transport {
    /// Opens the underlying device every implementation is responsible for.
    fn open(&mut self) -> Result<(), TransportError>;

    /// Changes framing on an already open UART without replacing the reader.
    fn configure_serial(
        &mut self,
        _params: janus_core::ConnectParams,
    ) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }

    /// Legacy framing-only request; the active hardware/software flow mode is
    /// retained. Only a native serial transport may implement this operation.
    fn configure_serial_framing(
        &mut self,
        _params: janus_core::ConnectParams,
    ) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }

    fn set_serial_line(&mut self, _control: SerialLineControl) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }

    fn serial_line_status(&mut self) -> Result<SerialLineStatus, TransportError> {
        Err(TransportError::Unsupported)
    }

    /// Writes raw bytes to the device. Requires an open transport.
    fn send(&mut self, data: &[u8]) -> Result<(), TransportError>;

    /// Stops I/O and releases the device. Safe to call more than once.
    fn close(&mut self) -> Result<(), TransportError>;

    /// Subscribes to received bytes; every call returns an independent stream.
    fn subscribe(&self) -> mpsc::Receiver<DataPacket>;

    /// Subscribes to lifecycle events. Ownership is driver-specific. Prefer session::Session::take_events.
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
pub mod rfc2217;
