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
use crate::{
    driver,
    session::{Boundary, Capabilities, Route, Session},
};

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

#[cfg(windows)]
#[path = "serial_windows_metadata.rs"]
mod windows_metadata;
#[cfg(all(windows, feature = "mcp-serial-identity"))]
pub use windows_metadata::mcp_serial_identity::{
    WindowsSerialIdentity, WindowsSerialIdentityError,
};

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
    #[cfg(windows)]
    {
        let native = windows_metadata::present();
        for info in &mut infos {
            if let Some((manufacturer, product)) = native.get(&info.port_name.to_ascii_uppercase())
            {
                info.manufacturer = manufacturer.clone().or(info.manufacturer.take());
                info.product = product.clone().or(info.product.take());
            }
        }
    }
    infos.sort_by(|left, right| left.port_name.cmp(&right.port_name));
    Ok(infos)
}

use crate::Subscribers;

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
    session: Arc<Mutex<Option<flume::Sender<driver::Notice>>>>,
}

impl SerialTransport {
    /// Bind one locally chosen COM name to its present Windows interface.
    /// Read-only opt-in identity preparation; this never opens a port.
    /// The separate unconfigured-open feature can later consume this witness
    /// after an explicit local approval, without using the ordinary COM open.
    #[cfg(all(windows, feature = "mcp-serial-identity"))]
    pub fn observe_known_windows_port(
        selected: &str,
    ) -> Result<WindowsSerialIdentity, WindowsSerialIdentityError> {
        WindowsSerialIdentity::capture(selected)
    }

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
            session: Arc::new(Mutex::new(None)),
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

fn apply_settings(port: &mut dyn SerialPort, cfg: &SerialConfig) -> serialport::Result<()> {
    use serialport::{DataBits, StopBits};
    let bits = match cfg.data_bits {
        5 => DataBits::Five,
        6 => DataBits::Six,
        7 => DataBits::Seven,
        _ => DataBits::Eight,
    };
    let parity = match cfg.parity {
        Parity::None => serialport::Parity::None,
        Parity::Even => serialport::Parity::Even,
        Parity::Odd => serialport::Parity::Odd,
    };
    let stop = if cfg.stop_bits == 2 {
        StopBits::Two
    } else {
        StopBits::One
    };
    if stop == StopBits::One && port.stop_bits()? != stop {
        port.set_stop_bits(stop)?;
    }
    if port.data_bits()? != bits {
        port.set_data_bits(bits)?;
    }
    if port.parity()? != parity {
        port.set_parity(parity)?;
    }
    if port.stop_bits()? != stop {
        port.set_stop_bits(stop)?;
    }
    if port.baud_rate()? != cfg.baud_rate {
        port.set_baud_rate(cfg.baud_rate)?;
    }
    if port.baud_rate()? != cfg.baud_rate
        || port.data_bits()? != bits
        || port.parity()? != parity
        || port.stop_bits()? != stop
    {
        return Err(serialport::Error::new(
            serialport::ErrorKind::InvalidInput,
            "serial settings readback mismatch",
        ));
    }
    Ok(())
}

impl Transport for SerialTransport {
    fn configure_serial(&mut self, p: janus_core::ConnectParams) -> Result<(), TransportError> {
        let next = SerialConfig {
            port_name: p.port_name,
            baud_rate: p.baud_rate,
            data_bits: p.data_bits,
            parity: p.parity,
            stop_bits: p.stop_bits,
        };
        next.validate()?;
        if next.port_name != self.config.port_name {
            return Err(TransportError::InvalidConfiguration(
                "Cannot change port in an open session".into(),
            ));
        }
        let mut guard = self.write_port.lock();
        let port = guard.as_deref_mut().ok_or(TransportError::NotOpen)?;
        if let Err(e) = apply_settings(port, &next) {
            apply_settings(port, &self.config).map_err(|rollback| {
                TransportError::Operation(format!(
                    "serial configuration failed: {e}; rollback failed: {rollback}"
                ))
            })?;
            return Err(TransportError::InvalidConfiguration(e.to_string()));
        }
        self.config = next;
        Ok(())
    }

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
        let session = Arc::clone(&self.session);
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
                            if let Some(sender) = session.lock().as_ref() {
                                let _ = sender.send(driver::Notice::Rx(buffer[..count].to_vec()));
                            }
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
                                let terminal =
                                    TransportError::Serial(SerialError::Reader(error.to_string()));
                                let _ = sender.send(TransportEvent::Error(terminal.clone()));
                                if error.kind() == ErrorKind::BrokenPipe
                                    || error.kind() == ErrorKind::NotConnected
                                {
                                    let _ = sender.send(TransportEvent::Disconnected {
                                        reason: format!("serial reader stopped: {error}"),
                                    });
                                }
                                if let Some(sender) = session.lock().as_ref() {
                                    let _ = sender.send(driver::Notice::End(Err(terminal)));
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
        self.subscribers.publish(&DataPacket {
            timestamp: Instant::now(),
            direction: Direction::Tx,
            payload: data.to_vec(),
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

impl From<SerialTransport> for Session {
    fn from(mut transport: SerialTransport) -> Self {
        Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                let (notice_tx, notice_rx) = driver::notice_channel();
                *transport.session.lock() = Some(notice_tx);
                transport.open()?;
                out.opened();
                driver::run(&mut transport, commands, notice_rx, out, Route::Default)
            },
        )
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

    #[cfg(windows)]
    #[test]
    #[ignore = "set JANUS_TEST_METADATA_PORT and JANUS_TEST_METADATA_PRODUCT to a present fixture"]
    fn present_windows_device_includes_expected_description() {
        let target = std::env::var("JANUS_TEST_METADATA_PORT").unwrap();
        let expected = std::env::var("JANUS_TEST_METADATA_PRODUCT").unwrap();
        let port = list_serial_ports()
            .unwrap()
            .into_iter()
            .find(|info| info.port_name.eq_ignore_ascii_case(&target))
            .expect("expected port in actual enumeration");
        assert!(
            port.product.as_ref().is_some_and(|v| v.contains(&expected)),
            "{port:?}"
        );
        println!(
            "{} · {} · {}",
            port.port_name,
            port.manufacturer.unwrap_or_default(),
            port.product.unwrap_or_default()
        );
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
    fn reconfigure_never_opens_or_switches_ports() {
        let mut transport = SerialTransport::new(SerialConfig::default());
        let mut p = janus_core::ConnectParams::default();
        assert_eq!(
            transport.configure_serial(p.clone()),
            Err(TransportError::NotOpen)
        );
        p.port_name.push('2');
        assert!(matches!(
            transport.configure_serial(p),
            Err(TransportError::InvalidConfiguration(_))
        ));
        assert_eq!(transport.config(), &SerialConfig::default());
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

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an explicitly confirmed COM9:COM10 virtual pair"]
    fn virtual_pair() {
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let [mut a, mut b] = ["COM9", "COM10"].map(|name| {
            SerialTransport::new(SerialConfig {
                port_name: name.into(),
                ..Default::default()
            })
        });
        drop(a.subscribe()); // a stale listener must not swallow later TX notifications
        let (left, right) = (a.subscribe(), b.subscribe());
        let (ea, eb) = (a.subscribe_events(), b.subscribe_events());
        let mut totals = (0, 0);
        for round in 1..=2 {
            a.open().unwrap();
            b.open().unwrap();
            // Apply in place, check driver readback and retain both RX streams.
            for transport in [&mut a, &mut b] {
                let p = janus_core::ConnectParams {
                    port_name: transport.config().port_name.clone(),
                    baud_rate: if round == 1 { 57_600 } else { 115_200 },
                    ..Default::default()
                };
                transport.configure_serial(p.clone()).unwrap();
                assert_eq!(transport.config().baud_rate, p.baud_rate);
                let invalid = janus_core::ConnectParams {
                    baud_rate: 0,
                    ..p.clone()
                };
                assert!(transport.configure_serial(invalid).is_err());
                assert_eq!(transport.config().baud_rate, p.baud_rate);
            }
            for events in [&ea, &eb] {
                assert_eq!(events.try_recv(), Ok(TransportEvent::Open));
            }
            let marker = format!("janus test {}-{round}\r\ntemp=23.5\r\n", std::process::id());
            let mut raw = marker.as_bytes().to_vec();
            raw.extend_from_slice(&[0, 255, 128, 10]);
            for (sender, tx, rx, data) in [
                (&mut a, &left, &right, marker.as_bytes()),
                (&mut b, &right, &left, raw.as_slice()),
            ] {
                sender.send(data).unwrap();
                let mut bytes = Vec::new();
                let deadline = Instant::now() + std::time::Duration::from_secs(3);
                while bytes.len() < data.len() {
                    let packet = rx
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap();
                    assert_eq!(packet.direction, Direction::Rx);
                    bytes.extend(packet.payload);
                }
                assert_eq!(bytes, data);
                let sent = tx.try_recv().expect("missing TX after stale subscriber");
                assert_eq!(sent.direction, Direction::Tx);
                assert_eq!(sent.payload, data);
            }
            a.close().unwrap();
            b.close().unwrap();
            for events in [&ea, &eb] {
                assert!(matches!(
                    events.try_recv(),
                    Ok(TransportEvent::Disconnected { .. })
                ));
            }
            totals.0 += raw.len() as u64;
            totals.1 += marker.len() as u64;
            assert_eq!(a.stats(), totals);
            assert_eq!(b.stats(), (totals.1, totals.0));
            eprintln!(
                "round {round} cumulative (RX,TX): COM9 {:?}, COM10 {:?}",
                a.stats(),
                b.stats()
            );
        }
    }
}
