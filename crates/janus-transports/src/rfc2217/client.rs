//! RFC 2217 client. Never exposes a raw TCP session when negotiation fails.
use super::{COM_PORT, Command, Decoder, Event, Negotiation, Role, encode_data};
use crate::{
    DataPacket, Subscribers, Transport, TransportError, TransportEvent, driver,
    session::{Boundary, Capabilities, Route, Session},
};
use janus_core::{ConnectParams, Direction, Parity};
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
const MAX_EARLY_BYTES: usize = 64 * 1024;

type Result<T> = std::result::Result<T, TransportError>;

#[derive(Default)]
struct State {
    writer: Option<TcpStream>,
    ack: Option<(std::mem::Discriminant<Command>, flume::Sender<Command>)>,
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
        if let Some(socket) = self.writer.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.ack.take();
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
    TransportError::Operation(format!("RFC 2217: {error}"))
}

fn settings(p: &ConnectParams) -> Result<[Command; 4]> {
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
    ])
}

fn wait<T>(rx: &flume::Receiver<T>, deadline: Instant) -> Result<T> {
    rx.recv_deadline(deadline).map_err(|error| {
        TransportError::Operation(format!("RFC 2217 control negotiation failed: {error}"))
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

    fn config(&mut self, commands: [Command; 4], deadline: Instant) -> Result<()> {
        for command in commands {
            let (tx, rx) = flume::bounded(1);
            {
                let mut state = self.state.lock();
                state.ack = Some((std::mem::discriminant(&command), tx));
                state.write(&command.encode(Role::Client).map_err(wire)?)?;
            }
            let actual = wait(&rx, deadline)?;
            command.check_config_reply(&actual).map_err(wire)?;
        }
        Ok(())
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
    TransportError::Operation(format!("RFC 2217 protocol: {error:?}"))
}

fn reader_loop(
    mut socket: TcpStream,
    shared: Arc<Mutex<State>>,
    mut negotiation: Negotiation,
    ready: flume::Sender<()>,
) {
    let result = read(&mut socket, &shared, &mut negotiation, ready);
    let mut state = shared.lock();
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
    if !locally_closed && let Some(tx) = tx {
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
            Ok(0) => return Ok(()),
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
                    Ok(
                        reply @ (Command::Baud(_)
                        | Command::DataSize(_)
                        | Command::Parity(_)
                        | Command::StopSize(_)),
                    ) => {
                        if state.ack.as_ref().is_some_and(|(expected, _)| {
                            *expected == std::mem::discriminant(&reply)
                        }) && let Some((_, tx)) = state.ack.take()
                        {
                            ack = Some((tx, reply));
                        }
                        Ok(())
                    }
                    Ok(_) | Err(super::WireError::Unsupported) => Ok(()),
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

impl Transport for Rfc2217Client {
    fn open(&mut self) -> Result<()> {
        if self.state.lock().writer.is_some() {
            return Err(TransportError::AlreadyOpen);
        }
        self.close()?;
        if let Err(error) = self.establish() {
            let _ = self.close();
            return Err(TransportError::OpenFailed(error.to_string()));
        }
        Ok(())
    }

    fn configure_serial(&mut self, params: ConnectParams) -> Result<()> {
        let commands = settings(&params)?;
        if let Err(error) = self.config(commands, Instant::now() + OPEN_TIMEOUT) {
            // A prior setting may have succeeded; do not report an atomic success
            // or keep exchanging bytes with an uncertain remote UART setup.
            let mut state = self.state.lock();
            if state.active {
                state.emit(TransportEvent::Error(error.clone()));
                state.emit(TransportEvent::Disconnected {
                    reason: "RFC 2217 remote configuration unconfirmed".into(),
                });
            }
            state.shutdown();
            return Err(error);
        }
        self.params = params;
        Ok(())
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
        );
        (session, peer)
    }
}

impl From<Rfc2217Client> for Session {
    fn from(transport: Rfc2217Client) -> Self {
        transport.into_session_with_peer().0
    }
}
