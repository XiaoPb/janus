//! RFC 2217 client. Never exposes a raw TCP session when negotiation fails.
use super::{COM_PORT, Command, Decoder, Event, Negotiation, Role, encode_data};
use crate::{
    DataPacket, SerialLineControl, SerialLineStatus, Subscribers, Transport, TransportError,
    TransportEvent, driver,
    session::{Boundary, Capabilities, Route, Session},
};
use janus_core::{ConnectParams, Direction, Parity, SerialFlowControl};
use parking_lot::Mutex;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    sync::{Arc, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_ADDRESSES: usize = 16;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);
const READ_WAKE: Duration = Duration::from_millis(100);
const MODEM_POLL_TIMEOUT: Duration = Duration::from_millis(200);
const MODEM_STATUS_FRESHNESS: Duration = Duration::from_millis(500);
const MAX_EARLY_BYTES: usize = 64 * 1024;
const BREAK_CLEAR_WRITE_TIMEOUT: Duration = Duration::from_millis(50);

type Result<T> = std::result::Result<T, TransportError>;

#[derive(Default)]
struct State {
    writer: Option<TcpStream>,
    ack: Option<(Command, flume::Sender<Command>)>,
    failure: Option<TransportError>,
    modem_status: Option<(Instant, u8)>,
    break_maybe_asserted: bool,
    notices: Option<flume::Sender<driver::Notice>>,
    packets: Subscribers<DataPacket>,
    events: Option<mpsc::Sender<TransportEvent>>,
    early: Vec<u8>,
    active: bool,
}

impl State {
    fn emit(&self, event: TransportEvent) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }

    fn rx(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if !self.active {
            if self.early.len() + data.len() > MAX_EARLY_BYTES {
                return Err(TransportError::QueueFull);
            }
            self.early.extend_from_slice(data);
            return Ok(());
        }
        if let Some(tx) = &self.notices {
            tx.try_send(driver::Notice::Rx(data.to_vec()))
                .map_err(|_| TransportError::QueueFull)?;
        }
        self.packet(Direction::Rx, data);
        Ok(())
    }

    fn packet(&self, direction: Direction, data: &[u8]) {
        self.packets.publish(&DataPacket {
            timestamp: Instant::now(),
            direction,
            payload: data.to_vec(),
        });
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.writer
            .as_mut()
            .ok_or_else(|| TransportError::Operation("RFC 2217 link closed".into()))?
            .write_all(bytes)
            .map_err(operation)
    }

    fn shutdown(&mut self) {
        if let Some(mut socket) = self.writer.take() {
            // A failed assertion ACK does not imply Break was never applied.
            // Clear best effort, without waiting for a peer which may be gone.
            if self.break_maybe_asserted {
                let _ = socket.set_write_timeout(Some(BREAK_CLEAR_WRITE_TIMEOUT));
                if let Ok(bytes) = Command::Control(6).encode(Role::Client) {
                    let _ = socket.write_all(&bytes);
                }
            }
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.ack.take();
        self.modem_status = None;
        self.break_maybe_asserted = false;
        self.active = false;
        self.early.clear();
    }
}

pub struct Rfc2217Client {
    addresses: Vec<SocketAddr>,
    peer: Rfc2217ConnectedPeer,
    params: ConnectParams,
    state: Arc<Mutex<State>>,
    reader: Option<JoinHandle<()>>,
}

fn operation(error: io::Error) -> TransportError {
    TransportError::diagnosed_io(
        janus_core::diagnostic::Domain::Rfc2217,
        janus_core::diagnostic::Operation::Unknown,
        &error,
        format!("operation failed: RFC 2217: {error}"),
    )
}

fn settings(p: &ConnectParams) -> Result<[Command; 5]> {
    if p.baud_rate == 0 || !(5..=8).contains(&p.data_bits) || !(1..=2).contains(&p.stop_bits) {
        return Err(TransportError::InvalidConfiguration(
            "invalid RFC 2217 framing".into(),
        ));
    }
    let parity = match p.parity {
        Parity::None => 1,
        Parity::Odd => 2,
        Parity::Even => 3,
    };
    Ok([
        Command::Baud(p.baud_rate),
        Command::DataSize(p.data_bits),
        Command::Parity(parity),
        Command::StopSize(p.stop_bits),
        Command::Control(match p.flow_control {
            SerialFlowControl::None => 1,
            SerialFlowControl::XonXoff => 2,
            SerialFlowControl::RtsCts => 3,
        }),
    ])
}

fn wait<T>(rx: &flume::Receiver<T>, deadline: Instant) -> Result<T> {
    rx.recv_deadline(deadline).map_err(|error| {
        use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity};
        TransportError::Diagnosed {
            incident: Incident::new(
                Domain::Rfc2217,
                Operation::Unknown,
                match error {
                    flume::RecvTimeoutError::Timeout => Reason::Timeout,
                    flume::RecvTimeoutError::Disconnected => Reason::Disconnected,
                },
                Severity::Error,
            ),
            message: format!("operation failed: RFC 2217 control negotiation failed: {error}"),
        }
    })
}

impl Rfc2217Client {
    pub fn new(address: SocketAddr, params: ConnectParams) -> Result<Self> {
        Self::with_addresses([address], params)
    }

    /// Connect through a bounded set of resolved candidates. Only socket
    /// connection failures permit trying another endpoint; an RFC rejection
    /// on an established socket is a final error.
    pub fn with_addresses(
        addresses: impl IntoIterator<Item = SocketAddr>,
        params: ConnectParams,
    ) -> Result<Self> {
        settings(&params)?;
        let mut peers = Vec::new();
        for address in addresses.into_iter().take(MAX_ADDRESSES * 4) {
            let ip = address.ip().to_canonical();
            if address.port() != 0
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && ip != std::net::Ipv4Addr::BROADCAST
                && !peers.contains(&address)
            {
                peers.push(address);
                if peers.len() == MAX_ADDRESSES {
                    break;
                }
            }
        }
        if peers.is_empty() {
            return Err(TransportError::InvalidConfiguration(
                "RFC 2217 needs a concrete peer".into(),
            ));
        }
        Ok(Self {
            addresses: peers,
            peer: Rfc2217ConnectedPeer::default(),
            params,
            state: Arc::default(),
            reader: None,
        })
    }

    fn connect_peer(&self) -> io::Result<TcpStream> {
        let time = Instant::now();
        let mut last = io::Error::new(io::ErrorKind::AddrNotAvailable, "no usable RFC 2217 peer");
        for (i, address) in self.addresses.iter().enumerate() {
            let timeout =
                CONNECT_TIMEOUT.saturating_sub(time.elapsed()) / (self.addresses.len() - i) as u32;
            if timeout.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match TcpStream::connect_timeout(address, timeout) {
                Ok(socket) => return Ok(socket),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    fn config(&mut self, commands: [Command; 5], deadline: Instant) -> Result<()> {
        for command in commands {
            self.request(command, deadline)?;
        }
        Ok(())
    }

    /// RFC2217 has no request IDs: serialize requests and match command family
    /// and exact value. A duplicate identical reply cannot be distinguished
    /// from a new request's reply. The modem poll has the same format as
    /// unsolicited notifications: return the first observed level in the
    /// pending poll window, not a guaranteed causal response.
    fn request(&mut self, command: Command, deadline: Instant) -> Result<Command> {
        let (tx, rx) = flume::bounded(1);
        {
            let mut state = self.state.lock();
            if state.writer.is_none() {
                return Err(TransportError::NotOpen);
            }
            if command == Command::Control(5) {
                state.break_maybe_asserted = true;
            }
            state.ack = Some((command.clone(), tx));
            state.write(&command.encode(Role::Client).map_err(wire)?)?;
        }
        let actual = wait(&rx, deadline)?;
        if !matches!(
            (&command, &actual),
            (Command::ModemState(_), Command::ModemState(_))
        ) && command != actual
        {
            return Err(wire(super::WireError::Refused));
        }
        if command == Command::Control(6) {
            self.state.lock().break_maybe_asserted = false;
        }
        Ok(actual)
    }

    fn fail_control<T>(&mut self, error: TransportError) -> Result<T> {
        // Never retry on this socket. Late replies cannot be associated with
        // the next request and partial settings may already have been applied.
        let error = error.diagnosed(
            janus_core::diagnostic::Domain::Rfc2217,
            janus_core::diagnostic::Operation::Configure,
        );
        let error = TransportError::Diagnosed {
            incident: error.diagnostic(
                janus_core::diagnostic::Domain::Rfc2217,
                janus_core::diagnostic::Operation::Configure,
            ),
            message: error.to_string(),
        };
        let mut state = self.state.lock();
        if state.active {
            state.emit(TransportEvent::Error(error.clone()));
            state.emit(TransportEvent::Disconnected {
                reason: "RFC 2217 remote control unconfirmed".into(),
            });
        }
        state.failure = Some(error.clone());
        state.shutdown();
        Err(error)
    }

    fn establish(&mut self) -> Result<()> {
        let socket = self.connect_peer().map_err(operation)?;
        let address = socket.peer_addr().map_err(operation)?;
        let deadline = Instant::now() + OPEN_TIMEOUT;
        socket.set_nodelay(true).map_err(operation)?;
        socket
            .set_read_timeout(Some(READ_WAKE))
            .map_err(operation)?;
        socket
            .set_write_timeout(Some(OPEN_TIMEOUT))
            .map_err(operation)?;
        let reader = socket.try_clone().map_err(operation)?;
        let mut negotiation = Negotiation::new(Role::Client);
        let proposal = negotiation.start();
        {
            let mut state = self.state.lock();
            state.failure = None;
            state.writer = Some(socket);
            state.write(&proposal)?;
        }
        let (ready, wait_ready) = flume::bounded(1);
        let state = Arc::clone(&self.state);
        self.reader = Some(
            thread::Builder::new()
                .name("janus-rfc2217-rx".into())
                .spawn(move || reader_loop(reader, state, negotiation, ready))
                .map_err(operation)?,
        );
        wait(&wait_ready, deadline)?;
        self.config(settings(&self.params)?, deadline)?;
        let mut state = self.state.lock();
        if state.writer.is_none() {
            return Err(TransportError::Operation(
                "RFC 2217 peer closed during configuration".into(),
            ));
        }
        state.active = true;
        state.emit(TransportEvent::Open);
        let early = std::mem::take(&mut state.early);
        state.rx(&early)?;
        let _ = self.peer.0.set(address);
        Ok(())
    }
}

fn wire(error: super::WireError) -> TransportError {
    use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity};
    TransportError::Diagnosed {
        incident: Incident::new(
            Domain::Rfc2217,
            Operation::Unknown,
            match error {
                super::WireError::Malformed | super::WireError::UnexpectedReply => {
                    Reason::InvalidResponse
                }
                super::WireError::Unsupported => Reason::Unsupported,
                super::WireError::Refused => Reason::Denied,
            },
            Severity::Error,
        ),
        message: format!("operation failed: RFC 2217 protocol: {error:?}"),
    }
}

fn reader_loop(
    mut socket: TcpStream,
    shared: Arc<Mutex<State>>,
    mut negotiation: Negotiation,
    ready: flume::Sender<()>,
) {
    let mut result = read(&mut socket, &shared, &mut negotiation, ready);
    let mut state = shared.lock();
    let failed_control = state.failure.is_some();
    if let Some(error) = state.failure.take() {
        result = Err(error);
    }
    let locally_closed = state.writer.is_none();
    let active = state.active;
    state.shutdown();
    if active {
        if let Err(error) = &result {
            state.emit(TransportEvent::Error(error.clone()));
        }
        state.emit(TransportEvent::Disconnected {
            reason: "RFC 2217 closed".into(),
        });
    }
    let tx = state.notices.clone();
    drop(state);
    if (!locally_closed || failed_control)
        && let Some(tx) = tx
    {
        let _ = tx.send(driver::Notice::End(result));
    }
}

fn read(
    socket: &mut TcpStream,
    shared: &Mutex<State>,
    negotiation: &mut Negotiation,
    ready: flume::Sender<()>,
) -> Result<()> {
    let mut ready = Some(ready);
    let mut decoder = Decoder::default();
    let mut buf = [0; 4096];
    loop {
        if shared.lock().writer.is_none() {
            return Ok(());
        }
        let n = match socket.read(&mut buf) {
            Ok(0) => {
                return if decoder.finish() {
                    Ok(())
                } else {
                    Err(wire(super::WireError::Malformed))
                };
            }
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(operation(e)),
        };
        let mut data = Vec::with_capacity(n);
        let mut result = Ok(());
        let mut ack = None;
        let mut state = shared.lock();
        decoder.feed(&buf[..n], |event| {
            if result.is_err() {
                return;
            }
            result = match event {
                Event::Data(value) => {
                    data.push(value);
                    Ok(())
                }
                Event::Option { verb, option } => {
                    let output = negotiation.receive(verb, option);
                    if negotiation.refused() {
                        Err(TransportError::Operation(
                            "RFC 2217 required Telnet option refused".into(),
                        ))
                    } else {
                        state.write(&output)
                    }
                }
                Event::Subnegotiation {
                    option: COM_PORT,
                    data,
                } => match Command::decode(Role::Client, &data) {
                    Ok(reply) => {
                        if let Command::ModemState(value) = &reply {
                            state.modem_status = Some((Instant::now(), *value));
                        }
                        if state
                            .ack
                            .as_ref()
                            .is_some_and(|(expected, _)| same_family(expected, &reply))
                            && let Some((_, tx)) = state.ack.take()
                        {
                            ack = Some((tx, reply));
                        }
                        Ok(())
                    }
                    Err(super::WireError::Unsupported) => Ok(()),
                    Err(e) => Err(wire(e)),
                },
                Event::Malformed => Err(wire(super::WireError::Malformed)),
                _ => Ok(()),
            };
        });
        result?;
        state.rx(&data)?;
        drop(state);
        // Only release the next command after THIS read batch is fully decoded.
        if negotiation.ready()
            && let Some(tx) = ready.take()
        {
            let _ = tx.try_send(());
        }
        if let Some((tx, reply)) = ack {
            let _ = tx.try_send(reply);
        }
    }
}

fn same_family(expected: &Command, actual: &Command) -> bool {
    fn control_family(v: u8) -> Option<u8> {
        match v {
            0..=3 => Some(0),   // outbound flow configuration
            4..=6 => Some(1),   // Break
            7..=9 => Some(2),   // DTR
            10..=12 => Some(3), // RTS
            _ => None,
        }
    }
    match (expected, actual) {
        (Command::Control(a), Command::Control(b)) => {
            control_family(*a).is_some() && control_family(*a) == control_family(*b)
        }
        _ => std::mem::discriminant(expected) == std::mem::discriminant(actual),
    }
}

impl Transport for Rfc2217Client {
    fn open(&mut self) -> Result<()> {
        if self.state.lock().writer.is_some() {
            return Err(TransportError::AlreadyOpen);
        }
        self.close()?;
        if let Err(error) = self.establish() {
            let _ = self.close();
            return Err(TransportError::Diagnosed {
                incident: error.diagnostic(
                    janus_core::diagnostic::Domain::Rfc2217,
                    janus_core::diagnostic::Operation::Open,
                ),
                message: format!("open failed: {error}"),
            });
        }
        Ok(())
    }

    fn configure_serial(&mut self, params: ConnectParams) -> Result<()> {
        let commands = settings(&params)?;
        if let Err(error) = self.config(commands, Instant::now() + OPEN_TIMEOUT) {
            return self.fail_control(error);
        }
        self.params = params;
        Ok(())
    }

    fn set_serial_line(&mut self, control: SerialLineControl) -> Result<()> {
        if matches!(control, SerialLineControl::Rts(_))
            && self.params.flow_control == SerialFlowControl::RtsCts
        {
            return Err(TransportError::InvalidConfiguration(
                "RTS is owned by RTS/CTS flow control".into(),
            ));
        }
        let value = match control {
            SerialLineControl::Break(true) => 5,
            SerialLineControl::Break(false) => 6,
            SerialLineControl::Dtr(true) => 8,
            SerialLineControl::Dtr(false) => 9,
            SerialLineControl::Rts(true) => 11,
            SerialLineControl::Rts(false) => 12,
        };
        match self.request(Command::Control(value), Instant::now() + OPEN_TIMEOUT) {
            Ok(_) => Ok(()),
            Err(error) => self.fail_control(error),
        }
    }

    fn serial_line_status(&mut self) -> Result<SerialLineStatus> {
        // Empty command 7 is an optional pySerial-compatible poll, not a
        // required RFC2217 request. Some peers only send notifications.
        // A lost read does not leave remote settings uncertain, unlike a
        // lost mutation ACK, so expiration must not close the connection.
        let (tx, rx) = flume::bounded(1);
        let cached = {
            let mut state = self.state.lock();
            if !state.active {
                return Err(TransportError::NotOpen);
            }
            let cached = state
                .modem_status
                .filter(|(seen, _)| seen.elapsed() <= MODEM_STATUS_FRESHNESS);
            if cached.is_none() {
                let command = Command::ModemState(0);
                let bytes = command.encode(Role::Client).map_err(wire)?;
                state.ack = Some((command, tx));
                if let Err(error) = state.write(&bytes) {
                    drop(state);
                    return self.fail_control(error);
                }
            }
            cached
        };
        let value = if let Some((_, value)) = cached {
            value
        } else {
            match rx.recv_timeout(MODEM_POLL_TIMEOUT) {
                Ok(Command::ModemState(value)) => value,
                Ok(_) => unreachable!("family matched"),
                Err(flume::RecvTimeoutError::Timeout) => {
                    let mut state = self.state.lock();
                    if !state.active {
                        return Err(TransportError::NotOpen);
                    }
                    // Only this serialized read owns the pending slot. Late
                    // modem notifications update the cache and cannot satisfy
                    // any later mutation's different-family handshake.
                    state.ack.take();
                    match state
                        .modem_status
                        .filter(|(seen, _)| seen.elapsed() <= MODEM_STATUS_FRESHNESS)
                    {
                        Some((_, value)) => value,
                        None => return Err(TransportError::Unsupported),
                    }
                }
                Err(flume::RecvTimeoutError::Disconnected) => {
                    return Err(TransportError::NotOpen);
                }
            }
        };
        Ok(SerialLineStatus {
            cts: value & 0x10 != 0,
            dsr: value & 0x20 != 0,
            ri: value & 0x40 != 0,
            dcd: value & 0x80 != 0,
        })
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        let mut state = self.state.lock();
        if !state.active {
            return Err(TransportError::Operation(
                "RFC 2217 link is not open".into(),
            ));
        }
        for chunk in data.chunks(4096) {
            state.write(&encode_data(chunk))?;
        }
        state.packet(Direction::Tx, data);
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        {
            let mut state = self.state.lock();
            let active = state.active;
            state.shutdown();
            if active {
                state.emit(TransportEvent::Disconnected {
                    reason: "RFC 2217 closed locally".into(),
                });
            }
        }
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .map_err(|_| TransportError::Operation("RFC 2217 reader panicked".into()))?;
        }
        Ok(())
    }

    fn subscribe(&self) -> mpsc::Receiver<DataPacket> {
        self.state.lock().packets.subscribe()
    }

    fn subscribe_events(&self) -> mpsc::Receiver<TransportEvent> {
        let (tx, rx) = mpsc::channel();
        self.state.lock().events = Some(tx);
        rx
    }
}

impl Drop for Rfc2217Client {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Read-only connection metadata, available when the full RFC handshake succeeds.
#[derive(Clone, Default)]
pub struct Rfc2217ConnectedPeer(Arc<OnceLock<SocketAddr>>);

impl Rfc2217ConnectedPeer {
    pub fn get(&self) -> Option<&SocketAddr> {
        self.0.get()
    }
}

impl Rfc2217Client {
    pub fn into_session_with_peer(mut self) -> (Session, Rfc2217ConnectedPeer) {
        let peer = self.peer.clone();
        let session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                let (notice_tx, notice_rx) = driver::notice_channel();
                self.state.lock().notices = Some(notice_tx);
                self.open()?;
                out.opened();
                driver::run(&mut self, commands, notice_rx, out, Route::Default)
            },
        )
        .with_serial_lines();
        (session, peer)
    }
}

impl From<Rfc2217Client> for Session {
    fn from(transport: Rfc2217Client) -> Self {
        transport.into_session_with_peer().0
    }
}
