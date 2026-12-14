use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use janus_core::Direction;
use parking_lot::Mutex;

use crate::{DataPacket, Subscribers, Transport, TransportError, TransportEvent};

const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct State {
    writer: Option<TcpStream>,
    events: Option<mpsc::Sender<TransportEvent>>,
    packets: Subscribers<DataPacket>,
    rx: u64,
    tx: u64,
}

impl State {
    fn emit(&self, event: TransportEvent) {
        if let Some(sender) = &self.events {
            let _ = sender.send(event);
        }
    }

    fn disconnect(&mut self, reason: &str, error: Option<TransportError>) {
        if let Some(stream) = self.writer.take() {
            let _ = stream.shutdown(Shutdown::Both);
            if let Some(err) = error {
                self.emit(TransportEvent::Error(err));
            }
            self.emit(TransportEvent::Disconnected {
                reason: reason.into(),
            });
        }
    }

    fn packet(&mut self, direction: Direction, bytes: &[u8]) {
        match direction {
            Direction::Rx => self.rx += bytes.len() as u64,
            Direction::Tx => self.tx += bytes.len() as u64,
        }
        self.packets.publish(&DataPacket {
            direction,
            timestamp: Instant::now(),
            payload: bytes.to_vec(),
        });
    }
}

/// Numeric loopback-only TCP client. RX boundaries are arbitrary stream chunks,
/// not messages. An idle socket remains connected until EOF, failure or close.
pub struct TcpTransport {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    reader: Option<JoinHandle<()>>,
}

impl TcpTransport {
    pub fn new(addr: SocketAddr) -> Result<Self, TransportError> {
        if addr.port() == 0
            || !matches!(
                addr.ip(),
                IpAddr::V4(Ipv4Addr::LOCALHOST) | IpAddr::V6(Ipv6Addr::LOCALHOST)
            )
        {
            return Err(TransportError::InvalidConfiguration(
                "TCP requires 127.0.0.1 or ::1 and a nonzero port".into(),
            ));
        }
        Ok(Self {
            addr,
            state: Arc::default(),
            reader: None,
        })
    }

    pub fn is_open(&self) -> bool {
        self.state.lock().writer.is_some()
    }

    /// Cumulative RX and TX bytes, including previous connections.
    pub fn stats(&self) -> (u64, u64) {
        let state = self.state.lock();
        (state.rx, state.tx)
    }

    fn read_loop(mut stream: TcpStream, shared: Arc<Mutex<State>>) {
        let mut buf = [0; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    shared.lock().disconnect("TCP peer closed", None);
                    return;
                }
                Ok(n) => {
                    let mut state = shared.lock();
                    if state.writer.is_none() {
                        return;
                    }
                    state.packet(Direction::Rx, &buf[..n]);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    if shared.lock().writer.is_none() {
                        return;
                    }
                }
                Err(e) => {
                    let reason = format!("TCP read failed: {e}");
                    shared
                        .lock()
                        .disconnect(&reason, Some(TransportError::Operation(reason.clone())));
                    return;
                }
            }
        }
    }
}

impl Transport for TcpTransport {
    fn open(&mut self) -> Result<(), TransportError> {
        if self.is_open() {
            return Err(TransportError::AlreadyOpen);
        }
        self.close()?; // Join a prior EOF reader before publishing a new session.
        let fail = |e: io::Error| TransportError::OpenFailed(format!("TCP {}: {e}", self.addr));
        let writer = TcpStream::connect_timeout(&self.addr, IO_TIMEOUT).map_err(fail)?;
        writer.set_nodelay(true).map_err(fail)?;
        writer.set_write_timeout(Some(IO_TIMEOUT)).map_err(fail)?;
        writer.set_read_timeout(Some(IO_TIMEOUT)).map_err(fail)?;
        let reader = writer.try_clone().map_err(fail)?;
        let shared = self.state.clone();
        // Serialize Open before any RX or immediate peer EOF.
        let mut state = self.state.lock();
        self.reader = Some(
            thread::Builder::new()
                .name("janus-tcp-rx".into())
                .spawn(move || Self::read_loop(reader, shared))
                .map_err(fail)?,
        );
        state.writer = Some(writer);
        state.emit(TransportEvent::Open);
        Ok(())
    }

    fn send(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let mut state = self.state.lock();
        let writer = state.writer.as_mut().ok_or(TransportError::NotOpen)?;
        if data.is_empty() {
            return Ok(());
        }
        if let Err(e) = writer.write_all(data) {
            let reason = format!("TCP write failed: {e}");
            let err = TransportError::Operation(reason.clone());
            state.disconnect(&reason, Some(err.clone()));
            return Err(err);
        }
        state.packet(Direction::Tx, data);
        Ok(())
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.state.lock().disconnect("TCP closed locally", None);
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .map_err(|_| TransportError::Operation("TCP reader panicked".into()))?;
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

impl Drop for TcpTransport {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
