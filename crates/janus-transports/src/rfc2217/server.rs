//! One cooperative RFC 2217 peer owns one selected serial endpoint.
use super::{COM_PORT, Command, Decoder, Event, Negotiation, Role, encode_data};
use crate::serial::SerialConfig;
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) const IO_TIMEOUT: Duration = Duration::from_millis(25);
const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(5);

/// Exclusive endpoint. Implementations must bound blocking read/write time;
/// timeout/WouldBlock from read means no bytes, rather than a disconnected port.
/// Commands return the actual state, not an echo of unapplied settings.
pub trait SerialEndpoint: Read + Write + Send {
    fn command(&mut self, request: Command) -> io::Result<Option<Command>>;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerStatus {
    Listening,
    Negotiating,
    Connected,
    Stopped,
}
pub struct Rfc2217Server {
    addr: SocketAddr,
    status: Arc<State>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl Rfc2217Server {
    /// Plaintext RFC 2217. Bind only to an explicitly selected interface.
    pub fn start(bind: SocketAddr, serial: SerialConfig) -> io::Result<Self> {
        serial
            .validate()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Self::start_with(bind, move || super::server_serial::open(&serial))
    }
    pub fn start_with(
        bind: SocketAddr,
        mut make: impl FnMut() -> io::Result<Box<dyn SerialEndpoint>> + Send + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(bind)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new((ServerStatus::Listening, None, None)));
        let cancelled = stop.clone();
        let state = status.clone();
        let worker = thread::Builder::new()
            .name("janus-rfc2217-server".into())
            .spawn(move || {
                let result = run(&listener, &cancelled, &state, &mut make);
                let mut state = state.lock().unwrap();
                state.0 = ServerStatus::Stopped;
                state.2 = None;
                if let Err(e) = &result {
                    state.1 = Some(e.to_string())
                }
                result
            })?;
        Ok(Self {
            addr,
            status,
            stop,
            worker: Some(worker),
        })
    }
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }
    pub fn status(&self) -> ServerStatus {
        self.status.lock().unwrap().0
    }
    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.status.lock().unwrap().2
    }
    pub fn last_error(&self) -> Option<String> {
        self.status.lock().unwrap().1.clone()
    }
    pub fn stop(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("RFC 2217 server worker panicked"))??;
        }
        Ok(())
    }
}
impl Drop for Rfc2217Server {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

type State = Mutex<(ServerStatus, Option<String>, Option<SocketAddr>)>;
fn pending(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}
fn run(
    listener: &TcpListener,
    stop: &AtomicBool,
    state: &State,
    make: &mut dyn FnMut() -> io::Result<Box<dyn SerialEndpoint>>,
) -> io::Result<()> {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((socket, peer)) => {
                *state.lock().unwrap() = (ServerStatus::Negotiating, None, Some(peer));
                let result = serve(socket, listener, stop, state, make);
                let mut state = state.lock().unwrap();
                state.0 = ServerStatus::Listening;
                state.2 = None;
                state.1 = result.err().map(|e| e.to_string());
            }
            Err(e) if pending(&e) => thread::sleep(IO_TIMEOUT),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn wire_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid RFC 2217 data or negotiation",
    )
}
fn serve(
    mut socket: TcpStream,
    listener: &TcpListener,
    stop: &AtomicBool,
    state: &State,
    make: &mut dyn FnMut() -> io::Result<Box<dyn SerialEndpoint>>,
) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    let deadline = Instant::now() + NEGOTIATION_TIMEOUT;
    let mut negotiation = Negotiation::new(Role::Server);
    let mut decoder = Decoder::default();
    let mut endpoint: Option<Box<dyn SerialEndpoint>> = None;
    let mut suspended = false;
    let mut network = [0; 2048];
    let mut uart = [0; 2048];
    socket.write_all(&negotiation.start())?;
    while !stop.load(Ordering::Acquire) {
        // Drain only a bounded number per iteration, so other peers cannot
        // starve reads or take the negotiated peer's serial lease.
        for _ in 0..8 {
            match listener.accept() {
                Ok((other, _)) => {
                    let _ = other.shutdown(std::net::Shutdown::Both);
                }
                Err(e) if pending(&e) => break,
                Err(e) => return Err(e),
            }
        }
        if endpoint.is_none() && Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "RFC 2217 negotiation timed out",
            ));
        }
        match socket.read(&mut network) {
            Ok(0) => {
                return if decoder.finish() {
                    Ok(())
                } else {
                    Err(wire_error())
                };
            }
            Ok(count) => {
                let mut events = Vec::with_capacity(count);
                decoder.feed(&network[..count], |event| events.push(event));
                let mut payload = Vec::with_capacity(count);
                for event in events {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if let Event::Data(b) = event {
                        if endpoint.is_none() {
                            return Err(wire_error());
                        }
                        payload.push(b);
                        continue;
                    }
                    if !payload.is_empty() {
                        endpoint
                            .as_mut()
                            .ok_or_else(wire_error)?
                            .write_all(&payload)?;
                        payload.clear();
                    }
                    match event {
                        Event::Option { verb, option } => {
                            socket.write_all(&negotiation.receive(verb, option))?;
                            if negotiation.refused() {
                                return Err(wire_error());
                            }
                            if negotiation.ready() && endpoint.is_none() {
                                endpoint = Some(make()?);
                                state.lock().unwrap().0 = ServerStatus::Connected;
                            }
                        }
                        Event::Subnegotiation {
                            option: COM_PORT,
                            data,
                        } => {
                            let serial = endpoint.as_mut().ok_or_else(wire_error)?;
                            let command =
                                Command::decode(Role::Server, &data).map_err(|_| wire_error())?;
                            let reply = match command {
                                Command::Suspend => {
                                    suspended = true;
                                    None
                                }
                                Command::Resume => {
                                    suspended = false;
                                    None
                                }
                                _ => serial.command(command)?,
                            };
                            if let Some(reply) = reply {
                                socket.write_all(
                                    &reply.encode(Role::Server).map_err(|_| wire_error())?,
                                )?;
                            }
                        }
                        Event::Malformed => return Err(wire_error()),
                        Event::Subnegotiation { .. } => {}
                        Event::Data(_) => unreachable!(),
                    }
                }
                if !payload.is_empty() {
                    endpoint
                        .as_mut()
                        .ok_or_else(wire_error)?
                        .write_all(&payload)?;
                }
            }
            Err(e) if pending(&e) => {}
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => return Ok(()),
            Err(e) => return Err(e),
        }
        if !suspended && let Some(serial) = &mut endpoint {
            match serial.read(&mut uart) {
                Ok(0) => {}
                Ok(count) => socket.write_all(&encode_data(&uart[..count]))?,
                Err(e) if pending(&e) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}
