//! Native RTT owns a single probe and never exposes general memory operations.
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, Route, Session},
};
use probe_rs::{
    Permissions,
    config::MemoryRegion,
    probe::{DebugProbeInfo, list::Lister},
    rtt::Rtt,
};
use std::{
    collections::HashSet,
    io::Read,
    path::PathBuf,
    sync::{Arc, LazyLock, OnceLock},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, TransportError>;
const IDLE: Duration = Duration::from_millis(10);
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_FIRMWARE: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProbeId {
    vendor: u16,
    product: u16,
    serial: Option<String>,
    interface: Option<u8>,
    kind: String,
}
impl From<&DebugProbeInfo> for ProbeId {
    fn from(info: &DebugProbeInfo) -> Self {
        Self {
            vendor: info.vendor_id,
            product: info.product_id,
            serial: info.serial_number.clone(),
            interface: info.interface,
            kind: info.probe_type(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProbeChoice {
    pub id: ProbeId,
    pub name: String,
}

/// Ignore indistinguishable entries rather than opening a different unit.
pub fn list_probes() -> Vec<ProbeChoice> {
    let probes = Lister::new().list_all();
    let ids: Vec<_> = probes.iter().map(ProbeId::from).collect();
    probes
        .into_iter()
        .zip(&ids)
        .filter(|(_, id)| ids.iter().filter(|other| *other == *id).count() == 1)
        .map(|(probe, id)| ProbeChoice {
            id: id.clone(),
            name: probe.to_string(),
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Location {
    Address(u64),
    Elf(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Config {
    pub probe: ProbeId,
    pub chip: String,
    pub core: usize,
    pub location: Location,
    pub up: Option<u8>,
    pub additional_up: Vec<u8>,
    pub down: Option<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelInfo {
    pub number: usize,
    pub name: Option<String>,
    pub capacity: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub up: Vec<ChannelInfo>,
    pub down: Vec<ChannelInfo>,
}

static OPEN: LazyLock<parking_lot::Mutex<HashSet<ProbeId>>> = LazyLock::new(Default::default);

struct Claim(ProbeId);
impl Claim {
    fn take(id: &ProbeId) -> Result<Self> {
        if !OPEN.lock().insert(id.clone()) {
            return Err(TransportError::AlreadyOpen);
        }
        Ok(Self(id.clone()))
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        OPEN.lock().remove(&self.0);
    }
}

fn address(location: &Location) -> Result<u64> {
    let addr = match location {
        Location::Address(addr) => *addr,
        Location::Elf(path) => {
            let file = std::fs::File::open(path).map_err(open_error)?;
            let mut data = Vec::new();
            file.take(MAX_FIRMWARE + 1)
                .read_to_end(&mut data)
                .map_err(open_error)?;
            if data.len() as u64 > MAX_FIRMWARE || !data.starts_with(b"\x7fELF") {
                return Err(invalid("expected an ELF file of at most 128 MiB"));
            }
            probe_rs::rtt::find_rtt_control_block_in_raw_file(&data)
                .map_err(open_error)?
                .ok_or_else(|| invalid("ELF has no _SEGGER_RTT symbol"))?
        }
    };
    if addr == 0 || addr % 4 != 0 || addr.checked_add(Rtt::control_block_size() as u64).is_none() {
        return Err(invalid("invalid RTT control block address"));
    }
    Ok(addr)
}

fn invalid(message: &str) -> TransportError {
    TransportError::InvalidConfiguration(message.into())
}
fn open_error(e: impl std::fmt::Display) -> TransportError {
    TransportError::OpenFailed(e.to_string())
}
fn io_error(e: impl std::fmt::Display) -> TransportError {
    TransportError::Operation(e.to_string())
}

pub fn into_session(config: Config) -> (Session, Arc<OnceLock<Catalog>>) {
    let cache = Arc::new(OnceLock::new());
    let worker_cache = Arc::clone(&cache);
    let session = Session::new(
        Capabilities {
            boundary: Boundary::Stream,
            rx: Route::Default,
            tx: Route::Default,
            topics: false,
        },
        move |commands, out| run(&config, &worker_cache, commands, out),
    );
    (session, cache)
}

struct Native<'a> {
    core: probe_rs::Core<'a>,
    rtt: Rtt,
    up: Vec<(usize, Route)>,
    next_up: usize,
    down: Option<usize>,
}

trait ChannelIo {
    fn can_write(&self) -> bool;
    fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)>;
    fn write(&mut self, buf: &[u8]) -> Result<usize>;
}

impl ChannelIo for Native<'_> {
    fn can_write(&self) -> bool {
        self.down.is_some()
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
        // Give each enabled ring one turn before consulting it again.
        for _ in 0..self.up.len().min(4) {
            let (index, route) = &self.up[self.next_up];
            self.next_up = (self.next_up + 1) % self.up.len();
            let n = self.rtt.up_channels()[*index]
                .read(&mut self.core, buf)
                .map_err(io_error)?;
            if n != 0 {
                return Ok((route.clone(), n));
            }
        }
        Ok((Route::Default, 0))
    }
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let i = self.down.ok_or(TransportError::Unsupported)?;
        self.rtt.down_channels()[i]
            .write(&mut self.core, buf)
            .map_err(io_error)
    }
}

fn channel_index(channels: &[ChannelInfo], requested: Option<u8>) -> Result<Option<usize>> {
    requested
        .map(|number| {
            channels
                .iter()
                .position(|c| c.number == usize::from(number))
                .ok_or_else(|| invalid("selected RTT channel is not available"))
        })
        .transpose()
}

fn selected_ups(
    channels: &[ChannelInfo],
    primary: Option<u8>,
    extra: &[u8],
) -> Result<Vec<(usize, Route)>> {
    let mut used = HashSet::new();
    let mut result = Vec::new();
    for (n, route) in primary
        .into_iter()
        .map(|n| (n, Route::Default))
        .chain(extra.iter().copied().map(|n| (n, Route::RttUp(n))))
    {
        if !used.insert(n) {
            return Err(invalid("duplicate RTT Up channel"));
        }
        let index =
            channel_index(channels, Some(n))?.ok_or_else(|| invalid("missing Up channel"))?;
        result.push((index, route));
    }
    Ok(result)
}

fn run(
    config: &Config,
    cache: &OnceLock<Catalog>,
    commands: flume::Receiver<Command>,
    out: Output,
) -> Result<()> {
    if config.up.is_none() && config.additional_up.is_empty() && config.down.is_none() {
        return Err(invalid("at least one RTT channel is required"));
    }
    with_rtt(config, |core, rtt, catalog| {
        let up = selected_ups(&catalog.up, config.up, &config.additional_up)?;
        let down = channel_index(&catalog.down, config.down)?;
        let _ = cache.set(catalog);
        out.opened();
        pump(
            &mut Native {
                core,
                rtt,
                up,
                next_up: 0,
                down,
            },
            commands,
            out,
        )
    })
}

/// Enumerates channel metadata without consuming Up bytes or writing Down data.
pub fn inspect(config: &Config) -> Result<Catalog> {
    with_rtt(config, |_, _, catalog| Ok(catalog))
}

fn with_rtt<T>(
    config: &Config,
    run: impl FnOnce(probe_rs::Core<'_>, Rtt, Catalog) -> Result<T>,
) -> Result<T> {
    if config.chip.trim().is_empty() {
        return Err(invalid("target chip is required"));
    }
    let addr = address(&config.location)?;
    let _owner = Claim::take(&config.probe)?;
    let lister = Lister::new();
    let probes = lister.list_all();
    let mut matches = probes.iter().filter(|p| ProbeId::from(*p) == config.probe);
    let Some(info) = matches.next() else {
        return Err(open_error("selected USB probe is no longer available"));
    };
    if matches.next().is_some() {
        return Err(open_error("selected USB probe identity is ambiguous"));
    }
    let mut session = info
        .open()
        .map_err(open_error)?
        .attach(config.chip.trim(), Permissions::default())
        .map_err(open_error)?;
    let mut core = session.core(config.core).map_err(open_error)?;
    let end = addr + Rtt::control_block_size() as u64;
    if !core.target().memory_map.iter().any(|region| {
        matches!(region, MemoryRegion::Ram(ram) if ram.range.start <= addr && end <= ram.range.end)
    }) {
        return Err(invalid("RTT control block address is outside the target RAM map"));
    }
    let mut rtt = Rtt::attach_at(&mut core, addr).map_err(open_error)?;
    let catalog = Catalog {
        up: rtt
            .up_channels()
            .iter()
            .map(|c| ChannelInfo {
                number: c.number(),
                name: c.name().map(str::to_owned),
                capacity: c.buffer_size(),
            })
            .collect(),
        down: rtt
            .down_channels()
            .iter()
            .map(|c| ChannelInfo {
                number: c.number(),
                name: c.name().map(str::to_owned),
                capacity: c.buffer_size(),
            })
            .collect(),
    };
    run(core, rtt, catalog)
}

fn pump(io: &mut impl ChannelIo, commands: flume::Receiver<Command>, out: Output) -> Result<()> {
    let mut buf = [0; 4096];
    let mut pending: Option<(
        crate::session::RequestId,
        crate::session::SendRequest,
        usize,
        Instant,
    )> = None;
    loop {
        // Never drain an unbounded RX backlog ahead of a write or close.
        if out.is_closing() {
            return Ok(());
        }
        let command = if pending.is_none() {
            commands.recv_timeout(IDLE).map(Some)
        } else {
            Ok(None)
        };
        match command {
            Ok(Some(Command::Close)) | Err(flume::RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(Some(Command::Send(id, request))) => {
                if !io.can_write() {
                    out.sent(id, request, Err(TransportError::Unsupported));
                } else {
                    pending = Some((id, request, 0, Instant::now() + WRITE_TIMEOUT));
                }
            }
            Ok(Some(Command::MqttPublish(id, request, _))) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            #[cfg(feature = "ble-native")]
            Ok(Some(Command::GattWrite(id, request, _))) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            Ok(Some(
                Command::Subscribe(id, _, _)
                | Command::Mqtt5Subscribe(id, _, _)
                | Command::Unsubscribe(id, _)
                | Command::ConfigureSerial(id, _)
                | Command::SetSerialLine(id, _)
                | Command::ReadSerialLines(id),
            )) => {
                out.completed(id, Err(TransportError::Unsupported));
            }
            Ok(None) | Err(flume::RecvTimeoutError::Timeout) => {}
        }
        if let Some((id, request, offset, deadline)) = pending.take() {
            let length = request.payload.len();
            match io.write(&request.payload[offset..]) {
                Ok(n) if offset + n == length => out.sent(id, request, Ok(())),
                Ok(n) if Instant::now() < deadline => {
                    pending = Some((id, request, offset + n, deadline))
                }
                Ok(n) => out.sent(
                    id,
                    request,
                    Err(io_error(format!(
                        "RTT write timed out ({}/{} bytes)",
                        offset + n,
                        length
                    ))),
                ),
                Err(error) => {
                    out.sent(id, request, Err(error.clone()));
                    return Err(error);
                }
            }
        }
        let (route, n) = io.read(&mut buf)?;
        if n > 0 {
            out.rx(route, buf[..n].to_vec(), false);
        } else if pending.is_some() {
            std::thread::sleep(IDLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Event, SendRequest, Transport};
    use janus_core::Direction;

    struct Fake {
        inbound: Option<Vec<u8>>,
        outbound: Arc<parking_lot::Mutex<Vec<u8>>>,
        writable: bool,
    }
    impl ChannelIo for Fake {
        fn can_write(&self) -> bool {
            self.writable
        }
        fn read(&mut self, buf: &mut [u8]) -> Result<(Route, usize)> {
            let packet = self.inbound.take().unwrap_or_default();
            buf[..packet.len()].copy_from_slice(&packet);
            Ok((Route::Default, packet.len()))
        }
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            let n = buf.len().min(2);
            self.outbound.lock().extend_from_slice(&buf[..n]);
            Ok(n)
        }
    }

    fn fake_session(writable: bool) -> (Session, Arc<parking_lot::Mutex<Vec<u8>>>) {
        let outbound = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured = Arc::clone(&outbound);
        let session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                pump(
                    &mut Fake {
                        inbound: Some(vec![0, 255, 13]),
                        outbound: captured.clone(),
                        writable,
                    },
                    commands,
                    out,
                )
            },
        );
        (session, outbound)
    }

    #[test]
    fn simulated_rtt_preserves_binary_and_partially_written_requests_in_order() {
        let (mut session, bytes) = fake_session(true);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let Event::Data { packet, .. } = next() else {
            panic!("expected incoming RTT bytes")
        };
        assert_eq!(packet.direction, Direction::Rx);
        assert_eq!(packet.payload.as_ref(), &[0, 255, 13]);
        let sent = [
            session
                .send(SendRequest::bytes(vec![1, 2, 3, 4, 5]))
                .unwrap(),
            session.send(SendRequest::bytes(vec![6, 7, 8])).unwrap(),
        ];
        for id in sent {
            assert!(
                matches!(next(), Event::Data { request_id: Some(request), .. } if request == id)
            );
        }
        assert_eq!(*bytes.lock(), [1, 2, 3, 4, 5, 6, 7, 8]);
        session.close().unwrap();
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
    }

    #[test]
    fn read_only_native_session_rejects_tx_without_writing() {
        let (mut session, bytes) = fake_session(false);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let id = session.send(SendRequest::bytes(vec![1])).unwrap();
        loop {
            if let Event::SendFailed { request_id, error } = next() {
                assert_eq!(request_id, id);
                assert_eq!(error, TransportError::Unsupported);
                break;
            }
        }
        assert!(bytes.lock().is_empty());
    }

    #[test]
    fn sparse_channel_ids_are_not_array_indices() {
        let channels = [
            ChannelInfo {
                number: 2,
                name: None,
                capacity: 32,
            },
            ChannelInfo {
                number: 4,
                name: None,
                capacity: 32,
            },
        ];
        assert_eq!(channel_index(&channels, Some(4)).unwrap(), Some(1));
        assert!(channel_index(&channels, Some(0)).is_err());
        assert_eq!(channel_index(&channels, None).unwrap(), None);
        assert_eq!(
            selected_ups(&channels, Some(4), &[2]).unwrap(),
            [(1, Route::Default), (0, Route::RttUp(2))]
        );
        assert!(selected_ups(&channels, Some(4), &[4]).is_err());
    }

    #[test]
    fn explicit_address_requires_alignment_and_header_space() {
        assert_eq!(address(&Location::Address(0x20000000)).unwrap(), 0x20000000);
        for addr in [0, 1, u64::MAX - 3] {
            assert!(address(&Location::Address(addr)).is_err());
        }
    }
}
