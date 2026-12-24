//! Loopback-only independent Modbus TCP simulator. No hardware or network bridge.
//! A single bounded nonblocking worker owns the listener and at most four sockets.
//! Invalid MBAP/protocol/unit closes just that peer; application exceptions preserve framing.
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Identity is process-wide: another AppService or a restarted listener at
// the same endpoint cannot inherit a previously rendered local action.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const MAX_CLIENTS: usize = 4;
const MAX_ADU: usize = 260;
const MAX_TABLE_SIZE: u16 = 4096;
const MAX_PAGE: u16 = 256;
const IO_SLICE: Duration = Duration::from_millis(5);
const FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulatorConfig {
    pub bind: SocketAddr,
    pub unit_id: u8,
    pub table_size: u16,
    pub allow_writes: bool,
}

impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            unit_id: 1,
            table_size: 256,
            allow_writes: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Coils,
    DiscreteInputs,
    HoldingRegisters,
    InputRegisters,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Bit(bool),
    Register(u16),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SimulatorStats {
    pub running: bool,
    pub active_clients: usize,
    pub accepted_clients: u64,
    pub rejected_clients: u64,
    pub requests: u64,
    pub exceptions: u64,
    pub writes: u64,
}

struct Memory {
    coils: Vec<bool>,
    discrete: Vec<bool>,
    holding: Vec<u16>,
    input: Vec<u16>,
    stats: SimulatorStats,
    allow_writes: bool,
}
impl Memory {
    fn new(size: u16, allow_writes: bool) -> Self {
        let n = usize::from(size);
        Self {
            coils: vec![false; n],
            discrete: vec![false; n],
            holding: vec![0; n],
            input: vec![0; n],
            allow_writes,
            stats: SimulatorStats {
                running: true,
                ..Default::default()
            },
        }
    }
}

pub struct Simulator {
    config: SimulatorConfig,
    generation: u64,
    endpoint: SocketAddr,
    memory: Arc<Mutex<Memory>>,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn lock(memory: &Mutex<Memory>) -> std::sync::MutexGuard<'_, Memory> {
    memory
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn table_range(size: usize, start: u16, count: u16) -> Option<std::ops::Range<usize>> {
    let start = usize::from(start);
    let end = start.checked_add(usize::from(count))?;
    (count != 0 && end <= size).then_some(start..end)
}

impl Simulator {
    pub fn start(config: SimulatorConfig) -> io::Result<Self> {
        Self::start_guarded(config, || true)
    }

    pub(crate) fn start_guarded(
        config: SimulatorConfig,
        active: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        if !active() {
            return Err(invalid("simulator owner no longer active"));
        }
        if !matches!(config.bind.ip(), std::net::IpAddr::V4(ip) if ip == Ipv4Addr::LOCALHOST)
            && !matches!(config.bind.ip(), std::net::IpAddr::V6(ip) if ip == std::net::Ipv6Addr::LOCALHOST)
        {
            return Err(invalid("simulator requires 127.0.0.1 or ::1"));
        }
        if !matches!(config.unit_id, 1..=247 | 255) {
            return Err(invalid("simulator unit must be 1..247 or 255"));
        }
        if !(1..=MAX_TABLE_SIZE).contains(&config.table_size) {
            return Err(invalid("simulator table size must be 1..4096"));
        }
        let generation = NEXT_GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| io::Error::other("simulator generation exhausted"))?;
        let listener = TcpListener::bind(config.bind)?;
        listener.set_nonblocking(true)?;
        let endpoint = listener.local_addr()?;
        let memory = Arc::new(Mutex::new(Memory::new(
            config.table_size,
            config.allow_writes,
        )));
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_memory = Arc::clone(&memory);
        let worker_stopping = Arc::clone(&stopping);
        let unit = config.unit_id;
        let worker = thread::Builder::new()
            .name("janus-modbus-simulator".into())
            .spawn(move || {
                let result = serve(listener, &worker_memory, &worker_stopping, unit, &active);
                let mut memory = lock(&worker_memory);
                memory.stats.active_clients = 0;
                memory.stats.running = false;
                result
            })?;
        Ok(Self {
            config,
            generation,
            endpoint,
            memory,
            stopping,
            worker: Some(worker),
        })
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }
    pub fn config(&self) -> &SimulatorConfig {
        &self.config
    }
    /// Local operator only; synchronized with actual network mutation.
    pub(crate) fn set_network_writes(&mut self, allow: bool) {
        lock(&self.memory).allow_writes = allow;
        self.config.allow_writes = allow;
    }

    pub fn stats(&self) -> SimulatorStats {
        lock(&self.memory).stats
    }

    /// Snapshot one bounded page. The operator may locally edit any table,
    /// including the two tables which are read-only to external masters.
    pub fn page(&self, table: Table, start: u16, count: u16) -> io::Result<Vec<Value>> {
        if !(1..=MAX_PAGE).contains(&count) {
            return Err(invalid("simulator page must be 1..256 values"));
        }
        let range = table_range(usize::from(self.config.table_size), start, count)
            .ok_or_else(|| invalid("simulator page out of range"))?;
        let memory = lock(&self.memory);
        Ok(match table {
            Table::Coils => memory.coils[range]
                .iter()
                .copied()
                .map(Value::Bit)
                .collect(),
            Table::DiscreteInputs => memory.discrete[range]
                .iter()
                .copied()
                .map(Value::Bit)
                .collect(),
            Table::HoldingRegisters => memory.holding[range]
                .iter()
                .copied()
                .map(Value::Register)
                .collect(),
            Table::InputRegisters => memory.input[range]
                .iter()
                .copied()
                .map(Value::Register)
                .collect(),
        })
    }

    pub fn set_local(&self, table: Table, address: u16, value: Value) -> io::Result<()> {
        self.set_local_guarded(table, address, value, || true)
    }

    pub(crate) fn set_local_guarded(
        &self,
        table: Table,
        address: u16,
        value: Value,
        active: impl Fn() -> bool,
    ) -> io::Result<()> {
        let at = usize::from(address);
        if at >= usize::from(self.config.table_size) {
            return Err(invalid("simulator address out of range"));
        }
        let mut memory = lock(&self.memory);
        if !active() {
            return Err(invalid("simulator owner no longer active"));
        }
        match (table, value) {
            (Table::Coils, Value::Bit(v)) => memory.coils[at] = v,
            (Table::DiscreteInputs, Value::Bit(v)) => memory.discrete[at] = v,
            (Table::HoldingRegisters, Value::Register(v)) => memory.holding[at] = v,
            (Table::InputRegisters, Value::Register(v)) => memory.input[at] = v,
            _ => return Err(invalid("simulator value type does not match table")),
        }
        Ok(())
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.stopping.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let result = worker
                .join()
                .map_err(|_| io::Error::other("simulator worker panicked"));
            let mut memory = lock(&self.memory);
            memory.stats.active_clients = 0;
            memory.stats.running = false;
            result??;
        }
        Ok(())
    }
}
impl Drop for Simulator {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct Peer {
    stream: TcpStream,
    request: [u8; MAX_ADU],
    used: usize,
    expected: usize,
    response: [u8; MAX_ADU],
    sent: usize,
    response_len: usize,
    activity: Instant,
    frame_started: Option<Instant>,
}
impl Peer {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            request: [0; MAX_ADU],
            used: 0,
            expected: 7,
            response: [0; MAX_ADU],
            sent: 0,
            response_len: 0,
            activity: Instant::now(),
            frame_started: None,
        }
    }
    /// Bounded work per slice. A partial header never blocks another client.
    /// The next ADU begins only after the previous reply has been sent.
    fn tick(&mut self, memory: &Mutex<Memory>, unit: u8, active: &dyn Fn() -> bool) -> bool {
        if !active() {
            return false;
        }
        let now = Instant::now();
        if now.duration_since(self.activity) >= IDLE_TIMEOUT
            || self
                .frame_started
                .is_some_and(|start| now.duration_since(start) >= FRAME_TIMEOUT)
        {
            return false;
        }
        if self.response_len != 0 {
            match self
                .stream
                .write(&self.response[self.sent..self.response_len])
            {
                Ok(0) => return false,
                Ok(n) => {
                    self.sent += n;
                    self.activity = now;
                    if self.sent == self.response_len {
                        self.sent = 0;
                        self.response_len = 0;
                        self.frame_started = None;
                    }
                }
                Err(e) if transient(&e) => (),
                Err(_) => return false,
            }
            return true;
        }
        // Read only one header and one body slice; pipelined bytes remain
        // in the socket until their turn, without any extra receive buffer.
        for _ in 0..2 {
            match self
                .stream
                .read(&mut self.request[self.used..self.expected])
            {
                Ok(0) => return false,
                Ok(n) => {
                    self.frame_started.get_or_insert(now);
                    self.used += n;
                    self.activity = now;
                }
                Err(e) if transient(&e) => return true,
                Err(_) => return false,
            }
            if self.used != self.expected {
                return true;
            }
            if self.expected == 7 {
                let len = usize::from(u16::from_be_bytes([self.request[4], self.request[5]]));
                if self.request[2] != 0
                    || self.request[3] != 0
                    || !(2..=254).contains(&len)
                    || self.request[6] != unit
                {
                    return false;
                }
                self.expected = 6 + len;
                continue;
            }
            let pdu = &self.request[7..self.expected];
            let Some(answer) = execute(memory, pdu, active) else {
                return false;
            };
            self.response[..4].copy_from_slice(&self.request[..4]);
            self.response[4..6].copy_from_slice(&((answer.len() + 1) as u16).to_be_bytes());
            self.response[6] = unit;
            self.response[7..7 + answer.len()].copy_from_slice(&answer);
            self.response_len = 7 + answer.len();
            self.sent = 0;
            self.used = 0;
            self.expected = 7;
            self.frame_started = Some(now);
            break;
        }
        true
    }
}
fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
fn serve(
    listener: TcpListener,
    memory: &Mutex<Memory>,
    stop: &AtomicBool,
    unit: u8,
    active: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut peers: Vec<Peer> = Vec::with_capacity(MAX_CLIENTS);
    while !stop.load(Ordering::Acquire) && active() {
        // Accept a limited batch so connection churn cannot starve clients.
        for _ in 0..MAX_CLIENTS {
            match listener.accept() {
                Ok((stream, from)) => {
                    let mut m = lock(memory);
                    if peers.len() == MAX_CLIENTS
                        || !from.ip().is_loopback()
                        || stream.set_nonblocking(true).is_err()
                        || stream.set_nodelay(true).is_err()
                    {
                        m.stats.rejected_clients = m.stats.rejected_clients.saturating_add(1);
                    } else {
                        peers.push(Peer::new(stream));
                        m.stats.accepted_clients = m.stats.accepted_clients.saturating_add(1);
                        m.stats.active_clients = peers.len();
                    }
                }
                Err(e) if transient(&e) => break,
                Err(e) => return Err(e),
            }
        }
        peers.retain_mut(|p| p.tick(memory, unit, active));
        lock(memory).stats.active_clients = peers.len();
        if !stop.load(Ordering::Acquire) && active() {
            thread::park_timeout(IO_SLICE);
        }
    }
    Ok(())
}

const ILLEGAL_FUNCTION: u8 = 1;
const ILLEGAL_ADDRESS: u8 = 2;
const ILLEGAL_VALUE: u8 = 3;
fn be_word(pdu: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([pdu[at], pdu[at + 1]])
}
fn execute(memory: &Mutex<Memory>, pdu: &[u8], active: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let fc = pdu[0]; // MBAP guarantees one function byte or more.
    let mut m = lock(memory);
    if !active() {
        return None;
    }
    let allow_writes = m.allow_writes;
    m.stats.requests = m.stats.requests.saturating_add(1);
    Some(match function(&mut m, pdu, allow_writes) {
        Ok(answer) => {
            if matches!(fc, 5 | 6 | 15 | 16) {
                m.stats.writes = m.stats.writes.saturating_add(1);
            }
            answer
        }
        Err(exception) => {
            m.stats.exceptions = m.stats.exceptions.saturating_add(1);
            vec![fc | 0x80, exception]
        }
    })
}
fn function(memory: &mut Memory, pdu: &[u8], allow_writes: bool) -> Result<Vec<u8>, u8> {
    let fc = pdu[0];
    let size = memory.coils.len();
    match fc {
        1..=4 => {
            if pdu.len() != 5 {
                return Err(ILLEGAL_VALUE);
            }
            let start = be_word(pdu, 1);
            let count = be_word(pdu, 3);
            let limit = if fc <= 2 { 2000 } else { 125 };
            if !(1..=limit).contains(&count) {
                return Err(ILLEGAL_VALUE);
            }
            let range = table_range(size, start, count).ok_or(ILLEGAL_ADDRESS)?;
            if fc <= 2 {
                let source = if fc == 1 {
                    &memory.coils
                } else {
                    &memory.discrete
                };
                let n = usize::from(count).div_ceil(8);
                let mut answer = vec![0; 2 + n];
                answer[0] = fc;
                answer[1] = n as u8;
                for (i, bit) in source[range].iter().enumerate() {
                    if *bit {
                        answer[2 + i / 8] |= 1 << (i % 8);
                    }
                }
                Ok(answer)
            } else {
                let source = if fc == 3 {
                    &memory.holding
                } else {
                    &memory.input
                };
                let n = usize::from(count) * 2;
                let mut answer = Vec::with_capacity(2 + n);
                answer.extend([fc, n as u8]);
                for word in &source[range] {
                    answer.extend(word.to_be_bytes());
                }
                Ok(answer)
            }
        }
        5 | 6 => {
            if !allow_writes {
                return Err(ILLEGAL_FUNCTION);
            }
            if pdu.len() != 5 {
                return Err(ILLEGAL_VALUE);
            }
            let address = usize::from(be_word(pdu, 1));
            let value = be_word(pdu, 3);
            if fc == 5 && !matches!(value, 0 | 0xFF00) {
                return Err(ILLEGAL_VALUE);
            }
            if address >= size {
                return Err(ILLEGAL_ADDRESS);
            }
            if fc == 5 {
                memory.coils[address] = value != 0;
            } else {
                memory.holding[address] = value;
            }
            Ok(pdu.to_vec())
        }
        15 | 16 => {
            if !allow_writes {
                return Err(ILLEGAL_FUNCTION);
            }
            if pdu.len() < 6 {
                return Err(ILLEGAL_VALUE);
            }
            let start = be_word(pdu, 1);
            let count = be_word(pdu, 3);
            let limit = if fc == 15 { 1968 } else { 123 };
            if !(1..=limit).contains(&count) {
                return Err(ILLEGAL_VALUE);
            }
            let bytes = if fc == 15 {
                usize::from(count).div_ceil(8)
            } else {
                usize::from(count) * 2
            };
            if usize::from(pdu[5]) != bytes || pdu.len() != 6 + bytes {
                return Err(ILLEGAL_VALUE);
            }
            let range = table_range(size, start, count).ok_or(ILLEGAL_ADDRESS)?;
            // Validate coil padding as required by Modbus function 15.
            if fc == 15 && count % 8 != 0 && pdu[pdu.len() - 1] >> (count % 8) != 0 {
                return Err(ILLEGAL_VALUE);
            }
            // All validation finished; one memory lock gives atomic writes.
            if fc == 15 {
                for (i, bit) in memory.coils[range].iter_mut().enumerate() {
                    *bit = pdu[6 + i / 8] & (1 << (i % 8)) != 0;
                }
            } else {
                for (i, word) in memory.holding[range].iter_mut().enumerate() {
                    *word = be_word(pdu, 6 + i * 2);
                }
            }
            Ok(pdu[..5].to_vec())
        }
        _ => Err(ILLEGAL_FUNCTION),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        thread,
        time::{Duration, Instant},
    };

    fn client(s: &Simulator) -> TcpStream {
        let sock = TcpStream::connect_timeout(&s.endpoint(), Duration::from_secs(2)).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        sock.set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        sock
    }
    fn adu(tid: u16, unit: u8, pdu: &[u8]) -> Vec<u8> {
        let mut b = tid.to_be_bytes().to_vec();
        b.extend([0, 0]);
        b.extend(((pdu.len() + 1) as u16).to_be_bytes());
        b.push(unit);
        b.extend_from_slice(pdu);
        b
    }
    fn reply(sock: &mut TcpStream, tid: u16, unit: u8) -> Vec<u8> {
        let mut h = [0; 7];
        sock.read_exact(&mut h).unwrap();
        assert_eq!(&h[..4], &[tid.to_be_bytes()[0], tid.to_be_bytes()[1], 0, 0]);
        assert_eq!(h[6], unit);
        let len = u16::from_be_bytes([h[4], h[5]]) as usize;
        assert!((2..=254).contains(&len));
        let mut pdu = vec![0; len - 1];
        sock.read_exact(&mut pdu).unwrap();
        pdu
    }
    fn exchange(sock: &mut TcpStream, pdu: &[u8]) -> Vec<u8> {
        sock.write_all(&adu(7, 1, pdu)).unwrap();
        reply(sock, 7, 1)
    }
    fn wait_for(mut predicate: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(2);
        while !predicate() {
            assert!(Instant::now() < end, "bounded condition timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn closed(sock: &mut TcpStream) {
        let mut b = [0; 1];
        match sock.read(&mut b) {
            Ok(0) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                ()
            }
            x => panic!("expected closed socket: {x:?}"),
        }
    }
    #[test]
    fn all_four_reads_local_edits_fragmented_mbap_and_read_only_default() {
        let mut s = Simulator::start(SimulatorConfig {
            table_size: 16,
            ..Default::default()
        })
        .unwrap();
        for (t, v) in [
            (Table::Coils, Value::Bit(true)),
            (Table::DiscreteInputs, Value::Bit(true)),
            (Table::HoldingRegisters, Value::Register(0x1234)),
            (Table::InputRegisters, Value::Register(0xABCD)),
        ] {
            s.set_local(t, 0, v).unwrap();
        }
        assert!(s.set_local(Table::Coils, 0, Value::Register(1)).is_err());
        assert!(
            s.set_local(Table::InputRegisters, 16, Value::Register(1))
                .is_err()
        );
        assert!(s.page(Table::Coils, 15, 2).is_err());
        assert_eq!(
            s.page(Table::Coils, 0, 2).unwrap(),
            vec![Value::Bit(true), Value::Bit(false)]
        );
        let mut c = client(&s);
        let a = adu(0x3456, 1, &[1, 0, 0, 0, 9]);
        for b in a {
            c.write_all(&[b]).unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(reply(&mut c, 0x3456, 1), [1, 2, 1, 0]);
        assert_eq!(exchange(&mut c, &[2, 0, 0, 0, 1]), [2, 1, 1]);
        assert_eq!(exchange(&mut c, &[3, 0, 0, 0, 1]), [3, 2, 0x12, 0x34]);
        assert_eq!(exchange(&mut c, &[4, 0, 0, 0, 1]), [4, 2, 0xAB, 0xCD]);
        for pdu in [
            &[5, 0, 0, 0, 0][..],
            &[6, 0, 0, 0, 0],
            &[15, 0, 0, 0, 1, 1, 0],
            &[16, 0, 0, 0, 1, 2, 0, 0],
        ] {
            assert_eq!(exchange(&mut c, pdu), [pdu[0] | 0x80, 1]);
        }
        assert_eq!(exchange(&mut c, &[3, 0, 0, 0, 0]), [0x83, 3]);
        assert_eq!(exchange(&mut c, &[3, 0, 15, 0, 2]), [0x83, 2]);
        assert_eq!(exchange(&mut c, &[17]), [0x91, 1]);
        assert_eq!(s.stats().writes, 0);
        assert_eq!(
            s.page(Table::HoldingRegisters, 0, 1).unwrap(),
            vec![Value::Register(0x1234)]
        );
        s.stop().unwrap();
        closed(&mut c);
        assert!(!s.stats().running);
    }
    #[test]
    fn allowed_writes_exact_echo_and_atomic_validation() {
        let mut s = Simulator::start(SimulatorConfig {
            allow_writes: true,
            table_size: 16,
            ..Default::default()
        })
        .unwrap();
        let mut c = client(&s);
        assert_eq!(exchange(&mut c, &[5, 0, 1, 0xFF, 0]), [5, 0, 1, 0xFF, 0]);
        assert_eq!(
            exchange(&mut c, &[6, 0, 1, 0xCA, 0xFE]),
            [6, 0, 1, 0xCA, 0xFE]
        );
        assert_eq!(exchange(&mut c, &[15, 0, 0, 0, 3, 1, 5]), [15, 0, 0, 0, 3]);
        assert_eq!(
            exchange(&mut c, &[16, 0, 0, 0, 2, 4, 0xAB, 0xCD, 0xDE, 0xAD]),
            [16, 0, 0, 0, 2]
        );
        assert_eq!(exchange(&mut c, &[1, 0, 0, 0, 3]), [1, 1, 5]);
        assert_eq!(
            exchange(&mut c, &[3, 0, 0, 0, 2]),
            [3, 4, 0xAB, 0xCD, 0xDE, 0xAD]
        );
        assert_eq!(exchange(&mut c, &[5, 0, 0, 0x12, 0]), [0x85, 3]);
        assert_eq!(exchange(&mut c, &[16, 0, 0, 0, 2, 2, 0, 0]), [0x90, 3]);
        assert_eq!(
            exchange(&mut c, &[16, 0, 15, 0, 2, 4, 1, 2, 3, 4]),
            [0x90, 2]
        );
        assert_eq!(exchange(&mut c, &[15, 0, 0, 0, 3, 2, 0, 0]), [0x8F, 3]);
        assert_eq!(
            s.page(Table::HoldingRegisters, 0, 2).unwrap(),
            vec![Value::Register(0xABCD), Value::Register(0xDEAD)]
        );
        assert_eq!(
            s.page(Table::HoldingRegisters, 15, 1).unwrap(),
            vec![Value::Register(0)]
        );
        assert_eq!(
            s.page(Table::Coils, 0, 3).unwrap(),
            vec![Value::Bit(true), Value::Bit(false), Value::Bit(true)]
        );
        assert_eq!(s.stats().writes, 4);
        s.stop().unwrap();
    }
    #[test]
    fn malformed_mbap_wrong_unit_no_resync_and_client_cap_stop_restart() {
        assert!(
            Simulator::start(SimulatorConfig {
                bind: "0.0.0.0:0".parse().unwrap(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            Simulator::start(SimulatorConfig {
                unit_id: 0,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            Simulator::start(SimulatorConfig {
                unit_id: 248,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            Simulator::start(SimulatorConfig {
                table_size: 4097,
                ..Default::default()
            })
            .is_err()
        );
        let mut s = Simulator::start(Default::default()).unwrap();
        for bad in [
            [0, 1, 0, 1, 0, 2, 1],
            [0, 1, 0, 0, 0, 1, 1],
            [0, 1, 0, 0, 0, 255, 1],
            [0, 1, 0, 0, 0, 2, 0],
            [0, 1, 0, 0, 0, 2, 2],
        ] {
            let mut c = client(&s);
            let mut bytes = bad.to_vec();
            bytes.extend(adu(9, 1, &[1, 0, 0, 0, 1]));
            c.write_all(&bytes).unwrap();
            closed(&mut c);
        }
        let mut clients: Vec<_> = (0..4).map(|_| client(&s)).collect();
        wait_for(|| s.stats().active_clients == 4);
        let mut fifth = client(&s);
        closed(&mut fifth);
        wait_for(|| s.stats().rejected_clients >= 1);
        let _ = clients[0].write_all(&[0, 1]); // held partial frame must not block others
        for c in &mut clients[1..] {
            assert_eq!(exchange(c, &[3, 0, 0, 0, 1]), [3, 2, 0, 0]);
        }
        let end = Instant::now();
        s.stop().unwrap();
        assert!(end.elapsed() < Duration::from_secs(1));
        for c in &mut clients {
            closed(c);
        }
        assert_eq!(s.stats().active_clients, 0);
        assert!(!s.stats().running);
        let mut restarted = Simulator::start(SimulatorConfig {
            unit_id: 255,
            ..Default::default()
        })
        .unwrap();
        let mut c = client(&restarted);
        c.write_all(&adu(11, 255, &[4, 0, 0, 0, 1])).unwrap();
        assert_eq!(reply(&mut c, 11, 255), [4, 2, 0, 0]);
        restarted.stop().unwrap();
    }
}
