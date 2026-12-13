//! Serial port transport built on the `serialport` crate.
//!
//! The reader runs on its own OS thread because `serialport` I/O is blocking on
//! every platform; writes go through a `parking_lot::Mutex` so the UI thread
//! never waits on a read call.

use std::{
    io::{ErrorKind, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use janus_core::{Direction, Parity};
use parking_lot::Mutex;
use serialport::{SerialPort, SerialPortType};
use thiserror::Error;

use crate::{DataPacket, Transport, TransportError, TransportEvent};

/// Read timeout used so the reader thread notices shutdown promptly.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
const READ_BUFFER_SIZE: usize = 8192;

/// Errors raised while scanning or using a serial port.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SerialError {
    #[error("failed to enumerate serial ports: {0}")]
    Scan(String),
    #[error("failed to open '{port}': {message}")]
    Open { port: String, message: String },
    #[error("serial I/O error: {0}")]
    Io(String),
    #[error("serial reader stopped unexpectedly: {0}")]
    Reader(String),
}

/// Port metadata surfaced to the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialPortInfo {
    pub port_name: String,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    /// USB VID/PID formatted as `VID:xxxx PID:xxxx` when known.
    pub usb_id: Option<String>,
}

/// Serial configuration for one connection.
///
/// Defaults match the COM bridge convention used by the previous app: 115200
/// baud, 8 data bits, no parity, one stop bit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialConfig {
    pub port_name: String,
    pub baud_rate: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port_name: "COM1".to_owned(),
            baud_rate: 115_200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
        }
    }
}

impl SerialConfig {
    /// Rejects parameters `serialport` cannot apply.
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.port_name.trim().is_empty() {
            return Err(TransportError::InvalidConfiguration(
                "serial port name must not be empty".to_owned(),
            ));
        }
        if self.baud_rate == 0 {
            return Err(TransportError::InvalidConfiguration(
                "baud rate must be greater than zero".to_owned(),
            ));
        }
        if !(5..=8).contains(&self.data_bits) {
            return Err(TransportError::InvalidConfiguration(format!(
                "data bits {} is outside 5..=8",
                self.data_bits
            )));
        }
        if !(1..=2).contains(&self.stop_bits) {
            return Err(TransportError::InvalidConfiguration(format!(
                "stop bits {} is outside 1..=2",
                self.stop_bits
            )));
        }
        Ok(())
    }
}

/// Enumerates serial ports on the host.
pub fn list_serial_ports() -> Result<Vec<SerialPortInfo>, SerialError> {
    let ports =
        serialport::available_ports().map_err(|error| SerialError::Scan(error.to_string()))?;
    let mut infos: Vec<SerialPortInfo> = ports
        .into_iter()
        .map(|port| match &port.port_type {
            SerialPortType::UsbPort(info) => SerialPortInfo {
                port_name: port.port_name,
                manufacturer: info.manufacturer.clone(),
                product: info.product.clone(),
                usb_id: Some(format!("VID:{:04x} PID:{:04x}", info.vid, info.pid)),
            },
            _ => SerialPortInfo {
                port_name: port.port_name,
                manufacturer: None,
                product: None,
                usb_id: None,
            },
        })
        .collect();
    infos.sort_by(|left, right| left.port_name.cmp(&right.port_name));
    Ok(infos)
}

/// Receivers that receive every byte read from the port.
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

/// Serial transport owning the port handle, a reader thread and statistics.
pub struct SerialTransport {
    config: SerialConfig,
    subscribers: Subscribers<DataPacket>,
    event_sender: Option<mpsc::Sender<TransportEvent>>,
    event_receiver: Mutex<Option<mpsc::Receiver<TransportEvent>>>,
    write_port: Arc<Mutex<Option<Box<dyn SerialPort>>>>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    rx_bytes: Arc<AtomicU64>,
    tx_bytes: Arc<AtomicU64>,
}

impl SerialTransport {
    pub fn new(config: SerialConfig) -> Self {
        let (event_sender, event_receiver) = mpsc::channel();
        Self {
            config,
            subscribers: Subscribers::default(),
            event_sender: Some(event_sender),
            event_receiver: Mutex::new(Some(event_receiver)),
            write_port: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            reader: None,
            rx_bytes: Arc::new(AtomicU64::new(0)),
            tx_bytes: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn config(&self) -> &SerialConfig {
        &self.config
    }

    pub fn is_open(&self) -> bool {
        self.write_port.lock().is_some()
    }

    /// Total bytes received and sent since the transport was created.
    pub fn stats(&self) -> (u64, u64) {
        (
            self.rx_bytes.load(Ordering::Relaxed),
            self.tx_bytes.load(Ordering::Relaxed),
        )
    }

    fn emit(&self, event: TransportEvent) {
        if let Some(sender) = &self.event_sender {
            let _ = sender.send(event);
        }
    }

    fn open_port(&self) -> Result<Box<dyn SerialPort>, SerialError> {
        serialport::new(&self.config.port_name, self.config.baud_rate)
            .data_bits(match self.config.data_bits {
                5 => serialport::DataBits::Five,
                6 => serialport::DataBits::Six,
                7 => serialport::DataBits::Seven,
                _ => serialport::DataBits::Eight,
            })
            .parity(match self.config.parity {
                Parity::None => serialport::Parity::None,
                Parity::Even => serialport::Parity::Even,
                Parity::Odd => serialport::Parity::Odd,
            })
            .stop_bits(if self.config.stop_bits == 2 {
                serialport::StopBits::Two
            } else {
                serialport::StopBits::One
            })
            .timeout(READ_TIMEOUT)
            .open()
            .map_err(|error| SerialError::Open {
                port: self.config.port_name.clone(),
                message: error.to_string(),
            })
    }
}

impl Transport for SerialTransport {
    fn open(&mut self) -> Result<(), TransportError> {
        self.config.validate()?;
        if self.is_open() {
            return Err(TransportError::AlreadyOpen);
        }

        self.stop.store(false, Ordering::Release);
        let port = self.open_port()?;
        let read_port = port.try_clone().map_err(|error| SerialError::Open {
            port: self.config.port_name.clone(),
            message: error.to_string(),
        })?;
        *self.write_port.lock() = Some(port);

        let stop = Arc::clone(&self.stop);
        let subscribers = self.subscribers.clone();
        let event_sender = self.event_sender.clone();
        let rx_bytes = Arc::clone(&self.rx_bytes);
        let port_name = self.config.port_name.clone();
        let spawn_result = thread::Builder::new()
            .name(format!("janus-serial-rx-{port_name}"))
            .spawn(move || {
                let mut port = read_port;
                let mut buffer = [0_u8; READ_BUFFER_SIZE];
                while !stop.load(Ordering::Acquire) {
                    match port.read(&mut buffer) {
                        Ok(0) => {}
                        Ok(count) => {
                            rx_bytes.fetch_add(count as u64, Ordering::Relaxed);
                            subscribers.publish(&DataPacket {
                                timestamp: Instant::now(),
                                direction: Direction::Rx,
                                payload: buffer[..count].to_vec(),
                            });
                        }
                        Err(error) if error.kind() == ErrorKind::TimedOut => {}
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(error) => {
                            // Closing the port from another thread shows up as
                            // an I/O error; only report it when we still expect
                            // data.
                            if !stop.load(Ordering::Acquire)
                                && let Some(sender) = &event_sender
                            {
                                let _ = sender.send(TransportEvent::Error(
                                    SerialError::Reader(error.to_string()).into(),
                                ));
                                if error.kind() == ErrorKind::BrokenPipe
                                    || error.kind() == ErrorKind::NotConnected
                                {
                                    let _ = sender.send(TransportEvent::Disconnected {
                                        reason: format!("serial reader stopped: {error}"),
                                    });
                                }
                            }
                            return;
                        }
                    }
                }
            });

        let reader = match spawn_result {
            Ok(reader) => reader,
            Err(error) => {
                self.release_port();
                return Err(SerialError::Reader(error.to_string()).into());
            }
        };
        self.reader = Some(reader);
        self.emit(TransportEvent::Open);
        Ok(())
    }

    fn send(&mut self, data: &[u8]) -> Result<(), TransportError> {
        {
            let mut guard = self.write_port.lock();
            let port = guard.as_mut().ok_or(TransportError::NotOpen)?;
            port.write_all(data)
                .and_then(|()| port.flush())
                .map_err(|error| {
                    TransportError::Operation(format!("serial write failed: {error}"))
                })?;
        }
        self.tx_bytes
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        let _ = self.subscribers.inner.lock().iter().all(|sender| {
            sender
                .send(DataPacket {
                    timestamp: Instant::now(),
                    direction: Direction::Tx,
                    payload: data.to_vec(),
                })
                .is_ok()
        });
        Ok(())
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.stop.store(true, Ordering::Release);
        let was_open = self.release_port().is_some();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if was_open {
            self.emit(TransportEvent::Disconnected {
                reason: "closed by caller".to_owned(),
            });
        }
        Ok(())
    }

    fn subscribe(&self) -> mpsc::Receiver<DataPacket> {
        self.subscribers.subscribe()
    }

    /// Returns the lifecycle event stream.
    ///
    /// Lifecycle events have exactly one consumer (the device manager that owns
    /// this transport), so the receiver is handed out once; later calls return a
    /// disconnected receiver rather than silently re-subscribing.
    fn subscribe_events(&self) -> mpsc::Receiver<TransportEvent> {
        match self.event_receiver.lock().take() {
            Some(receiver) => receiver,
            None => {
                let (_sender, receiver) = mpsc::channel();
                receiver
            }
        }
    }
}

impl SerialTransport {
    fn release_port(&self) -> Option<Box<dyn SerialPort>> {
        self.write_port.lock().take()
    }
}

impl Drop for SerialTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.release_port();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "enumerates host serial devices; run explicitly in an approved environment"]
    fn listing_ports_never_panics_on_the_host() {
        let result = list_serial_ports();

        match result {
            Ok(ports) => {
                let mut sorted = ports.clone();
                sorted.sort_by(|left, right| left.port_name.cmp(&right.port_name));
                assert_eq!(ports, sorted, "port list must be sorted by name");
            }
            Err(SerialError::Scan(_)) => {}
            Err(other) => panic!("unexpected scan error: {other}"),
        }
    }

    #[test]
    fn config_validation_rejects_impossible_parameters() {
        assert!(SerialConfig::default().validate().is_ok());

        let empty_port = SerialConfig {
            port_name: "  ".to_owned(),
            ..SerialConfig::default()
        };
        assert!(matches!(
            empty_port.validate(),
            Err(TransportError::InvalidConfiguration(_))
        ));

        let zero_baud = SerialConfig {
            baud_rate: 0,
            ..SerialConfig::default()
        };
        assert!(matches!(
            zero_baud.validate(),
            Err(TransportError::InvalidConfiguration(_))
        ));

        let bad_bits = SerialConfig {
            data_bits: 9,
            ..SerialConfig::default()
        };
        assert!(matches!(
            bad_bits.validate(),
            Err(TransportError::InvalidConfiguration(_))
        ));

        let bad_stop = SerialConfig {
            stop_bits: 3,
            ..SerialConfig::default()
        };
        assert!(matches!(
            bad_stop.validate(),
            Err(TransportError::InvalidConfiguration(_))
        ));
    }

    #[test]
    fn send_before_open_is_not_open() {
        let mut transport = SerialTransport::new(SerialConfig::default());

        assert_eq!(transport.send(b"ping"), Err(TransportError::NotOpen));
        assert!(!transport.is_open());
        assert_eq!(transport.stats(), (0, 0));
    }

    #[test]
    fn closing_an_unopened_transport_is_a_no_op() {
        let mut transport = SerialTransport::new(SerialConfig::default());
        let events = transport.subscribe_events();
        assert_eq!(transport.close(), Ok(()));
        assert!(matches!(
            events.try_recv(),
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn invalid_config_fails_before_touching_the_os() {
        let mut transport = SerialTransport::new(SerialConfig {
            baud_rate: 0,
            ..SerialConfig::default()
        });

        assert!(matches!(
            transport.open(),
            Err(TransportError::InvalidConfiguration(_))
        ));
        assert!(!transport.is_open());
    }

    #[test]
    fn subscribers_are_independent_and_dead_ones_are_dropped() {
        let subscribers = Subscribers::default();
        let first = subscribers.subscribe();
        let second = subscribers.subscribe();
        let dropped = subscribers.subscribe();
        drop(dropped);

        let packet = DataPacket {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            payload: vec![1, 2, 3],
        };
        subscribers.publish(&packet);

        assert_eq!(first.try_recv(), Ok(packet.clone()));
        assert_eq!(second.try_recv(), Ok(packet));
        assert_eq!(subscribers.inner.lock().len(), 2);
    }
}
