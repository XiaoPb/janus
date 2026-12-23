//! Append-only, protocol-independent capture. All integers are little endian.
//! Header: magic(8), transport(1), session and epoch(8 each), UTC ms(8).
//! Each entry: kind(1), body length(4), body, CRC32(4) over kind/length/body.
//! Data body: ordinal, source sequence, elapsed us (u64 each), direction,
//! boundary, retain, QoS, route tag, route data, then raw payload.
//! Route data: none, Up u8, two u128 GATT UUIDs, u16 length + UTF-8 topic,
//! or UDP peer: family byte (4/6), IP octets, u16 port; v6 adds u32 flowinfo and scope ID.
//! Footer: count(u64), status(u8), first missing flag(u8), sequence(u64),
//! SHA256(32) of the header and all complete framed data entries.
//! A valid footer is a completion claim only at the final .jcap path.
use crate::{Boundary, Direction, Route, SessionKey, TransportType};
use janus_transports::mqtt::MqttQos;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAGIC: &[u8; 8] = b"JANUSCP2";
const HEADER_LEN: u64 = 33;
pub const MAX_PAYLOAD: usize = 1024 * 1024;
const MAX_TOPIC: usize = 65_535;
const MAX_BODY: usize = MAX_PAYLOAD + MAX_TOPIC + 64;
const MAX_CHECKPOINTS: usize = 65_536;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const DATA: u8 = 1;
const FOOTER: u8 = 2;
const FOOTER_LEN: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub transport: TransportType,
    pub session: SessionKey,
    pub started_unix_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub ordinal: u64,
    pub source_sequence: u64,
    pub elapsed_us: u64,
    pub direction: Direction,
    pub boundary: Boundary,
    pub route: Route,
    pub retain: bool,
    pub mqtt_qos: Option<MqttQos>,
    pub bytes: Arc<[u8]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortReason {
    QueueOverflow,
    SourceGap,
    IoFailure,
    Limit,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryReason {
    Unfinished,
    Truncated,
    Corrupt,
    TrailingBytes,
    Unpublished,
    Aborted {
        reason: AbortReason,
        first_missing: Option<u64>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Complete,
    RecoveredPrefix(RecoveryReason),
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "capture indexing cancelled")
}
fn transport_code(t: TransportType) -> io::Result<u8> {
    Ok(match t {
        TransportType::Serial => 1,
        TransportType::BleNative => 2,
        TransportType::BleAt => 3,
        TransportType::Tcp => 4,
        TransportType::Rtt => 5,
        TransportType::Mqtt => 6,
        TransportType::Udp => 7,
        TransportType::CsvReplay => {
            return Err(invalid("offline replay is not a transport capture"));
        }
    })
}
fn header_bytes(h: &Header) -> io::Result<Vec<u8>> {
    let mut b = MAGIC.to_vec();
    b.push(transport_code(h.transport)?);
    b.extend(h.session.session_id.to_le_bytes());
    b.extend(h.session.epoch.to_le_bytes());
    b.extend(h.started_unix_ms.to_le_bytes());
    Ok(b)
}
fn u64at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn decode_header(b: &[u8; HEADER_LEN as usize]) -> io::Result<Header> {
    if &b[..8] != MAGIC {
        return Err(invalid("unknown capture magic/version"));
    }
    let transport = match b[8] {
        1 => TransportType::Serial,
        2 => TransportType::BleNative,
        3 => TransportType::BleAt,
        4 => TransportType::Tcp,
        5 => TransportType::Rtt,
        6 => TransportType::Mqtt,
        7 => TransportType::Udp,
        _ => return Err(invalid("unknown capture transport")),
    };
    Ok(Header {
        transport,
        session: SessionKey {
            session_id: u64at(b, 9),
            epoch: u64at(b, 17),
        },
        started_unix_ms: u64at(b, 25),
    })
}
fn validate_udp_metadata(
    boundary: Boundary,
    route: &Route,
    retain: bool,
    qos: Option<MqttQos>,
) -> io::Result<()> {
    let datagram = boundary == Boundary::Datagram;
    let peer = matches!(route, Route::UdpPeer(_));
    if datagram != peer || (datagram && (retain || qos.is_some())) {
        return Err(invalid("invalid UDP capture metadata"));
    }
    Ok(())
}

fn validate_transport(t: TransportType, r: &Record) -> io::Result<()> {
    // Preserve historical v2 flexibility for all old transport/route
    // combinations. The new UDP tags, however, always belong together.
    if (t == TransportType::Udp) != (r.boundary == Boundary::Datagram) {
        return Err(invalid("UDP capture transport/record mismatch"));
    }
    Ok(())
}

fn encode_record(r: &Record) -> io::Result<Vec<u8>> {
    validate_udp_metadata(r.boundary, &r.route, r.retain, r.mqtt_qos)?;
    if r.bytes.len() > MAX_PAYLOAD {
        return Err(invalid("capture payload exceeds 1 MiB"));
    }
    let mut b = Vec::with_capacity(32 + r.bytes.len());
    b.extend(r.ordinal.to_le_bytes());
    b.extend(r.source_sequence.to_le_bytes());
    b.extend(r.elapsed_us.to_le_bytes());
    b.push(match r.direction {
        Direction::Rx => 0,
        Direction::Tx => 1,
    });
    b.push(match r.boundary {
        Boundary::Stream => 0,
        Boundary::Notification => 1,
        Boundary::Message => 2,
        Boundary::Datagram => 3,
    });
    b.push(u8::from(r.retain));
    b.push(match r.mqtt_qos {
        None => 0,
        Some(MqttQos::AtMostOnce) => 1,
        Some(MqttQos::AtLeastOnce) => 2,
        Some(MqttQos::ExactlyOnce) => 3,
    });
    match &r.route {
        Route::Default => b.push(0),
        Route::RttUp(ch) => b.extend([1, *ch]),
        Route::Gatt {
            service,
            characteristic,
        } => {
            b.push(2);
            b.extend(service.to_le_bytes());
            b.extend(characteristic.to_le_bytes());
        }
        Route::Topic(topic) => {
            if topic.is_empty() || topic.len() > MAX_TOPIC || topic.contains('\0') {
                return Err(invalid("invalid capture topic"));
            }
            b.push(3);
            b.extend((topic.len() as u16).to_le_bytes());
            b.extend(topic.as_bytes());
        }
        Route::UdpPeer(peer) => {
            b.push(4);
            match peer {
                SocketAddr::V4(addr) => {
                    b.push(4);
                    b.extend(addr.ip().octets());
                    b.extend(addr.port().to_le_bytes());
                }
                SocketAddr::V6(addr) => {
                    b.push(6);
                    b.extend(addr.ip().octets());
                    b.extend(addr.port().to_le_bytes());
                    b.extend(addr.flowinfo().to_le_bytes());
                    b.extend(addr.scope_id().to_le_bytes());
                }
            }
        }
    }
    b.extend(r.bytes.as_ref());
    Ok(b)
}
fn decode_record(b: &[u8]) -> io::Result<Record> {
    if b.len() < 29 {
        return Err(invalid("short capture record"));
    }
    let direction = match b[24] {
        0 => Direction::Rx,
        1 => Direction::Tx,
        _ => return Err(invalid("invalid direction")),
    };
    let boundary = match b[25] {
        0 => Boundary::Stream,
        1 => Boundary::Notification,
        2 => Boundary::Message,
        3 => Boundary::Datagram,
        _ => return Err(invalid("invalid boundary")),
    };
    let retain = match b[26] {
        0 => false,
        1 => true,
        _ => return Err(invalid("invalid retain")),
    };
    let mqtt_qos = match b[27] {
        0 => None,
        1 => Some(MqttQos::AtMostOnce),
        2 => Some(MqttQos::AtLeastOnce),
        3 => Some(MqttQos::ExactlyOnce),
        _ => return Err(invalid("invalid QoS")),
    };
    let (route, at) = match b[28] {
        0 => (Route::Default, 29),
        1 if b.len() >= 30 => (Route::RttUp(b[29]), 30),
        2 if b.len() >= 61 => (
            Route::Gatt {
                service: u128::from_le_bytes(b[29..45].try_into().unwrap()),
                characteristic: u128::from_le_bytes(b[45..61].try_into().unwrap()),
            },
            61,
        ),
        3 if b.len() >= 31 => {
            let n = u16::from_le_bytes(b[29..31].try_into().unwrap()) as usize;
            let text =
                std::str::from_utf8(b.get(31..31 + n).ok_or_else(|| invalid("short topic"))?)
                    .map_err(|_| invalid("invalid topic UTF8"))?;
            if text.is_empty() || text.contains('\0') {
                return Err(invalid("invalid topic"));
            }
            (Route::Topic(text.to_owned()), 31 + n)
        }
        4 => match b.get(29) {
            Some(4) if b.len() >= 36 => {
                let ip = Ipv4Addr::from(<[u8; 4]>::try_from(&b[30..34]).unwrap());
                let port = u16::from_le_bytes(b[34..36].try_into().unwrap());
                (Route::UdpPeer(SocketAddrV4::new(ip, port).into()), 36)
            }
            Some(6) if b.len() >= 56 => {
                let ip = Ipv6Addr::from(<[u8; 16]>::try_from(&b[30..46]).unwrap());
                let port = u16::from_le_bytes(b[46..48].try_into().unwrap());
                let flowinfo = u32::from_le_bytes(b[48..52].try_into().unwrap());
                let scope_id = u32::from_le_bytes(b[52..56].try_into().unwrap());
                (
                    Route::UdpPeer(SocketAddrV6::new(ip, port, flowinfo, scope_id).into()),
                    56,
                )
            }
            _ => return Err(invalid("invalid UDP peer address family/length")),
        },
        _ => return Err(invalid("invalid route")),
    };
    validate_udp_metadata(boundary, &route, retain, mqtt_qos)?;
    if b.len() - at > MAX_PAYLOAD {
        return Err(invalid("capture payload exceeds 1 MiB"));
    }
    Ok(Record {
        ordinal: u64at(b, 0),
        source_sequence: u64at(b, 8),
        elapsed_us: u64at(b, 16),
        direction,
        boundary,
        route,
        retain,
        mqtt_qos,
        bytes: Arc::from(&b[at..]),
    })
}
fn abort_code(r: AbortReason) -> u8 {
    match r {
        AbortReason::QueueOverflow => 1,
        AbortReason::SourceGap => 2,
        AbortReason::IoFailure => 3,
        AbortReason::Limit => 4,
        AbortReason::Cancelled => 5,
    }
}
fn abort_reason(x: u8) -> Option<AbortReason> {
    Some(match x {
        1 => AbortReason::QueueOverflow,
        2 => AbortReason::SourceGap,
        3 => AbortReason::IoFailure,
        4 => AbortReason::Limit,
        5 => AbortReason::Cancelled,
        _ => return None,
    })
}
fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(9 + body.len());
    b.push(kind);
    b.extend((body.len() as u32).to_le_bytes());
    b.extend(body);
    b.extend(crc32fast::hash(&b).to_le_bytes());
    b
}
fn read_frame(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut pre = [0; 5];
    match r.read(&mut pre[..1])? {
        0 => return Ok(None),
        1 => {}
        _ => unreachable!(),
    }
    r.read_exact(&mut pre[1..])?;
    let n = u32::from_le_bytes(pre[1..].try_into().unwrap()) as usize;
    if !matches!(pre[0], DATA | FOOTER) || n > MAX_BODY || (pre[0] == FOOTER && n != FOOTER_LEN) {
        return Err(invalid("invalid capture frame length/type"));
    }
    let mut b = vec![0; 5 + n + 4];
    b[..5].copy_from_slice(&pre);
    r.read_exact(&mut b[5..])?;
    let supplied = u32::from_le_bytes(b[5 + n..].try_into().unwrap());
    if crc32fast::hash(&b[..5 + n]) != supplied {
        return Err(invalid("capture CRC mismatch"));
    }
    Ok(Some((pre[0], b)))
}
fn body(frame: &[u8]) -> &[u8] {
    &frame[5..frame.len() - 4]
}

fn path_kind(p: &Path) -> io::Result<bool> {
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("invalid capture filename"))?;
    if name.contains(':') || name.chars().any(char::is_control) || name.ends_with([' ', '.']) {
        return Err(invalid("invalid capture filename"));
    }
    if name.to_ascii_lowercase().ends_with(".jcap.partial") {
        Ok(true)
    } else if name.to_ascii_lowercase().ends_with(".jcap") {
        Ok(false)
    } else {
        Err(invalid("select .jcap or .jcap.partial"))
    }
}
fn safe_entry(p: &Path) -> io::Result<Metadata> {
    let meta = fs::symlink_metadata(p)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(invalid("capture must be a regular file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("capture reparse point"));
        }
    }
    Ok(meta)
}
// Identity for publication/cleanup; link count changes ctime on POSIX and
// last-write timestamps can settle on Windows when the writer closes.
fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    if !a.is_file() || !b.is_file() || b.file_type().is_symlink() || a.len() != b.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        b.file_attributes() & 0x400 == 0 && a.creation_time() == b.creation_time()
    }
    #[cfg(not(any(unix, windows)))]
    {
        a.created().ok() == b.created().ok()
    }
}
fn owned_path(path: &Path, identity: &Metadata) -> io::Result<()> {
    if !same_identity(identity, &safe_entry(path)?) {
        return Err(invalid(
            "capture temporary changed; not publishing or removing it",
        ));
    }
    Ok(())
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.dev() != b.dev()
            || a.ino() != b.ino()
            || a.ctime() != b.ctime()
            || a.ctime_nsec() != b.ctime_nsec()
        {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if a.creation_time() != b.creation_time() || a.last_write_time() != b.last_write_time() {
            return false;
        }
    }
    true
}
pub struct Writer {
    transport: TransportType,
    out: BufWriter<File>,
    final_path: PathBuf,
    partial_path: PathBuf,
    _guard: Vec<File>,
    hash: Sha256,
    count: u64,
    last_sequence: Option<u64>,
    elapsed: u64,
    size: u64,
    failed: bool,
    torn: bool,
}
impl Writer {
    pub fn create(final_path: &Path, header: Header) -> io::Result<Self> {
        if path_kind(final_path)? {
            return Err(invalid("writer requires final .jcap path"));
        }
        let parent = final_path
            .parent()
            .ok_or_else(|| invalid("capture parent missing"))?;
        let guard = crate::protocol_csv::naming::checked_directory(parent)?;
        match fs::symlink_metadata(final_path) {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut name = final_path.as_os_str().to_owned();
        name.push(".partial");
        let partial_path = PathBuf::from(name);
        let bytes = header_bytes(&header)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1);
        }
        let mut out = BufWriter::new(options.open(&partial_path)?);
        out.write_all(&bytes)?;
        let mut hash = Sha256::new();
        hash.update(bytes);
        Ok(Self {
            transport: header.transport,
            out,
            final_path: final_path.to_owned(),
            partial_path,
            _guard: guard,
            hash,
            count: 0,
            last_sequence: None,
            elapsed: 0,
            size: HEADER_LEN,
            failed: false,
            torn: false,
        })
    }
    pub fn append(&mut self, r: &Record) -> io::Result<()> {
        if self.failed {
            return Err(invalid("capture writer failed"));
        }
        let result = (|| {
            if r.ordinal != self.count
                || r.elapsed_us < self.elapsed
                || self.last_sequence.is_some_and(|x| r.source_sequence <= x)
            {
                return Err(invalid("nonmonotonic capture record"));
            }
            validate_transport(self.transport, r)?;
            let b = frame(DATA, &encode_record(r)?);
            if self.size + b.len() as u64 + FOOTER_LEN as u64 + 9 > MAX_FILE_BYTES {
                return Err(invalid("capture file limit"));
            }
            if let Err(e) = self.out.write_all(&b) {
                self.torn = true;
                return Err(e);
            }
            self.hash.update(&b);
            self.size += b.len() as u64;
            self.count += 1;
            self.last_sequence = Some(r.source_sequence);
            self.elapsed = r.elapsed_us;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn footer(&mut self, code: u8, missing: Option<u64>) -> io::Result<()> {
        let mut b = Vec::with_capacity(FOOTER_LEN);
        b.extend(self.count.to_le_bytes());
        b.push(code);
        b.push(u8::from(missing.is_some()));
        b.extend(missing.unwrap_or(0).to_le_bytes());
        b.extend(self.hash.clone().finalize());
        self.out.write_all(&frame(FOOTER, &b))?;
        self.out.flush()?;
        self.out.get_ref().sync_all()
    }
    pub fn finish(mut self) -> io::Result<PathBuf> {
        if self.failed {
            return Err(invalid("failed capture cannot complete"));
        }
        self.footer(0, None)?;
        let identity = self.out.get_ref().metadata()?;
        drop(self.out);
        // Recheck ancestry (the Windows directory handles remain held).
        let _guard = crate::protocol_csv::naming::checked_directory(
            self.final_path
                .parent()
                .ok_or_else(|| invalid("capture parent missing"))?,
        )?;
        owned_path(&self.partial_path, &identity)?;
        // New-only publication; unsupported filesystems leave a recoverable partial.
        fs::hard_link(&self.partial_path, &self.final_path)?;
        owned_path(&self.final_path, &identity)?;
        owned_path(&self.partial_path, &identity)?;
        fs::remove_file(&self.partial_path).map_err(|e| {
            io::Error::other(format!(
                "capture published but temporary cleanup failed: {e}"
            ))
        })?;
        Ok(self.final_path)
    }
    pub fn abort(mut self, first_missing: Option<u64>, reason: AbortReason) -> io::Result<PathBuf> {
        if self.torn {
            self.out.flush()?;
            self.out.get_ref().sync_all()?;
        } else {
            self.footer(abort_code(reason), first_missing)?;
        }
        let identity = self.out.get_ref().metadata()?;
        drop(self.out);
        let _guard = crate::protocol_csv::naming::checked_directory(
            self.partial_path
                .parent()
                .ok_or_else(|| invalid("capture parent missing"))?,
        )?;
        owned_path(&self.partial_path, &identity)?;
        Ok(self.partial_path)
    }
}
#[derive(Clone, Copy)]
struct Checkpoint {
    ordinal: u64,
    offset: u64,
    elapsed: u64,
}
pub struct Reader {
    file: BufReader<File>,
    path: PathBuf,
    original: Metadata,
    _guard: Vec<File>,
    header: Header,
    status: Status,
    checkpoints: Vec<Checkpoint>,
    count: u64,
    position: u64,
    duration: u64,
    #[cfg(test)]
    decoded_records: u64,
}
fn footer_status(b: &[u8], count: u64, hash: &Sha256, partial: bool) -> io::Result<Status> {
    if b.len() != FOOTER_LEN || u64at(b, 0) != count || b[18..] != hash.clone().finalize()[..] {
        return Err(invalid("capture footer mismatch"));
    }
    let missing = match b[9] {
        0 if u64at(b, 10) == 0 => None,
        1 => Some(u64at(b, 10)),
        _ => return Err(invalid("bad footer gap flag")),
    };
    if b[8] == 0 {
        if missing.is_some() {
            return Err(invalid("complete footer claims a gap"));
        }
        return Ok(if partial {
            Status::RecoveredPrefix(RecoveryReason::Unpublished)
        } else {
            Status::Complete
        });
    }
    let reason = abort_reason(b[8]).ok_or_else(|| invalid("bad footer status"))?;
    Ok(Status::RecoveredPrefix(RecoveryReason::Aborted {
        reason,
        first_missing: missing,
    }))
}
impl Reader {
    pub fn open(path: &Path, cancel: &AtomicBool) -> io::Result<Self> {
        Self::open_with_progress(path, cancel, |_, _| {})
    }
    pub fn open_with_progress(
        path: &Path,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64, u64),
    ) -> io::Result<Self> {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let partial = path_kind(path)?;
        let guard = crate::protocol_csv::naming::checked_directory(
            path.parent()
                .ok_or_else(|| invalid("capture parent missing"))?,
        )?;
        let before = safe_entry(path)?;
        if before.len() > MAX_FILE_BYTES {
            return Err(invalid("capture exceeds file limit"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1).custom_flags(0x0020_0000);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(0x20000 | 0x800); // O_NOFOLLOW | O_NONBLOCK
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(0x100 | 0x4);
        }
        let file = options.open(path)?;
        let original = file.metadata()?;
        if !original.is_file() || !same_file(&before, &original) {
            return Err(invalid("capture source changed"));
        }
        let mut file = BufReader::new(file);
        let mut hb = [0; HEADER_LEN as usize];
        file.read_exact(&mut hb)?;
        let header = decode_header(&hb)?;
        let mut hash = Sha256::new();
        hash.update(hb);
        let mut count = 0u64;
        let mut duration = 0;
        let mut seq = None;
        let mut checkpoints = Vec::new();
        let mut stride = 512u64;
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let offset = file.stream_position()?;
            let (kind, b) = match read_frame(&mut file) {
                Ok(Some(v)) => v,
                Ok(None) => break Status::RecoveredPrefix(RecoveryReason::Unfinished),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    break Status::RecoveredPrefix(RecoveryReason::Truncated);
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    break Status::RecoveredPrefix(RecoveryReason::Corrupt);
                }
                Err(e) => return Err(e),
            };
            if kind == FOOTER {
                let s = footer_status(body(&b), count, &hash, partial)
                    .unwrap_or(Status::RecoveredPrefix(RecoveryReason::Corrupt));
                let mut trailing = [0];
                break if file.read(&mut trailing)? != 0 {
                    Status::RecoveredPrefix(RecoveryReason::TrailingBytes)
                } else {
                    s
                };
            }
            let r = match decode_record(body(&b)) {
                Ok(r)
                    if r.ordinal == count
                        && r.elapsed_us >= duration
                        && seq.is_none_or(|x| r.source_sequence > x)
                        && validate_transport(header.transport, &r).is_ok() =>
                {
                    r
                }
                _ => break Status::RecoveredPrefix(RecoveryReason::Corrupt),
            };
            if count % stride == 0 {
                if checkpoints.len() == MAX_CHECKPOINTS {
                    stride *= 2;
                    checkpoints.retain(|c: &Checkpoint| c.ordinal % stride == 0);
                }
                if count % stride == 0 {
                    checkpoints.push(Checkpoint {
                        ordinal: count,
                        offset,
                        elapsed: r.elapsed_us,
                    });
                }
            }
            duration = r.elapsed_us;
            seq = Some(r.source_sequence);
            count += 1;
            hash.update(&b);
            if count % 512 == 0 {
                progress(file.stream_position()?, original.len());
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        #[cfg(not(windows))]
        crate::protocol_csv::naming::checked_directory(
            path.parent()
                .ok_or_else(|| invalid("capture parent missing"))?,
        )?;
        if !same_file(&file.get_ref().metadata()?, &original)
            || !same_file(&safe_entry(path)?, &original)
        {
            return Err(invalid("capture source changed"));
        }
        progress(original.len(), original.len());
        file.seek(SeekFrom::Start(HEADER_LEN))?;
        Ok(Self {
            file,
            path: path.to_owned(),
            original,
            _guard: guard,
            header,
            status,
            checkpoints,
            count,
            position: 0,
            duration,
            #[cfg(test)]
            decoded_records: 0,
        })
    }
    fn verify_source(&self) -> io::Result<()> {
        #[cfg(not(windows))]
        crate::protocol_csv::naming::checked_directory(
            self.path
                .parent()
                .ok_or_else(|| invalid("capture parent missing"))?,
        )?;
        if !same_file(&self.file.get_ref().metadata()?, &self.original)
            || !same_file(&safe_entry(&self.path)?, &self.original)
        {
            return Err(invalid("capture source changed"));
        }
        Ok(())
    }
    pub fn header(&self) -> &Header {
        &self.header
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn count(&self) -> u64 {
        self.count
    }
    pub fn position(&self) -> u64 {
        self.position
    }
    pub fn duration_us(&self) -> u64 {
        self.duration
    }
    pub fn source_path(&self) -> &Path {
        &self.path
    }
    pub fn next_record(&mut self) -> io::Result<Option<Record>> {
        self.transaction(|this| this.next_unchecked())
    }
    fn transaction<T>(&mut self, action: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        self.verify_source()?;
        let offset = self.file.stream_position()?;
        let position = self.position;
        let result = action(self).and_then(|v| {
            self.verify_source()?;
            Ok(v)
        });
        if result.is_err() {
            self.file.seek(SeekFrom::Start(offset))?;
            self.position = position;
        }
        result
    }
    fn next_unchecked(&mut self) -> io::Result<Option<Record>> {
        if self.position == self.count {
            return Ok(None);
        }
        let (kind, b) =
            read_frame(&mut self.file)?.ok_or_else(|| invalid("capture source truncated"))?;
        if kind != DATA {
            return Err(invalid("capture source changed"));
        }
        let r = decode_record(body(&b))?;
        validate_transport(self.header.transport, &r)?;
        if r.ordinal != self.position {
            return Err(invalid("capture source changed"));
        }
        self.position += 1;
        #[cfg(test)]
        {
            self.decoded_records += 1;
        }
        Ok(Some(r))
    }
    fn jump(&mut self, c: Checkpoint) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(c.offset))?;
        self.position = c.ordinal;
        Ok(())
    }
    pub fn seek_record(&mut self, target: u64) -> io::Result<()> {
        self.seek_record_with_cancel(target, &AtomicBool::new(false))
    }

    /// Keep a sequential cursor whenever it is at least as close as the sparse
    /// checkpoint. Every record is bounded, and cancellation rolls back the cursor.
    pub fn seek_record_with_cancel(&mut self, target: u64, cancel: &AtomicBool) -> io::Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        if target > self.count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if target == self.position {
            return self.verify_source();
        }
        let c = self
            .checkpoints
            .iter()
            .rev()
            .find(|x| x.ordinal <= target)
            .copied()
            .unwrap_or(Checkpoint {
                ordinal: 0,
                offset: HEADER_LEN,
                elapsed: 0,
            });
        self.transaction(|this| {
            if this.position > target || this.position < c.ordinal {
                this.jump(c)?;
            }
            while this.position < target {
                if cancel.load(Ordering::Relaxed) {
                    return Err(cancelled());
                }
                this.next_unchecked()?
                    .ok_or_else(|| invalid("missing indexed record"))?;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            Ok(())
        })
    }
    pub fn seek_time(&mut self, elapsed_us: u64) -> io::Result<()> {
        self.seek_time_with_cancel(elapsed_us, &AtomicBool::new(false))
    }

    /// Strictly less than the requested time preserves the first duplicate
    /// timestamp, even when several index checkpoints share that timestamp.
    pub fn seek_time_with_cancel(
        &mut self,
        elapsed_us: u64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let c = self
            .checkpoints
            .iter()
            .rev()
            .find(|x| x.elapsed < elapsed_us)
            .copied()
            .unwrap_or(Checkpoint {
                ordinal: 0,
                offset: HEADER_LEN,
                elapsed: 0,
            });
        self.transaction(|this| {
            this.jump(c)?;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(cancelled());
                }
                let offset = this.file.stream_position()?;
                match this.next_unchecked()? {
                    Some(r) if r.elapsed_us >= elapsed_us => {
                        this.position -= 1;
                        this.file.seek(SeekFrom::Start(offset))?;
                        if cancel.load(Ordering::Relaxed) {
                            return Err(cancelled());
                        }
                        return Ok(());
                    }
                    Some(_) => {}
                    None => {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(cancelled());
                        }
                        return Ok(());
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "janus-capture-v2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&d).unwrap();
        d
    }
    fn header() -> Header {
        Header {
            transport: TransportType::Mqtt,
            session: SessionKey {
                session_id: 3,
                epoch: 5,
            },
            started_unix_ms: 123,
        }
    }
    fn record(n: u64) -> Record {
        Record {
            ordinal: n,
            source_sequence: 10 + n,
            elapsed_us: n * 100,
            direction: Direction::Rx,
            boundary: Boundary::Message,
            route: Route::Topic("中文/data".into()),
            retain: true,
            mqtt_qos: Some(MqttQos::ExactlyOnce),
            bytes: Arc::from([0, 0xff]),
        }
    }
    fn udp_record(n: u64, peer: std::net::SocketAddr, bytes: &[u8]) -> Record {
        Record {
            ordinal: n,
            source_sequence: 10 + n,
            elapsed_us: n * 100,
            direction: if n == 0 { Direction::Rx } else { Direction::Tx },
            boundary: Boundary::Datagram,
            route: Route::UdpPeer(peer),
            retain: false,
            mqtt_qos: None,
            bytes: Arc::from(bytes),
        }
    }

    #[test]
    fn udp_wire_tags_roundtrip_ipv4_ipv6_scope_and_empty_datagram() {
        use std::net::{Ipv6Addr, SocketAddrV6};
        let d = dir();
        let path = d.join("udp.jcap");
        let mut h = header();
        h.transport = TransportType::Udp;
        let v4 = udp_record(0, "127.0.0.1:24680".parse().unwrap(), &[0, 255]);
        let v6 = udp_record(
            1,
            SocketAddrV6::new(
                "fe80::1234".parse::<Ipv6Addr>().unwrap(),
                24681,
                0x12345,
                17,
            )
            .into(),
            &[],
        );
        assert_eq!(header_bytes(&h).unwrap()[8], 7);
        let a = encode_record(&v4).unwrap();
        assert_eq!(&a[24..], &[0, 3, 0, 0, 4, 4, 127, 0, 0, 1, 104, 96, 0, 255]);
        let b = encode_record(&v6).unwrap();
        assert_eq!(&b[24..30], &[1, 3, 0, 0, 4, 6]);
        assert_eq!(
            &b[30..46],
            &"fe80::1234".parse::<Ipv6Addr>().unwrap().octets()
        );
        assert_eq!(&b[46..48], &24681u16.to_le_bytes());
        assert_eq!(&b[48..52], &0x12345u32.to_le_bytes());
        assert_eq!(&b[52..56], &17u32.to_le_bytes());
        assert_eq!(b.len(), 56);
        assert_eq!(decode_record(&a).unwrap(), v4);
        assert_eq!(decode_record(&b).unwrap(), v6);

        let mut w = Writer::create(&path, h.clone()).unwrap();
        w.append(&v4).unwrap();
        w.append(&v6).unwrap();
        w.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let mut r = Reader::open(&path, &cancel).unwrap();
        assert_eq!(r.header(), &h);
        assert_eq!(r.status(), Status::Complete);
        assert_eq!(r.next_record().unwrap(), Some(v4));
        assert_eq!(r.next_record().unwrap(), Some(v6));
        assert_eq!(r.next_record().unwrap(), None);
        drop(r);
        fs::remove_file(path).unwrap();
        fs::remove_dir(d).unwrap();
    }

    #[test]
    fn udp_rejects_unknown_and_truncated_peer_or_fabricated_metadata() {
        let r = udp_record(0, "[::1]:12345".parse().unwrap(), &[]);
        let bytes = encode_record(&r).unwrap();
        for len in 29..bytes.len() {
            assert!(
                decode_record(&bytes[..len]).is_err(),
                "short UDP route: {len}"
            );
        }
        for (offset, value) in [(25, 255), (28, 255), (29, 5), (25, 0), (26, 1), (27, 1)] {
            let mut bad = bytes.clone();
            bad[offset] = value;
            assert!(decode_record(&bad).is_err(), "bad field {offset}");
        }
        let mut invalid = r.clone();
        invalid.retain = true;
        assert!(encode_record(&invalid).is_err());
        invalid = r.clone();
        invalid.boundary = Boundary::Stream;
        assert!(encode_record(&invalid).is_err());
        invalid = r.clone();
        invalid.mqtt_qos = Some(MqttQos::AtMostOnce);
        assert!(encode_record(&invalid).is_err());
        invalid = r;
        invalid.route = Route::Default;
        assert!(encode_record(&invalid).is_err());
    }

    #[test]
    fn udp_unknown_family_with_valid_crc_is_corrupt_and_header_mismatch_fails() {
        let d = dir();
        let p = d.join("corrupt.jcap");
        let cancel = AtomicBool::new(false);
        let mut h = header();
        h.transport = TransportType::Udp;
        let one = udp_record(0, "127.0.0.1:12345".parse().unwrap(), &[0, 255]);
        let two = udp_record(1, "[::1]:12345".parse().unwrap(), &[]);
        let mut bytes = header_bytes(&h).unwrap();
        bytes.extend(frame(DATA, &encode_record(&one).unwrap()));
        let mut malformed = encode_record(&two).unwrap();
        malformed[29] = 99;
        bytes.extend(frame(DATA, &malformed));
        fs::write(&p, &bytes).unwrap();
        let mut reader = Reader::open(&p, &cancel).unwrap();
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Corrupt)
        );
        assert_eq!(reader.count(), 1);
        assert_eq!(reader.next_record().unwrap(), Some(one.clone()));
        drop(reader);
        assert_eq!(fs::read(&p).unwrap(), bytes);
        fs::remove_file(&p).unwrap();

        let mut bytes = header_bytes(&header()).unwrap();
        bytes.extend(frame(DATA, &encode_record(&one).unwrap()));
        fs::write(&p, bytes).unwrap();
        let reader = Reader::open(&p, &cancel).unwrap();
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Corrupt)
        );
        assert_eq!(reader.count(), 0);
        drop(reader);
        fs::remove_file(&p).unwrap();

        let mut bytes = header_bytes(&h).unwrap();
        bytes[8] = 255;
        fs::write(&p, bytes).unwrap();
        assert!(Reader::open(&p, &cancel).is_err());
        fs::remove_file(&p).unwrap();
        let mut w = Writer::create(&p, h).unwrap();
        assert!(w.append(&record(0)).is_err());
        drop(w);
        fs::remove_file(d.join("corrupt.jcap.partial")).unwrap();
        fs::remove_dir(d).unwrap();
    }

    #[test]
    fn old_capture_tags_do_not_change_with_udp_extension() {
        for (transport, tag) in [
            (TransportType::Serial, 1),
            (TransportType::BleNative, 2),
            (TransportType::BleAt, 3),
            (TransportType::Tcp, 4),
            (TransportType::Rtt, 5),
            (TransportType::Mqtt, 6),
        ] {
            let mut h = header();
            h.transport = transport;
            let bytes = header_bytes(&h).unwrap();
            assert_eq!(bytes[8], tag);
            assert_eq!(decode_header(&bytes.try_into().unwrap()).unwrap(), h);
        }
        let mut r = record(0);
        r.boundary = Boundary::Message;
        r.route = Route::Topic("x".into());
        let bytes = encode_record(&r).unwrap();
        assert_eq!(&bytes[24..], &[0, 2, 1, 3, 3, 1, 0, b'x', 0, 255]);
        r.route = Route::Default;
        r.boundary = Boundary::Stream;
        assert_eq!(&encode_record(&r).unwrap()[24..], &[0, 0, 1, 3, 0, 0, 255]);
        r.route = Route::RttUp(5);
        assert_eq!(&encode_record(&r).unwrap()[28..], &[1, 5, 0, 255]);
        r.boundary = Boundary::Notification;
        r.route = Route::Gatt {
            service: 1,
            characteristic: 2,
        };
        let b = encode_record(&r).unwrap();
        assert_eq!(&b[25..29], &[1, 1, 3, 2]);
        assert_eq!(&b[29..45], &1u128.to_le_bytes());
        assert_eq!(&b[45..61], &2u128.to_le_bytes());
    }

    #[test]
    fn complete_round_trip_and_extra_tail_are_distinct() {
        let d = dir();
        let p = d.join("test.jcap");
        let mut w = Writer::create(&p, header()).unwrap();
        w.append(&record(0)).unwrap();
        w.append(&record(1)).unwrap();
        w.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let mut r = Reader::open(&p, &cancel).unwrap();
        assert_eq!(r.status(), Status::Complete);
        assert_eq!(r.header(), &header());
        assert_eq!(r.count(), 2);
        r.seek_time(50).unwrap();
        assert_eq!(r.next_record().unwrap(), Some(record(1)));
        assert_eq!(r.next_record().unwrap(), None);
        drop(r);
        OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"x")
            .unwrap();
        let r = Reader::open(&p, &cancel).unwrap();
        assert_eq!(
            r.status(),
            Status::RecoveredPrefix(RecoveryReason::TrailingBytes)
        );
        assert_eq!(r.count(), 2);
        drop(r);
        fs::remove_file(&p).unwrap();
        fs::remove_dir(&d).unwrap();
    }

    #[test]
    fn abort_unfinished_corrupt_and_truncated_never_claim_complete() {
        let d = dir();
        let p = d.join("abort.jcap");
        let mut w = Writer::create(&p, header()).unwrap();
        w.append(&record(0)).unwrap();
        let part = w.abort(Some(11), AbortReason::QueueOverflow).unwrap();
        assert!(!p.exists());
        let cancel = AtomicBool::new(false);
        let mut r = Reader::open(&part, &cancel).unwrap();
        assert_eq!(
            r.status(),
            Status::RecoveredPrefix(RecoveryReason::Aborted {
                reason: AbortReason::QueueOverflow,
                first_missing: Some(11)
            })
        );
        assert_eq!(r.next_record().unwrap(), Some(record(0)));
        drop(r);
        let bytes = fs::read(&part).unwrap();
        // Every truncation/bit flip is read-only; accepted prefix may be empty
        // but a footer shorter than its CRC or a corrupted record never completes.
        for (name, contents, expected) in [
            (
                "truncated.jcap",
                bytes[..bytes.len() - 1].to_vec(),
                RecoveryReason::Truncated,
            ),
            (
                "unfinished.jcap",
                bytes[..bytes.len() - FOOTER_LEN - 9].to_vec(),
                RecoveryReason::Unfinished,
            ),
            (
                "corrupt.jcap",
                {
                    let mut v = bytes.clone();
                    v[HEADER_LEN as usize + 10] ^= 1;
                    v
                },
                RecoveryReason::Corrupt,
            ),
        ] {
            let path = d.join(name);
            fs::write(&path, &contents).unwrap();
            let reader = Reader::open(&path, &cancel).unwrap();
            assert_eq!(reader.status(), Status::RecoveredPrefix(expected));
            drop(reader);
            assert_eq!(fs::read(&path).unwrap(), contents);
            fs::remove_file(path).unwrap();
        }
        fs::remove_file(part).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn sparse_seek_preserves_duplicate_times_and_typed_routes() {
        let d = dir();
        let p = d.join("seek.jcap");
        let mut w = Writer::create(&p, header()).unwrap();
        let mut expected = Vec::new();
        for n in 0..1100 {
            let mut r = record(n);
            r.elapsed_us = n / 2;
            r.route = match n % 4 {
                0 => Route::Default,
                1 => Route::RttUp(5),
                2 => Route::Gatt {
                    service: 1,
                    characteristic: u128::MAX,
                },
                _ => r.route,
            };
            if n % 2 == 0 {
                r.bytes = Arc::from([]);
            }
            w.append(&r).unwrap();
            expected.push(r);
        }
        w.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let mut r = Reader::open(&p, &cancel).unwrap();
        for n in [0, 1, 511, 512, 513, 1023, 1024, 1099] {
            r.seek_record(n).unwrap();
            assert_eq!(r.next_record().unwrap().unwrap(), expected[n as usize]);
        }
        r.seek_record(555).unwrap();
        let decoded_before = r.decoded_records;
        let offset_before = r.file.stream_position().unwrap();
        r.seek_record(555).unwrap();
        assert_eq!(r.decoded_records, decoded_before);
        assert_eq!(r.file.stream_position().unwrap(), offset_before);
        r.seek_record(560).unwrap();
        assert_eq!(r.decoded_records, decoded_before + 5);
        let offset_before = r.file.stream_position().unwrap();
        cancel.store(true, Ordering::Relaxed);
        assert!(
            matches!(r.seek_record_with_cancel(1000, &cancel), Err(e) if e.kind()==io::ErrorKind::Interrupted)
        );
        assert!(
            matches!(r.seek_time_with_cancel(256, &cancel), Err(e) if e.kind()==io::ErrorKind::Interrupted)
        );
        assert_eq!(r.position(), 560);
        assert_eq!(r.file.stream_position().unwrap(), offset_before);
        cancel.store(false, Ordering::Relaxed);
        r.seek_time(256).unwrap();
        assert_eq!(r.position(), 512);
        assert_eq!(r.next_record().unwrap().unwrap(), expected[512]);
        r.seek_time(550).unwrap();
        assert_eq!(r.position(), 1100);
        drop(r);
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(Reader::open(&p,&cancel),Err(e) if e.kind()==io::ErrorKind::Interrupted));
        fs::remove_file(p).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn no_replace_and_bounded_malformed_lengths() {
        let d = dir();
        let p = d.join("existing.jcap");
        fs::write(&p, b"existing").unwrap();
        assert!(Writer::create(&p, header()).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"existing");
        let p2 = d.join("race.jcap");
        let mut w = Writer::create(&p2, header()).unwrap();
        w.append(&record(0)).unwrap();
        fs::write(&p2, b"winner").unwrap();
        assert!(w.finish().is_err());
        assert_eq!(fs::read(&p2).unwrap(), b"winner");
        let partial = d.join("race.jcap.partial");
        let cancel = AtomicBool::new(false);
        let reader = Reader::open(&partial, &cancel).unwrap();
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Unpublished)
        );
        drop(reader);
        let p3 = d.join("length.jcap");
        let mut b = header_bytes(&header()).unwrap();
        b.push(DATA);
        b.extend(u32::MAX.to_le_bytes());
        fs::write(&p3, b).unwrap();
        let reader = Reader::open(&p3, &cancel).unwrap();
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Corrupt)
        );
        assert_eq!(reader.count(), 0);
        drop(reader);
        for f in [p, p2, partial, p3] {
            fs::remove_file(f).unwrap();
        }
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn rejected_record_can_preserve_gap_footer_but_never_finish() {
        let d = dir();
        let p = d.join("limit.jcap");
        let mut w = Writer::create(&p, header()).unwrap();
        w.append(&record(0)).unwrap();
        let mut bad = record(1);
        bad.bytes = Arc::from(vec![0; MAX_PAYLOAD + 1]);
        assert!(w.append(&bad).is_err());
        let part = w
            .abort(Some(bad.source_sequence), AbortReason::Limit)
            .unwrap();
        let reader = Reader::open(&part, &AtomicBool::new(false)).unwrap();
        assert_eq!(reader.count(), 1);
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Aborted {
                reason: AbortReason::Limit,
                first_missing: Some(11)
            })
        );
        drop(reader);
        fs::remove_file(part).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn replaced_partial_is_not_published_or_removed() {
        let d = dir();
        let final_path = d.join("capture.jcap");
        let mut w = Writer::create(&final_path, header()).unwrap();
        w.append(&record(0)).unwrap();
        let partial = d.join("capture.jcap.partial");
        let renamed = d.join("original.partial");
        fs::rename(&partial, &renamed).unwrap();
        fs::write(&partial, b"unrelated").unwrap();
        assert!(w.finish().is_err());
        assert!(!final_path.exists());
        assert_eq!(fs::read(&partial).unwrap(), b"unrelated");
        fs::remove_file(partial).unwrap();
        fs::remove_file(renamed).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn writer_excludes_mutation_and_delete_sharing() {
        let d = dir();
        let p = d.join("capture.jcap");
        let w = Writer::create(&p, header()).unwrap();
        let partial = d.join("capture.jcap.partial");
        assert!(OpenOptions::new().append(true).open(&partial).is_err());
        assert!(fs::rename(&partial, d.join("moved")).is_err());
        w.finish().unwrap();
        fs::remove_file(p).unwrap();
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn wrong_footer_sha_is_corrupt_even_with_valid_frame_crc() {
        let d = dir();
        let p = d.join("sha.jcap");
        let mut w = Writer::create(&p, header()).unwrap();
        w.append(&record(0)).unwrap();
        w.finish().unwrap();
        let mut original = fs::read(&p).unwrap();
        // Preserve footer CRC so the cryptographic digest must independently reject.
        let offset = original.len() - FOOTER_LEN - 9;
        let mut forged = body(&original[offset..]).to_vec();
        forged[18] ^= 1;
        original.truncate(offset);
        original.extend(frame(FOOTER, &forged));
        fs::write(&p, &original).unwrap();
        let reader = Reader::open(&p, &AtomicBool::new(false)).unwrap();
        assert_eq!(reader.count(), 1);
        assert_eq!(
            reader.status(),
            Status::RecoveredPrefix(RecoveryReason::Corrupt)
        );
        drop(reader);
        assert_eq!(fs::read(&p).unwrap(), original);
        fs::remove_file(&p).unwrap();
        fs::remove_dir(&d).unwrap();
    }
    #[test]
    fn pre_cancelled_open_never_attempts_path_access() {
        let cancel = AtomicBool::new(true);
        assert!(
            matches!(Reader::open(Path::new("not-an-absolute-file"),&cancel),Err(e) if e.kind()==io::ErrorKind::Interrupted)
        );
    }
}
