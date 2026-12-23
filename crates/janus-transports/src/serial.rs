//! Serial port transport built on the `serialport` crate.
//!
//! The reader runs on its own OS thread because `serialport` I/O is blocking on
//! every platform; writes go through a `parking_lot::Mutex` so the UI thread
//! never waits on a read call.

use std::{
    io::{ErrorKind, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

use janus_core::{Direction, Parity, SerialFlowControl};
use parking_lot::Mutex;
use serialport::{SerialPort, SerialPortType};
use thiserror::Error;

use crate::{
    DataPacket, SerialLineControl, SerialLineStatus, Transport, TransportError, TransportEvent,
};
use crate::{
    driver,
    session::{Boundary, Capabilities, Route, Session},
};

#[cfg(any(not(windows), feature = "mcp-serial-configured-handoff"))]
use std::time::Duration;

/// Read timeout used by the unchanged synchronous paths.
#[cfg(any(not(windows), feature = "mcp-serial-configured-handoff"))]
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
    pub flow_control: SerialFlowControl,
    pub port_name: String,
    pub baud_rate: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            flow_control: SerialFlowControl::None,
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

#[cfg(all(windows, feature = "mcp-serial-unconfigured-open"))]
pub use windows_metadata::mcp_serial_identity::WindowsUnconfiguredSerial;
#[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
pub use windows_metadata::mcp_serial_identity::{
    WindowsConfiguredSerial, WindowsSerialHandoffOwner,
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

#[cfg(unix)]
#[path = "serial_unix_flow.rs"]
mod unix_flow;
#[cfg(windows)]
#[path = "serial_windows_io.rs"]
pub(crate) mod windows_io;
#[cfg(unix)]
pub(crate) use unix_flow::{set_unix_flow, unix_flow_mode};

#[cfg(windows)]
pub(crate) fn configure_com_port_with_lines(
    port: &serialport::COMPort,
    cfg: &SerialConfig,
    manual_rts: Option<bool>,
    manual_dtr: Option<bool>,
) -> Result<(), TransportError> {
    use std::os::windows::io::AsRawHandle;
    windows_io::configure_raw_with_lines(port.as_raw_handle() as usize, cfg, manual_rts, manual_dtr)
}
use crate::Subscribers;

impl SerialHandle {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        #[cfg(windows)]
        if let Some(io) = &mut self.overlapped {
            return io.read(buffer);
        }
        self.port.read(buffer)
    }
    fn write_complete(&mut self, data: &[u8]) -> std::io::Result<()> {
        #[cfg(windows)]
        if let Some(io) = &mut self.overlapped {
            // Completed write, not a physical drain. Avoid Win32 FlushFileBuffers
            // serializing each small packet with the pending read.
            return io.write_all(data);
        }
        self.port.write_all(data).and_then(|()| self.port.flush())
    }
}
// Declare the handle first so its OS close precedes signal release.
struct SerialHandle {
    port: Box<dyn SerialPort>,
    // Non-owning identity for the exact COMPort above; never reopen by name.
    #[cfg(windows)]
    native_handle: Option<usize>,
    // The exact same owned TTYPort above; only borrowed for tcgetattr.
    #[cfg(unix)]
    native_fd: std::os::fd::RawFd,
    #[cfg(windows)]
    overlapped: Option<windows_io::Operation>,
    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    _marker: Option<Arc<()>>,
}

#[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
mod verified {
    use super::*;

    pub(super) enum OpenSource {
        Ordinary,
        VerifiedOnce(Option<(SerialHandle, SerialHandle)>, Arc<Lease>),
    }
    impl OpenSource {
        pub(super) fn take_verified(
            &mut self,
        ) -> Result<Option<(SerialHandle, SerialHandle)>, TransportError> {
            match self {
                Self::Ordinary => Ok(None),
                Self::VerifiedOnce(port, lease) => {
                    let port = port.take().ok_or(TransportError::NotOpen)?;
                    if lease.state() != State::Reserved {
                        return Err(TransportError::NotOpen);
                    }
                    Ok(Some(port))
                }
            }
        }
        pub(super) fn retire_unused(&mut self) {
            if let Self::VerifiedOnce(port, lease) = self {
                lease.revoke();
                drop(port.take());
            }
        }
        pub(super) fn lease(&self) -> Option<Arc<Lease>> {
            match self {
                Self::Ordinary => None,
                Self::VerifiedOnce(_, lease) => Some(lease.clone()),
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum State {
        Reserved,
        Started,
        Adopted,
        Revoked,
    }
    pub(super) struct Lease {
        state: Mutex<State>,
        deadline: Instant,
    }
    impl Lease {
        pub(super) fn new(deadline: Instant) -> Self {
            Self {
                state: Mutex::new(State::Reserved),
                deadline,
            }
        }
        fn update_expiry(&self, state: &mut State) {
            if matches!(*state, State::Reserved | State::Started) && Instant::now() >= self.deadline
            {
                *state = State::Revoked;
            }
        }
        pub(super) fn state(&self) -> State {
            let mut state = self.state.lock();
            self.update_expiry(&mut state);
            *state
        }
        fn transition(&self, from: State, to: State) -> bool {
            let mut state = self.state.lock();
            self.update_expiry(&mut state);
            if *state != from {
                return false;
            }
            *state = to;
            true
        }
        pub(super) fn start(&self) -> bool {
            self.transition(State::Reserved, State::Started)
        }
        pub(super) fn adopt(&self) -> bool {
            self.transition(State::Started, State::Adopted)
        }
        pub(super) fn revoke(&self) {
            let mut state = self.state.lock();
            if *state != State::Adopted {
                *state = State::Revoked;
            }
        }
    }

    /// Read-only release signal for one staged port, never a name-based close.
    /// After all handle markers die, the exact one-shot handles cannot reappear.
    pub struct WindowsSerialCleanupWitness(pub(super) std::sync::Weak<()>);
    impl WindowsSerialCleanupWitness {
        pub fn is_released(&self) -> bool {
            self.0.strong_count() == 0
        }
    }
}
#[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
pub use verified::WindowsSerialCleanupWitness;
#[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
use verified::{Lease as WindowsSerialLease, OpenSource, State as VerifiedState};

/// Serial transport owning the port handle, a reader thread and statistics.
pub struct SerialTransport {
    config: SerialConfig,
    subscribers: Subscribers<DataPacket>,
    event_sender: Option<mpsc::Sender<TransportEvent>>,
    event_receiver: Mutex<Option<mpsc::Receiver<TransportEvent>>>,
    write_port: Arc<Mutex<Option<SerialHandle>>>,
    break_asserted: bool,
    #[cfg(windows)]
    manual_rts: Option<bool>,
    #[cfg(windows)]
    manual_dtr: Option<bool>,
    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    open_source: OpenSource,
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    native_stop: Option<Arc<windows_io::Stop>>,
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
            break_asserted: false,
            #[cfg(windows)]
            manual_rts: None,
            #[cfg(windows)]
            manual_dtr: None,
            #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
            open_source: OpenSource::Ordinary,
            stop: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            native_stop: None,
            reader: None,
            rx_bytes: Arc::new(AtomicU64::new(0)),
            tx_bytes: Arc::new(AtomicU64::new(0)),
            session: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    fn verified_once(
        config: SerialConfig,
        writer: serialport::COMPort,
        reader: serialport::COMPort,
        deadline: Instant,
    ) -> (Self, Arc<WindowsSerialLease>, WindowsSerialCleanupWitness) {
        use std::os::windows::io::AsRawHandle;
        let native = Some((
            writer.as_raw_handle() as usize,
            reader.as_raw_handle() as usize,
        ));
        Self::verified_port(config, Box::new(writer), Box::new(reader), native, deadline)
    }

    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    fn verified_port(
        config: SerialConfig,
        writer: Box<dyn SerialPort>,
        reader: Box<dyn SerialPort>,
        native: Option<(usize, usize)>,
        deadline: Instant,
    ) -> (Self, Arc<WindowsSerialLease>, WindowsSerialCleanupWitness) {
        let mut transport = Self::new(config);
        let marker = Arc::new(());
        let cleanup = WindowsSerialCleanupWitness(Arc::downgrade(&marker));
        let lease = Arc::new(WindowsSerialLease::new(deadline));
        transport.open_source = OpenSource::VerifiedOnce(
            Some((
                SerialHandle {
                    port: writer,
                    native_handle: native.map(|p| p.0),
                    overlapped: None,
                    _marker: Some(marker.clone()),
                },
                SerialHandle {
                    port: reader,
                    native_handle: native.map(|p| p.1),
                    overlapped: None,
                    _marker: Some(marker),
                },
            )),
            lease.clone(),
        );
        (transport, lease, cleanup)
    }

    fn require_adopted(&self) -> Result<(), TransportError> {
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        if self
            .open_source
            .lease()
            .is_some_and(|lease| lease.state() != VerifiedState::Adopted)
        {
            return Err(TransportError::NotOpen);
        }
        Ok(())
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

    #[cfg(unix)]
    fn open_port(&self) -> Result<serialport::TTYPort, TransportError> {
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
            .flow_control(port_flow(self.config.flow_control))
            .timeout(READ_TIMEOUT)
            .open_native()
            .and_then(|port| {
                let got = unix_flow_mode(&port).map_err(|e| {
                    serialport::Error::new(serialport::ErrorKind::InvalidInput, e.to_string())
                })?;
                if got != self.config.flow_control {
                    return Err(serialport::Error::new(
                        serialport::ErrorKind::InvalidInput,
                        "serial flow control readback mismatch",
                    ));
                }
                Ok(port)
            })
            .map_err(|error| serial_open_diagnostic(&self.config.port_name, error))
    }
}

#[cfg(unix)]
fn serial_open_diagnostic(port: &str, error: serialport::Error) -> TransportError {
    use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity, reason_from_io};
    let (reason, kind) = match error.kind() {
        serialport::ErrorKind::NoDevice => (Reason::Unavailable, None),
        serialport::ErrorKind::InvalidInput => (Reason::Invalid, Some(ErrorKind::InvalidInput)),
        serialport::ErrorKind::Io(kind) => (reason_from_io(kind), Some(kind)),
        serialport::ErrorKind::Unknown => (Reason::Failed, None),
    };
    let severity = if matches!(reason, Reason::Invalid | Reason::PermissionDenied) {
        Severity::Warn
    } else {
        Severity::Error
    };
    let mut incident = Incident::new(Domain::Uart, Operation::Open, reason, severity);
    if let Some(kind) = kind {
        incident = incident.with_io(kind, None);
    }
    TransportError::Diagnosed {
        incident,
        message: TransportError::Serial(SerialError::Open {
            port: port.to_owned(),
            message: error.to_string(),
        })
        .to_string(),
    }
}

pub(crate) fn port_flow(mode: SerialFlowControl) -> serialport::FlowControl {
    match mode {
        SerialFlowControl::None => serialport::FlowControl::None,
        SerialFlowControl::XonXoff => serialport::FlowControl::Software,
        SerialFlowControl::RtsCts => serialport::FlowControl::Hardware,
    }
}

fn apply_settings(
    port: &mut dyn SerialPort,
    cfg: &SerialConfig,
    #[cfg(unix)] fd: std::os::fd::RawFd,
) -> serialport::Result<()> {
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
    #[cfg(unix)]
    {
        // An inconsistent readback can be the result of a rejected change;
        // explicitly restore the requested flow flags during rollback.
        if !matches!(unix_flow::raw_flow_mode(fd), Ok(mode) if mode == cfg.flow_control) {
            port.set_flow_control(port_flow(cfg.flow_control))?;
        }
        if unix_flow::raw_flow_mode(fd).map_err(|e| {
            serialport::Error::new(serialport::ErrorKind::InvalidInput, e.to_string())
        })? != cfg.flow_control
        {
            return Err(serialport::Error::new(
                serialport::ErrorKind::InvalidInput,
                "serial flow control readback mismatch",
            ));
        }
    }
    #[cfg(not(unix))]
    {
        if port.flow_control()? != port_flow(cfg.flow_control) {
            port.set_flow_control(port_flow(cfg.flow_control))?;
        }
        if port.flow_control()? != port_flow(cfg.flow_control) {
            return Err(serialport::Error::new(
                serialport::ErrorKind::InvalidInput,
                "serial flow control readback mismatch",
            ));
        }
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
    fn configure_serial_framing(
        &mut self,
        mut p: janus_core::ConnectParams,
    ) -> Result<(), TransportError> {
        p.flow_control = self.config.flow_control;
        self.configure_serial(p)
    }

    fn configure_serial(&mut self, p: janus_core::ConnectParams) -> Result<(), TransportError> {
        let next = SerialConfig {
            flow_control: p.flow_control,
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
        self.require_adopted()?;
        let mut guard = self.write_port.lock();
        let handle = guard.as_mut().ok_or(TransportError::NotOpen)?;
        #[cfg(windows)]
        if let Some(raw) = handle.native_handle {
            windows_io::configure_raw_with_lines(raw, &next, self.manual_rts, self.manual_dtr)?;
            if next.flow_control == SerialFlowControl::RtsCts
                || self.config.flow_control == SerialFlowControl::RtsCts
            {
                self.manual_rts = None;
            }
            self.config = next;
            return Ok(());
        }
        #[cfg(unix)]
        let fd = handle.native_fd;
        #[cfg(unix)]
        if !matches!(unix_flow::raw_flow_mode(fd), Ok(mode) if mode == self.config.flow_control) {
            return Err(TransportError::Operation(
                "serial flow control changed outside this session; cannot guarantee rollback"
                    .into(),
            ));
        }
        let port = handle.port.as_mut();
        if let Err(e) = apply_settings(
            port,
            &next,
            #[cfg(unix)]
            fd,
        ) {
            apply_settings(
                port,
                &self.config,
                #[cfg(unix)]
                fd,
            )
            .map_err(|rollback| {
                TransportError::Operation(format!(
                    "serial configuration failed: {e}; rollback failed: {rollback}"
                ))
            })?;
            return Err(TransportError::InvalidConfiguration(e.to_string()));
        }
        self.config = next;
        Ok(())
    }

    fn set_serial_line(&mut self, control: SerialLineControl) -> Result<(), TransportError> {
        self.require_adopted()?;
        let mut guard = self.write_port.lock();
        let handle = guard.as_mut().ok_or(TransportError::NotOpen)?;
        #[cfg(windows)]
        let raw = handle.native_handle;
        #[cfg(unix)]
        let fd = handle.native_fd;
        let port = handle.port.as_mut();
        let io = |e: serialport::Error| SerialError::Io(e.to_string());
        match control {
            SerialLineControl::Dtr(level) => port.write_data_terminal_ready(level),
            SerialLineControl::Rts(level) => {
                if self.config.flow_control == SerialFlowControl::RtsCts {
                    return Err(TransportError::InvalidConfiguration(
                        "RTS is managed by hardware flow control".into(),
                    ));
                }
                #[cfg(windows)]
                let actual = match raw {
                    Some(raw) => port_flow(
                        windows_io::raw_flow_mode(raw)
                            .map_err(|e| SerialError::Io(e.to_string()))?,
                    ),
                    None => port.flow_control().map_err(io)?,
                };
                #[cfg(unix)]
                let actual = port_flow(
                    unix_flow::raw_flow_mode(fd).map_err(|e| SerialError::Io(e.to_string()))?,
                );
                if actual == serialport::FlowControl::Hardware {
                    return Err(TransportError::InvalidConfiguration(
                        "RTS is managed by hardware flow control".into(),
                    ));
                }
                port.write_request_to_send(level)
            }
            SerialLineControl::Break(true) => port.set_break(),
            SerialLineControl::Break(false) => port.clear_break(),
        }
        .map_err(io)?;
        #[cfg(windows)]
        if let SerialLineControl::Rts(level) = control {
            self.manual_rts = Some(level);
        }
        #[cfg(windows)]
        if let SerialLineControl::Dtr(level) = control {
            self.manual_dtr = Some(level);
        }
        if let SerialLineControl::Break(level) = control {
            self.break_asserted = level;
        }
        Ok(())
    }

    fn serial_line_status(&mut self) -> Result<SerialLineStatus, TransportError> {
        self.require_adopted()?;
        let mut guard = self.write_port.lock();
        let port = guard.as_mut().ok_or(TransportError::NotOpen)?.port.as_mut();
        let io = |e: serialport::Error| SerialError::Io(e.to_string());
        Ok(SerialLineStatus {
            cts: port.read_clear_to_send().map_err(io)?,
            dsr: port.read_data_set_ready().map_err(io)?,
            dcd: port.read_carrier_detect().map_err(io)?,
            ri: port.read_ring_indicator().map_err(io)?,
        })
    }

    fn open(&mut self) -> Result<(), TransportError> {
        self.config.validate()?;
        if self.is_open() {
            return Err(TransportError::AlreadyOpen);
        }

        self.stop.store(false, Ordering::Release);
        #[cfg(windows)]
        {
            self.manual_rts = None;
            self.manual_dtr = None;
        }
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        let lease = self.open_source.lease();
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        let verified = self.open_source.take_verified()?;
        #[cfg(not(all(windows, feature = "mcp-serial-configured-handoff")))]
        let verified = None;
        let (port, read_port) = match verified {
            Some(pair) => pair,
            None => {
                // Ordinary path only: verified sources deliver an already
                // prepared non-inheritable pair and cannot reach this branch.
                #[cfg(windows)]
                {
                    let pair = windows_io::open(&self.config).map_err(|error| {
                        TransportError::diagnosed_io(
                            janus_core::diagnostic::Domain::Uart,
                            janus_core::diagnostic::Operation::Open,
                            &error,
                            TransportError::Serial(SerialError::Open {
                                port: self.config.port_name.clone(),
                                message: error.to_string(),
                            })
                            .to_string(),
                        )
                    })?;
                    self.native_stop = Some(pair.stop);
                    use std::os::windows::io::AsRawHandle;
                    let wrap = |(port, io): (serialport::COMPort, _)| SerialHandle {
                        native_handle: Some(port.as_raw_handle() as usize),
                        port: Box::new(port),
                        overlapped: Some(io),
                        #[cfg(feature = "mcp-serial-configured-handoff")]
                        _marker: None,
                    };
                    (wrap(pair.write), wrap(pair.read))
                }
                #[cfg(unix)]
                {
                    use std::os::fd::AsRawFd;
                    let writer = self.open_port()?;
                    let reader = writer
                        .try_clone_native()
                        .map_err(|error| serial_open_diagnostic(&self.config.port_name, error))?;
                    let wrap = |port: serialport::TTYPort| SerialHandle {
                        native_fd: port.as_raw_fd(),
                        port: Box::new(port),
                    };
                    (wrap(writer), wrap(reader))
                }
            }
        };
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        if lease.as_ref().is_some_and(|lease| !lease.start()) {
            return Err(TransportError::NotOpen);
        }
        *self.write_port.lock() = Some(port);
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        let provisional_writer = self.write_port.clone();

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
                #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
                if let Some(lease) = lease {
                    while !stop.load(Ordering::Acquire) {
                        match lease.state() {
                            VerifiedState::Adopted => break,
                            VerifiedState::Reserved | VerifiedState::Started => {
                                thread::sleep(READ_TIMEOUT)
                            }
                            VerifiedState::Revoked => {
                                drop(provisional_writer.lock().take());
                                drop(port);
                                if let Some(sender) = session.lock().as_ref() {
                                    let _ = sender
                                        .send(driver::Notice::End(Err(TransportError::NotOpen)));
                                }
                                return;
                            }
                        }
                    }
                }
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
                                let terminal = TransportError::diagnosed_io(
                                    janus_core::diagnostic::Domain::Uart,
                                    janus_core::diagnostic::Operation::Receive,
                                    &error,
                                    TransportError::Serial(SerialError::Reader(error.to_string()))
                                        .to_string(),
                                );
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
        self.require_adopted()?;
        {
            let mut guard = self.write_port.lock();
            let port = guard.as_mut().ok_or(TransportError::NotOpen)?;
            port.write_complete(data).map_err(|error| {
                TransportError::diagnosed_io(
                    janus_core::diagnostic::Domain::Uart,
                    janus_core::diagnostic::Operation::Send,
                    &error,
                    format!("operation failed: serial write failed: {error}"),
                )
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
        #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
        self.open_source.retire_unused();
        self.stop.store(true, Ordering::Release);
        #[cfg(windows)]
        if let Some(stop) = self.native_stop.take() {
            stop.signal();
        }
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
    fn release_port(&mut self) -> Option<SerialHandle> {
        let mut handle = self.write_port.lock().take();
        if std::mem::take(&mut self.break_asserted)
            && let Some(handle) = handle.as_mut()
        {
            // Always release the handle, even when the device has disappeared.
            let _ = handle.port.clear_break();
        }
        handle
    }
}

impl Drop for SerialTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(windows)]
        if let Some(stop) = self.native_stop.take() {
            stop.signal();
        }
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
        .with_serial_lines()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    #[test]
    fn verified_handoff_once_never_falls_back_after_pending_cancel() {
        let mut source = OpenSource::VerifiedOnce(
            None,
            Arc::new(WindowsSerialLease::new(Instant::now() + READ_TIMEOUT)),
        );
        assert!(source.take_verified().is_err());
        assert!(source.take_verified().is_err());
        source.retire_unused();
        assert!(source.take_verified().is_err());
        assert!(OpenSource::Ordinary.take_verified().unwrap().is_none());
    }

    #[cfg(all(windows, feature = "mcp-serial-configured-handoff"))]
    mod verified_tests {
        use super::*;
        use serialport::{ClearBuffer, DataBits, FlowControl, StopBits};

        #[derive(Default)]
        struct Counters {
            reads: AtomicU64,
            writes: AtomicU64,
            drops: AtomicU64,
        }

        struct Port {
            counters: Arc<Counters>,
        }
        impl Drop for Port {
            fn drop(&mut self) {
                self.counters.drops.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl std::io::Read for Port {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                self.counters.reads.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(1));
                Err(ErrorKind::TimedOut.into())
            }
        }
        impl std::io::Write for Port {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.counters.writes.fetch_add(1, Ordering::SeqCst);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        macro_rules! unused {
            ($($name:ident($self:ident $(, $args:ident : $arg_types:ty)*) -> $ret:ty);*;) => {
                $(fn $name(&$self,$($args:$arg_types),*) -> $ret { panic!(concat!(stringify!($name), " unexpected")) })*
            };
        }
        macro_rules! unused_mut {
            ($($name:ident($self:ident $(, $args:ident : $arg_types:ty)*) -> $ret:ty);*;) => {
                $(fn $name(&mut $self,$($args:$arg_types),*) -> $ret { panic!(concat!(stringify!($name), " unexpected")) })*
            };
        }
        impl SerialPort for Port {
            unused! {
                name(self) -> Option<String>;
                baud_rate(self) -> serialport::Result<u32>;
                data_bits(self) -> serialport::Result<DataBits>;
                flow_control(self) -> serialport::Result<FlowControl>;
                parity(self) -> serialport::Result<serialport::Parity>;
                stop_bits(self) -> serialport::Result<StopBits>;
                timeout(self) -> Duration;
                bytes_to_read(self) -> serialport::Result<u32>;
                bytes_to_write(self) -> serialport::Result<u32>;
                clear(self, _buf: ClearBuffer) -> serialport::Result<()>;
                set_break(self) -> serialport::Result<()>;
                clear_break(self) -> serialport::Result<()>;
            }
            unused_mut! {
                set_baud_rate(self, _val: u32) -> serialport::Result<()>;
                set_data_bits(self, _val: DataBits) -> serialport::Result<()>;
                set_flow_control(self, _val: FlowControl) -> serialport::Result<()>;
                set_parity(self, _val: serialport::Parity) -> serialport::Result<()>;
                set_stop_bits(self, _val: StopBits) -> serialport::Result<()>;
                set_timeout(self, _val: Duration) -> serialport::Result<()>;
                write_request_to_send(self, _val: bool) -> serialport::Result<()>;
                write_data_terminal_ready(self, _val: bool) -> serialport::Result<()>;
                read_clear_to_send(self) -> serialport::Result<bool>;
                read_data_set_ready(self) -> serialport::Result<bool>;
                read_ring_indicator(self) -> serialport::Result<bool>;
                read_carrier_detect(self) -> serialport::Result<bool>;
            }
            fn try_clone(&self) -> serialport::Result<Box<dyn SerialPort>> {
                panic!("guarded ports must never call serialport::try_clone")
            }
        }

        fn owned(
            deadline: Instant,
        ) -> (
            SerialTransport,
            Arc<WindowsSerialLease>,
            WindowsSerialCleanupWitness,
            Arc<Counters>,
        ) {
            let counters = Arc::new(Counters::default());
            let (transport, lease, cleanup) = SerialTransport::verified_port(
                SerialConfig {
                    port_name: "invalid:fixture:never-open".into(),
                    ..SerialConfig::default()
                },
                Box::new(Port {
                    counters: counters.clone(),
                }),
                Box::new(Port {
                    counters: counters.clone(),
                }),
                None,
                deadline,
            );
            (transport, lease, cleanup, counters)
        }

        #[test]
        fn verified_handoff_pending_never_reads_or_writes_and_revokes_exact_handles() {
            let (mut transport, lease, cleanup, counters) =
                owned(Instant::now() + Duration::from_secs(5));
            assert!(!lease.adopt());
            assert!(!cleanup.is_released());
            transport.open().unwrap();
            assert_eq!(lease.state(), VerifiedState::Started);
            assert!(matches!(transport.send(b"x"), Err(TransportError::NotOpen)));
            let params = janus_core::ConnectParams {
                port_name: transport.config().port_name.clone(),
                ..Default::default()
            };
            assert!(matches!(
                transport.configure_serial(params),
                Err(TransportError::NotOpen)
            ));
            lease.revoke();
            let until = Instant::now() + Duration::from_secs(2);
            while !cleanup.is_released() && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
            assert!(!lease.adopt());
            assert!(cleanup.is_released());
            assert!(!transport.is_open());
            assert_eq!(counters.reads.load(Ordering::SeqCst), 0);
            assert_eq!(counters.writes.load(Ordering::SeqCst), 0);
            assert_eq!(counters.drops.load(Ordering::SeqCst), 2);
            assert!(matches!(transport.open(), Err(TransportError::NotOpen)));
        }

        #[test]
        fn verified_handoff_close_and_expired_sources_release_pair_cannot_open_twice() {
            for early_close in [false, true] {
                let now = Instant::now();
                let deadline = if early_close {
                    now + Duration::from_secs(5)
                } else {
                    now
                };
                let (mut transport, lease, cleanup, counters) = owned(deadline);
                if early_close {
                    transport.close().unwrap();
                }
                assert!(transport.open().is_err());
                assert!(matches!(transport.open(), Err(TransportError::NotOpen)));
                assert!(!lease.adopt());
                assert!(cleanup.is_released());
                assert_eq!(counters.drops.load(Ordering::SeqCst), 2);
            }
        }

        #[test]
        fn verified_handoff_adoption_transfers_exact_live_handles_to_local_close() {
            let (mut transport, lease, cleanup, counters) =
                owned(Instant::now() + Duration::from_secs(5));
            transport.open().unwrap();
            assert!(lease.adopt());
            assert!(!lease.adopt());
            lease.revoke();
            assert_eq!(lease.state(), VerifiedState::Adopted);
            assert!(!cleanup.is_released());
            transport.send(b"local test").unwrap();
            transport.close().unwrap();
            assert!(cleanup.is_released());
            assert_eq!(counters.writes.load(Ordering::SeqCst), 1);
            assert_eq!(counters.drops.load(Ordering::SeqCst), 2);
            assert!(matches!(transport.open(), Err(TransportError::NotOpen)));
        }
    }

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
            "{} 路 {} 路 {}",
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
    fn virtual_pair_line_control() {
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let [mut a, mut b] = ["COM9", "COM10"].map(|port| {
            SerialTransport::new(SerialConfig {
                port_name: port.into(),
                ..Default::default()
            })
        });
        use crate::SerialLineControl::{Break, Dtr, Rts};
        assert_eq!(a.serial_line_status(), Err(TransportError::NotOpen));
        assert_eq!(a.set_serial_line(Dtr(true)), Err(TransportError::NotOpen));
        a.open().unwrap();
        b.open().unwrap();
        for (rts, dtr) in [(false, false), (true, false), (false, true), (false, false)] {
            a.set_serial_line(Rts(rts)).unwrap();
            a.set_serial_line(Dtr(dtr)).unwrap();
            let deadline = Instant::now() + std::time::Duration::from_secs(1);
            loop {
                let status = b.serial_line_status().unwrap();
                if (status.cts, status.dsr, status.dcd) == (rts, dtr, dtr) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "unexpected peer status: {status:?}"
                );
                thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let rx = b.subscribe();
        a.set_serial_line(Break(true)).unwrap();
        a.set_serial_line(Break(false)).unwrap();
        a.send(b"line-control\n").unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(1);
        let mut seen = Vec::new();
        while !seen.ends_with(b"line-control\n") {
            let packet = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            seen.extend(packet.payload);
        }
        a.close().unwrap();
        b.close().unwrap();
        assert_eq!(a.serial_line_status(), Err(TransportError::NotOpen));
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
