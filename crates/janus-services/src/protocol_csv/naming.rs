//! One stable function directory under a local settings root, created on first sample.
//! Only the writer owns the reservation; never resume or truncate stale partials.
use std::{
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};

#[derive(Debug)]
pub struct Reservation {
    pub file: File,
    pub partial_path: PathBuf,
    pub final_path: PathBuf,
    pub segment: u32,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

// Stable machine-readable UTC artifact name, independent of display settings.
fn timestamp(ms: u64) -> io::Result<String> {
    const FIRST_MS_OF_10000: u64 = 253_402_300_800_000;
    const DAY_MS: u64 = 86_400_000;
    if ms >= FIRST_MS_OF_10000 {
        return Err(invalid("CSV UTC year exceeds 9999"));
    }
    if let Some(at) = janus_core::time::utc_zoned_unix_ms(ms) {
        return Ok(at.strftime("%Y%m%dT%H%M%S%3fZ").to_string());
    }
    // Jiff reserves offset headroom through the last 26 hours of 9999.
    // The UTC file contract still accepts both known calendar dates.
    let day = match FIRST_MS_OF_10000 - ms {
        1..=DAY_MS => 31,
        remaining if remaining <= 2 * DAY_MS => 30,
        _ => return Err(invalid("CSV UTC timestamp out of range")),
    };
    Ok(format!(
        "999912{day}T{:02}{:02}{:02}{:03}Z",
        ms / 3_600_000 % 24,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000,
    ))
}

fn valid_key(key: &str) -> bool {
    let key = key.as_bytes();
    if !(1..=32).contains(&key.len())
        || !key[0].is_ascii_alphabetic()
        || !key
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return false;
    }
    let upper = key.to_ascii_uppercase();
    !matches!(
        upper.as_slice(),
        b"CON"
            | b"PRN"
            | b"AUX"
            | b"NUL"
            | [b'C', b'O', b'M', b'0'..=b'9']
            | [b'L', b'P', b'T', b'0'..=b'9']
    ) && !(key.len() == 12 && key.iter().all(u8::is_ascii_hexdigit))
}

fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn local_drive(path: &Path) -> io::Result<()> {
    use std::path::Prefix;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid("missing drive"));
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(invalid("CSV requires a local drive path"));
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let drive = [u16::from(letter), 58, 92, 0];
    // SAFETY: this stack buffer is a complete, terminated UTF-16 drive root.
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
        return Err(invalid("CSV requires a local disk"));
    }
    Ok(())
}
fn regular(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !metadata.file_type().is_symlink()
}

pub(super) fn validate_root(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute()
        || dir.components().any(|c| match c {
            Component::ParentDir => true,
            Component::Normal(v) => {
                let text = v.to_string_lossy();
                text.contains(':') || text.ends_with([' ', '.'])
            }
            _ => false,
        })
    {
        return Err(invalid("invalid CSV root"));
    }
    #[cfg(windows)]
    local_drive(dir)?;
    Ok(())
}
pub(crate) fn checked_directory(dir: &Path) -> io::Result<Vec<File>> {
    walk(dir, false)
}

/// Match the CSV writer's local-directory boundary for portable raw captures.
pub(crate) fn create_recording_directory(dir: &Path) -> io::Result<Vec<File>> {
    walk(dir, true)
}
/// On Windows hold every component without FILE_SHARE_DELETE while creating
/// and publishing. Do not traverse junctions or other reparse points.
fn walk(dir: &Path, create: bool) -> io::Result<Vec<File>> {
    validate_root(dir)?;
    let mut path = PathBuf::new();
    #[cfg(windows)]
    let mut held = vec![];
    #[cfg(not(windows))]
    let held = vec![];
    for part in dir.components() {
        path.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        if create
            && matches!(part, Component::Normal(_))
            && matches!(fs::symlink_metadata(&path),Err(e) if e.kind()==io::ErrorKind::NotFound)
        {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        #[cfg(windows)]
        let meta = {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
            let h = File::options()
                .access_mode(0)
                .share_mode(3)
                .custom_flags(0x0220_0000)
                .open(&path)?;
            let m = h.metadata()?;
            held.push(h);
            m
        };
        #[cfg(not(windows))]
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() || !regular(&meta) {
            return Err(invalid("not a plain local CSV directory"));
        }
    }
    Ok(held)
}

/// Use a local opaque device ordinal and trusted protocol/function keys,
/// not a transport address, display name, user-provided label or path.
pub fn reserve(
    root: &Path,
    start_unix_ms: u64,
    device_id: u64,
    protocol: &str,
    _function_id: u8,
    function_key: &str,
    first_segment: u32,
) -> io::Result<Reservation> {
    reserve_named(
        root,
        start_unix_ms,
        &device_key("", device_id),
        protocol,
        function_key,
        first_segment,
    )
}

// Only sanitized, bounded device names cross onto the writer thread.
pub(super) struct DeviceKey(String, Option<String>);
pub(super) fn device_key(display: &str, id: u64) -> DeviceKey {
    let fallback = || DeviceKey(format!("Device{id:02}"), None);
    if display.len() > 512 {
        return fallback();
    }
    let mut name = display.trim();
    for marker in [" · ", " | ", " (", " [", " #", " @ "] {
        name = name.split(marker).next().unwrap_or_default().trim();
    }
    if let Some((base, number)) = name.rsplit_once('#')
        && !number.is_empty()
        && number.bytes().all(|c| c.is_ascii_digit())
    {
        name = base.trim();
    }
    let lower = name.to_ascii_lowercase();
    if ["uid", "uuid", "mac", "bluetoothle", "\\\\"]
        .iter()
        .any(|p| lower.starts_with(*p))
        || name.contains([':', '@'])
        || name.parse::<std::net::IpAddr>().is_ok()
        || name
            .split(|c: char| !c.is_ascii_hexdigit() && !matches!(c, '-' | '.' | '_' | ' '))
            .any(|s| s.bytes().filter(u8::is_ascii_hexdigit).count() >= 12)
    {
        return fallback();
    }
    let mut out = String::new();
    for c in name.chars().take(48) {
        if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ') {
            out.push(c)
        } else if !out.ends_with('_') {
            out.push('_')
        }
    }
    let out = out.trim_matches([' ', '-', '_', '.']);
    if out.is_empty() {
        fallback()
    } else {
        DeviceKey(out.into(), None)
    }
}

/// Recording-only identifiers from trusted live transport metadata. Never
/// derive these from a user-editable display label or a connection URI path.
pub(crate) fn compact_recording_id(value: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    if value.is_empty() || value.len() > 65535 || value.chars().any(char::is_control) {
        return None;
    }
    let safe: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut safe = safe.trim_matches(['.', '-', '_']).to_owned();
    if safe.is_empty() {
        return None;
    }
    // A readable prefix plus a stable digest prevents collisions introduced
    // by escaping or truncation. A short literal identifier needs no suffix.
    if safe != value || safe.len() > 36 {
        let digest = Sha256::digest(value.as_bytes());
        let hash = digest[..5]
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        safe.truncate(safe.len().min(25));
        safe.push('-');
        safe.push_str(&hash);
    }
    Some(safe)
}

pub(crate) fn endpoint_recording_id(endpoint: &str) -> Option<String> {
    // MQTT WebSocket paths/queries can hold credentials. Retain authority only.
    let authority = if let Some(rest) = endpoint
        .strip_prefix("ws://")
        .or_else(|| endpoint.strip_prefix("wss://"))
    {
        rest.split(['/', '?', '#']).next()?
    } else {
        endpoint
    };
    if authority.contains(['@', '/', '\\', '?', '#']) {
        return None;
    }
    let (host, port) = authority.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() || port == 0 {
        return None;
    }
    let host = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        ip.to_string().replace(':', "_")
    } else if host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        host.to_ascii_lowercase()
    } else {
        return None;
    };
    compact_recording_id(&format!("{host}-p{port}"))
}

pub(crate) fn ble_recording_id(peer: &str) -> Option<String> {
    // A MAC has exactly six octets, or a platform may provide a UUID instead.
    let compact: String = peer.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    if !compact.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if compact.len() == 12 {
        return Some(format!("MAC-{}", compact.to_ascii_uppercase()));
    }
    if compact.len() == 32 {
        return compact_recording_id(&format!("BLE-{}", compact.to_ascii_lowercase()));
    }
    None
}

pub(super) fn device_key_with_source(display: &str, id: u64, source: Option<&str>) -> DeviceKey {
    let mut key = device_key(display, id);
    if let Some(source) = source {
        let source = compact_recording_id(source).unwrap_or_else(|| format!("D{id}"));
        // Keep the original total device-component budget, including the separator.
        let max_name = 48usize.saturating_sub(source.len() + 1).max(1);
        key.0 = key
            .0
            .chars()
            .take(max_name)
            .collect::<String>()
            .trim_end_matches([' ', '.', '-', '_'])
            .to_owned();
        if key.0.is_empty() {
            key.0 = "Device".into();
        }
        key.1 = Some(source);
    }
    key
}

pub(super) fn reserve_named(
    root: &Path,
    start_unix_ms: u64,
    device: &DeviceKey,
    protocol: &str,
    function_key: &str,
    first_segment: u32,
) -> io::Result<Reservation> {
    if !root.is_absolute()
        || root.components().any(|p| matches!(p, Component::ParentDir))
        || !valid_key(protocol)
        || !valid_key(function_key)
        || first_segment == 0
    {
        return Err(invalid("invalid CSV directory, stable key or segment"));
    }
    let stamp = timestamp(start_unix_ms)?;
    let (key, protocol) = match protocol.to_ascii_lowercase().as_str() {
        "gh-uprotocol" => (function_key.to_ascii_uppercase(), "GH-uProtocol"),
        "gh-rpc" => (function_key.to_ascii_uppercase(), "GH-RPC"),
        id => {
            let form = janus_protocols::simple_schema::builtin(id)
                .filter(|form| form.function == function_key)
                .ok_or_else(|| invalid("unknown CSV protocol or group"))?;
            let label = match id {
                "wave-text" | "wave-regex" | "wave-binary" | "justfloat" | "native-frame" => {
                    form.function.as_str()
                }
                "plain-text" => "Plain-text",
                "line-delimited" => "Delimited",
                "line-regex" => "Regex",
                "json-lines" => "JSON-Lines",
                "ble-gatt" => "BLE-GATT",
                "modbus-read" => "Modbus-Read",
                _ => return Err(invalid("unknown CSV protocol")),
            };
            (form.function.clone(), label)
        }
    };
    let directory = root.join(&key);
    let source_suffix = device
        .1
        .as_ref()
        .map_or_else(String::new, |part| format!("-{part}"));
    let prefix = format!("{key}-{}-{protocol}{source_suffix}-{stamp}", device.0);
    let filename = |segment: u32| {
        if segment == 1 {
            format!("{prefix}.csv")
        } else {
            format!("{prefix}-s{segment:04}.csv")
        }
    };
    if directory
        .join(filename(first_segment))
        .with_extension("csv.partial")
        .to_string_lossy()
        .encode_utf16()
        .count()
        > 259
    {
        return Err(invalid("CSV path exceeds Windows path budget"));
    }
    let _handles = walk(&directory, true)?;
    for segment in first_segment..=first_segment.saturating_add(999) {
        let final_path = directory.join(filename(segment));
        let partial_path = final_path.with_extension("csv.partial");
        if partial_path.to_string_lossy().encode_utf16().count() > 259 {
            return Err(invalid("CSV path exceeds Windows path budget"));
        }
        if occupied(&final_path)? {
            continue;
        }
        let file = match File::create_new(&partial_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        // A previous writer may have published between our probe and create.
        if occupied(&final_path)? {
            drop(file);
            fs::remove_file(&partial_path)?;
            continue;
        }
        return Ok(Reservation {
            file,
            partial_path,
            final_path,
            segment,
        });
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "CSV segment collision limit",
    ))
}

/// After flush, sync_all and closing the writer, expose a complete file in one
/// no-replace operation. No rename/copy fallback on unsupported filesystems.
/// A cleanup failure leaves both names pointing to the same complete bytes.
pub fn publish(partial_path: &Path, final_path: &Path) -> io::Result<()> {
    if partial_path.parent() != final_path.parent() {
        return Err(invalid("invalid CSV publication directory"));
    }
    let _handles = checked_directory(
        final_path
            .parent()
            .ok_or_else(|| invalid("invalid CSV parent"))?,
    )?;
    let meta = fs::symlink_metadata(partial_path)?;
    if !final_path.is_absolute()
        || final_path.extension().is_none_or(|e| e != "csv")
        || partial_path != final_path.with_extension("csv.partial")
        || !meta.is_file()
        || !regular(&meta)
    {
        return Err(invalid("invalid CSV publication pair"));
    }
    fs::hard_link(partial_path, final_path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot publish CSV via hard link; partial retained: {e}"),
        )
    })?;
    fs::remove_file(partial_path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("CSV published, partial cleanup failed: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        sync::atomic::{AtomicU32, Ordering},
    };

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "janus-csv-naming-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn allocate(&self) -> Reservation {
            reserve(&self.0, 0, 3, "gh-uprotocol", 1, "HR", 1).unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            for entry in fs::read_dir(&self.0).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    for child in fs::read_dir(entry.path()).unwrap() {
                        fs::remove_file(child.unwrap().path()).unwrap();
                    }
                    fs::remove_dir(entry.path()).unwrap();
                } else {
                    fs::remove_file(entry.path()).unwrap();
                }
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    #[test]
    fn recording_source_identifiers_are_bounded_and_do_not_include_uri_credentials() {
        assert_eq!(
            ble_recording_id("02:11:22:33:44:55").as_deref(),
            Some("MAC-021122334455")
        );
        assert_eq!(
            ble_recording_id("02-11-22-33-44-55"),
            ble_recording_id("021122334455")
        );
        assert!(ble_recording_id("device@secret").is_none());
        assert_eq!(
            ble_recording_id("bd1270c4-3e07-4f1e-907a-75406d4124c4").as_deref(),
            Some("BLE-bd1270c43e074f1e907a75406d4124c4")
        );
        assert_eq!(
            endpoint_recording_id("Example.COM:1883").as_deref(),
            Some("example.com-p1883")
        );
        assert_eq!(
            endpoint_recording_id("wss://example.com:443/mqtt?token=secret").as_deref(),
            Some("example.com-p443")
        );
        assert!(endpoint_recording_id("wss://user:password@example.com:443/mqtt").is_none());
        let v6 = endpoint_recording_id("[::1]:8000").unwrap();
        assert!(v6.contains("p8000") && !v6.contains(':'));
        assert_ne!(v6, endpoint_recording_id("[::2]:8000").unwrap());
        let x = compact_recording_id("a/b").unwrap();
        assert_ne!(x, compact_recording_id("a_b").unwrap());
        let long = compact_recording_id(&"abcdefghij".repeat(10)).unwrap();
        assert!(long.len() <= 36 && long.starts_with("abcdefghij"));
        let key = device_key_with_source(&"A".repeat(60), 9, Some(&long));
        assert!(key.0.len() + key.1.as_ref().unwrap().len() + 1 <= 48);
        assert_eq!(
            device_key_with_source("Bench", 9, Some("")).1.as_deref(),
            Some("D9")
        );
    }

    #[test]
    fn simultaneous_same_name_distinct_sources_do_not_need_collision_suffix() {
        let dir = Temp::new();
        let a = device_key_with_source("Sensor", 1, Some("MAC-112233445566"));
        let b = device_key_with_source("Sensor", 2, Some("MAC-112233445577"));
        let first = reserve_named(&dir.0, 0, &a, "gh-uprotocol", "HR", 1).unwrap();
        let second = reserve_named(&dir.0, 0, &b, "gh-uprotocol", "HR", 1).unwrap();
        assert_ne!(first.final_path, second.final_path);
        assert_eq!((first.segment, second.segment), (1, 1));
        assert!(
            first
                .final_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("MAC-112233445566")
        );
        let same = reserve_named(&dir.0, 0, &a, "gh-uprotocol", "HR", 1).unwrap();
        assert_eq!(same.segment, 2); // identical source/time still preserves earlier data
    }

    #[test]
    fn same_display_name_keeps_real_tcp_recordings_and_data_separate() {
        use crate::AppService;
        use std::{
            net::TcpListener,
            time::{Duration, Instant},
        };
        let root = Temp::new();
        let mut app = AppService::new();
        let mut open = || {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let id = app.connect_tcp(addr).unwrap();
            let (peer, _) = listener.accept().unwrap();
            let binding = app
                .bind_protocol(app.stream_binding(id).unwrap(), "plain-text", 1, None)
                .unwrap();
            app.start_simple_protocol_csv(binding, &root.0, "SameSensor")
                .unwrap();
            (addr, binding, peer)
        };
        let (addr_a, a, mut peer_a) = open();
        let (addr_b, b, mut peer_b) = open();
        peer_a.write_all(b"alpha\n").unwrap();
        peer_b.write_all(b"beta\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while [a, b]
            .iter()
            .any(|binding| app.protocol_csv_status(*binding).unwrap().queued < 1)
        {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        app.stop_protocol_csv(a).unwrap();
        app.stop_protocol_csv(b).unwrap();
        while [a, b]
            .iter()
            .any(|binding| !app.protocol_csv_status(*binding).unwrap().finished)
        {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        for (addr, binding, marker, other) in
            [(addr_a, a, "alpha", "beta"), (addr_b, b, "beta", "alpha")]
        {
            let status = app.protocol_csv_status(binding).unwrap();
            assert!(status.error.is_none());
            assert_eq!(status.files.len(), 1);
            let file = &status.files[0];
            let name = file.file_name().unwrap().to_string_lossy();
            assert!(
                name.contains(&format!(
                    "SameSensor-Plain-text-TCP-127.0.0.1-p{}",
                    addr.port()
                )),
                "{name}"
            );
            assert!(!name.contains("-s0002"));
            let txt = fs::read_to_string(file).unwrap();
            assert!(txt.contains(marker) && !txt.contains(other));
        }
        app.disconnect(a.device_id).unwrap();
        app.disconnect(b.device_id).unwrap();
    }

    #[test]
    fn native_frame_csv_uses_the_wave_boundary_and_excludes_a_started_frame() {
        use crate::{AppService, ProtocolConfig, line_rules::LineRule};
        use std::{
            net::{Ipv4Addr, TcpListener},
            time::{Duration, Instant},
        };
        fn wait(app: &mut AppService, done: impl Fn(&AppService) -> bool) {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                app.pump();
                if done(app) {
                    return;
                }
                assert!(Instant::now() < end, "native-frame CSV timeout");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let root = Temp::new();
        assert!(reserve(&root.0, 0, 3, "native-frame", 0, "WaveBinary", 1).is_err());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let binding = app
            .bind_protocol_config(
                app.stream_binding(id).unwrap(),
                ProtocolConfig {
                    id: "native-frame".into(),
                    version: 1,
                    line: Some(LineRule::NativeFrame {
                        framing: "cobs".into(),
                        mapping: "msgpack;ax:x;ay:y;x>scaled:0.5:1;x>dx:1:0:diff".into(),
                    }),
                },
            )
            .unwrap();
        // The COBS length byte itself is LF. Only the zero delimiter ends a frame.
        let frame = |x, y| [0x0a, 0x82, 0xa2, b'a', b'x', x, 0xa2, b'a', b'y', y, 0];
        let first = frame(1, 2);
        peer.write_all(&first[..6]).unwrap();
        wait(&mut app, |a| {
            a.protocol_summary(binding).unwrap().last_rx_ms.is_some()
        });
        assert_eq!(app.protocol_summary(binding).unwrap().records, 0);
        app.start_simple_protocol_csv(binding, &root.0, "Bench")
            .unwrap();
        let mut invalid = frame(6, 7);
        invalid[4] = b'z'; // unmapped key: whole frame must be rejected.
        peer.write_all(
            &[
                &first[6..],
                &frame(3, 4),
                &frame(0xc0, 5),
                &invalid,
                &frame(8, 9),
            ]
            .concat(),
        )
        .unwrap();
        wait(&mut app, |a| {
            let s = a.protocol_summary(binding).unwrap();
            s.records == 4 && s.errors == 1
        });
        let snap = app.protocol_snapshot(binding, 0).unwrap();
        assert_eq!(snap.fields, ["x", "y", "scaled", "dx"]);
        assert_eq!(snap.records.len(), 4);
        assert_eq!(
            snap.records[1].fields,
            vec![
                ("x".into(), 3.),
                ("y".into(), 4.),
                ("scaled".into(), 2.5),
                ("dx".into(), 2.)
            ]
        );
        assert_eq!(snap.records[2].fields, vec![("y".into(), 5.)]);
        assert_eq!(
            snap.records[3].fields,
            vec![("x".into(), 8.), ("y".into(), 9.), ("scaled".into(), 5.)]
        );
        app.stop_protocol_csv(binding).unwrap();
        wait(&mut app, |a| {
            a.protocol_csv_status(binding).unwrap().finished
        });
        let status = app.protocol_csv_status(binding).unwrap();
        assert!(
            status.error.is_none() && !status.publish_failed,
            "{status:?}"
        );
        assert_eq!((status.queued, status.written, status.synced), (8, 8, 8));
        assert_eq!(status.files.len(), 1);
        let file = &status.files[0];
        assert_eq!(file.parent().unwrap().file_name().unwrap(), "NativeFrame");
        assert!(
            file.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("NativeFrame-Bench-NativeFrame-")
        );
        let endpoint = format!("TCP-127.0.0.1-p{}", listener.local_addr().unwrap().port());
        assert!(
            file.file_name()
                .unwrap()
                .to_string_lossy()
                .contains(&endpoint)
        );
        assert!(!file.with_extension("csv.partial").exists());
        let text = fs::read_to_string(file).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("TimeMs,Field,Value,Text"));
        assert_eq!(
            lines
                .map(|s| s.split_once(',').unwrap().1)
                .collect::<Vec<_>>(),
            [
                "x,3,",
                "y,4,",
                "scaled,2.5,",
                "dx,2,",
                "y,5,",
                "x,8,",
                "y,9,",
                "scaled,5,"
            ]
        );
        app.disconnect(id).unwrap();
    }

    #[test]
    fn native_frame_cobs_and_slip_golden_tcp_records_and_csv() {
        use crate::{AppService, ProtocolConfig, line_rules::LineRule};
        use std::{
            net::{Ipv4Addr, TcpListener},
            time::{Duration, Instant},
        };
        fn wait(app: &mut AppService, done: impl Fn(&AppService) -> bool) {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                app.pump();
                if done(app) {
                    return;
                }
                assert!(Instant::now() < end, "native-frame golden TCP timeout");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        // Literal wire bytes independently produced by the external Python fixture.
        // SLIP split crosses an escape sequence (DB DC).
        let vectors = [
            (
                "cobs",
                "msgpack;ax:x;ay:y;x>scaled:0.5:1;x>dx:1:0:diff;y>dy:1:0:diff",
                [
                    "0a 82 a2 61 78 02 a2 61 79 05 00",
                    "0b 82 a2 61 78 cc",
                    "c0 a2 61 79 04 00",
                    "0a 82 a2 61 78 c0 a2 61 79 08 00",
                    "0a 82 a2 61 78 02 a2 61 79 05 00",
                    "05 01 00",
                    "0a 82 a2 61 78 08 a2 61 79 09 00",
                    "0a 82 a2 61 78 0c a2 61 79 0b 00",
                ],
            ),
            (
                "slip",
                "tlv-be;1/u16:x;2/i16:y;x>scaled:0.5:1;x>dx:1:0:diff;y>dy:1:0:diff",
                [
                    "01 02 00 02 02 02 00 05 c0",
                    "01 02 00 db",
                    "dc 02 02 00 04 c0",
                    "02 02 00 08 c0",
                    "01 02 00 02 02 02 00 05 c0",
                    "01 02 db 01 c0",
                    "01 02 00 08 02 02 00 09 c0",
                    "01 02 00 0c 02 02 00 0b c0",
                ],
            ),
        ];
        let expected: [&[(&str, f64)]; 6] = [
            &[("x", 2.), ("y", 5.), ("scaled", 2.)],
            &[
                ("x", 192.),
                ("y", 4.),
                ("scaled", 97.),
                ("dx", 190.),
                ("dy", -1.),
            ],
            &[("y", 8.), ("dy", 4.)],
            &[("x", 2.), ("y", 5.), ("scaled", 2.), ("dy", -3.)],
            &[("x", 8.), ("y", 9.), ("scaled", 5.)],
            &[
                ("x", 12.),
                ("y", 11.),
                ("scaled", 7.),
                ("dx", 4.),
                ("dy", 2.),
            ],
        ];
        let checkpoints = [
            (1, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 0),
            (4, 1),
            (5, 1),
            (6, 1),
        ];
        for (framing, mapping, wire) in vectors {
            let root = Temp::new();
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut app = AppService::new();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            let binding = app
                .bind_protocol_config(
                    app.stream_binding(id).unwrap(),
                    ProtocolConfig {
                        id: "native-frame".into(),
                        version: 1,
                        line: Some(LineRule::NativeFrame {
                            framing: framing.into(),
                            mapping: mapping.into(),
                        }),
                    },
                )
                .unwrap();
            app.start_simple_protocol_csv(binding, &root.0, "Golden")
                .unwrap();
            for (hex, (records, errors)) in wire.into_iter().zip(checkpoints) {
                let prior = app.protocol_summary(binding).unwrap().last_rx_ms;
                // Ensure a distinct elapsed receive tick on a fast local peer.
                std::thread::sleep(Duration::from_millis(20));
                let bytes: Vec<u8> = hex
                    .split_ascii_whitespace()
                    .map(|b| u8::from_str_radix(b, 16).unwrap())
                    .collect();
                peer.write_all(&bytes).unwrap();
                wait(&mut app, |a| {
                    let s = a.protocol_summary(binding).unwrap();
                    s.last_rx_ms != prior && s.records >= records && s.errors >= errors
                });
                let s = app.protocol_summary(binding).unwrap();
                assert_eq!((s.records, s.errors), (records, errors), "{framing}: {hex}");
            }
            let snap = app.protocol_snapshot(binding, 0).unwrap();
            assert_eq!(snap.records.len(), expected.len(), "{framing}");
            for (actual, fields) in snap.records.iter().zip(expected) {
                let actual: Vec<_> = actual
                    .fields
                    .iter()
                    .map(|(k, v)| (k.as_str(), *v))
                    .collect();
                assert_eq!(actual, fields, "{framing}");
            }
            app.stop_protocol_csv(binding).unwrap();
            wait(&mut app, |a| {
                a.protocol_csv_status(binding).unwrap().finished
            });
            let status = app.protocol_csv_status(binding).unwrap();
            assert!(
                status.error.is_none() && !status.publish_failed,
                "{status:?}"
            );
            assert_eq!((status.queued, status.written, status.synced), (22, 22, 22));
            assert_eq!(status.files.len(), 1);
            let csv = fs::read_to_string(&status.files[0]).unwrap();
            let mut lines = csv.lines();
            assert_eq!(lines.next(), Some("TimeMs,Field,Value,Text"));
            let expected_csv: Vec<String> = expected
                .iter()
                .flat_map(|fields| fields.iter().map(|(key, value)| format!("{key},{value},")))
                .collect();
            assert_eq!(
                lines
                    .map(|line| line.split_once(',').unwrap().1)
                    .collect::<Vec<_>>(),
                expected_csv.iter().map(String::as_str).collect::<Vec<_>>(),
                "{framing}"
            );
            app.disconnect(id).unwrap();
        }
    }

    #[test]
    fn native_json_tcp_csv_and_raw_bytes_preserve_sources_across_gaps() {
        use crate::{AppService, ProtocolConfig, dashboard::Feed, line_rules::LineRule};
        use std::{
            net::{Ipv4Addr, TcpListener},
            time::{Duration, Instant},
        };
        fn wait(app: &mut AppService, done: impl Fn(&AppService) -> bool) {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                app.pump();
                if done(app) {
                    return;
                }
                assert!(Instant::now() < end, "native JSON/CSV TCP timeout");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let root = Temp::new();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let binding = app
            .bind_protocol_config(
                app.stream_binding(id).unwrap(),
                ProtocolConfig {
                    id: "native-frame".into(),
                    version: 1,
                    line: Some(LineRule::NativeFrame {
                        framing: "line".into(),
                        mapping: r#"json;"/x":x;"/y":y;x>avg:1:0:mean:2;x>volts:unit:mV:V"#.into(),
                    }),
                },
            )
            .unwrap();
        app.start_simple_protocol_csv(binding, &root.0, "Golden")
            .unwrap();
        let first = b"{\"x\":1000,\"y\":2";
        let rest = b"}\r\n{\"x\":2000,\"y\":4}\n{\"x\":null,\"y\":6}\n{\"x\":4000,\"y\":8}\n{\"x\":1,\"x\":5}\n{\"x\":6000,\"y\":12}\n{\"x\":8000,\"y\":16}\n";
        let prior = app.protocol_summary(binding).unwrap().last_rx_ms;
        std::thread::sleep(Duration::from_millis(20));
        peer.write_all(first).unwrap();
        wait(&mut app, |a| {
            a.protocol_summary(binding).unwrap().last_rx_ms != prior
        });
        let status = app.protocol_summary(binding).unwrap();
        assert_eq!((status.records, status.errors), (0, 0));
        peer.write_all(rest).unwrap();
        wait(&mut app, |a| {
            let s = a.protocol_summary(binding).unwrap();
            s.records >= 6 && s.errors >= 1
        });
        let status = app.protocol_summary(binding).unwrap();
        assert_eq!((status.records, status.errors), (6, 1));
        let expected: &[&[(&str, f64)]] = &[
            &[("x", 1000.), ("y", 2.), ("volts", 1.)],
            &[("x", 2000.), ("y", 4.), ("avg", 1500.), ("volts", 2.)],
            &[("y", 6.)],
            &[("x", 4000.), ("y", 8.), ("volts", 4.)],
            &[("x", 6000.), ("y", 12.), ("volts", 6.)],
            &[("x", 8000.), ("y", 16.), ("avg", 7000.), ("volts", 8.)],
        ];
        let snap = app.protocol_snapshot(binding, 0).unwrap();
        assert_eq!(snap.records.len(), expected.len());
        for (actual, expected) in snap.records.iter().zip(expected) {
            assert_eq!(
                actual
                    .fields
                    .iter()
                    .map(|(k, v)| (k.as_str(), *v))
                    .collect::<Vec<_>>(),
                *expected
            );
        }
        let raw = Feed::attach(&app, binding).unwrap();
        assert!(raw.raw_supported());
        assert!(raw.raw_rows().all(|r| !r.truncated()));
        let raw_bytes = raw
            .raw_rows()
            .flat_map(|r| r.bytes().iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(raw_bytes, [first.as_slice(), rest.as_slice()].concat());
        app.stop_protocol_csv(binding).unwrap();
        wait(&mut app, |a| {
            a.protocol_csv_status(binding).unwrap().finished
        });
        let status = app.protocol_csv_status(binding).unwrap();
        assert!(
            status.error.is_none() && !status.publish_failed,
            "{status:?}"
        );
        assert_eq!((status.queued, status.written, status.synced), (18, 18, 18));
        assert_eq!(status.files.len(), 1);
        let csv = fs::read_to_string(&status.files[0]).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some("TimeMs,Field,Value,Text"));
        let expected_csv: Vec<String> = expected
            .iter()
            .flat_map(|row| row.iter().map(|(k, v)| format!("{k},{v},")))
            .collect();
        assert_eq!(
            lines
                .map(|line| line.split_once(',').unwrap().1)
                .collect::<Vec<_>>(),
            expected_csv.iter().map(String::as_str).collect::<Vec<_>>()
        );
        app.disconnect(id).unwrap();
    }

    #[test]
    fn device_names_preserve_labels_hide_ids_and_share_collision_sequence() {
        let dir = Temp::new();
        let make = |id, name| {
            reserve_named(&dir.0, 0, &device_key(name, id), "gh-uprotocol", "HR", 1).unwrap()
        };
        let a = make(1, "GH3220_Nordic #2");
        let b = make(7, "GH3220_Nordic (AA:BB:CC:DD:EE:FF)");
        assert!(
            a.final_path
                .ends_with("HR-GH3220_Nordic-GH-uProtocol-19700101T000000000Z.csv")
        );
        assert!(
            b.final_path
                .ends_with("HR-GH3220_Nordic-GH-uProtocol-19700101T000000000Z-s0002.csv")
        );
        assert_eq!(device_key("\u{6d4b}\u{8bd5} #9", 3).0, "\u{6d4b}\u{8bd5}");
        assert_eq!(device_key("a/b?c", 3).0, "a_b_c");
        assert_eq!(device_key(&"z".repeat(90), 3).0.len(), 48);
        for bad in [
            "",
            "AA:BB:CC:DD:EE:FF",
            "AA-BB-CC-DD-EE-FF",
            "aabbccddeeff",
            "UID:1234",
            "192.168.0.1",
            "bd1270c4-3e07-4f1e-907a-75406d4124c4",
            "../../",
        ] {
            assert_eq!(device_key(bad, 3).0, "Device03");
        }
    }

    #[test]
    fn utc_boundary_dates() {
        assert_eq!(timestamp(0).unwrap(), "19700101T000000000Z");
        assert_eq!(timestamp(951_782_400_123).unwrap(), "20000229T000000123Z");
        assert_eq!(timestamp(4_107_542_400_000).unwrap(), "21000301T000000000Z");
        assert_eq!(
            timestamp(253_402_207_200_999).unwrap(),
            "99991230T220000999Z"
        );
        assert_eq!(
            timestamp(253_402_207_201_000).unwrap(),
            "99991230T220001000Z"
        );
        assert_eq!(
            timestamp(253_402_214_400_000).unwrap(),
            "99991231T000000000Z"
        );
        assert_eq!(
            timestamp(253_402_300_799_999).unwrap(),
            "99991231T235959999Z"
        );
        assert!(timestamp(u64::MAX).is_err());
    }

    #[test]
    fn reserved_names_paths_and_addresses_rejected_before_io() {
        let dir = Temp::new();
        for bad in [
            "",
            "../HR",
            "a/b",
            "A\\B",
            "Nul",
            "COM1",
            "lpt9",
            "A:",
            "T.",
            "x ",
            "AA:BB:CC:DD:EE:FF",
            "AABBCCDDEEFF",
            &"x".repeat(33),
        ] {
            assert!(reserve(&dir.0, 0, 1, "gh-rpc", 1, bad, 1).is_err());
            assert!(reserve(&dir.0, 0, 1, bad, 1, "HR", 1).is_err());
        }
        assert!(reserve(&dir.0, 0, 1, "gh-rpc", 1, "HR", 0).is_err());
        assert!(reserve(&dir.0.join("a".repeat(240)), 0, 1, "gh-rpc", 1, "HR", 1).is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn stable_name_and_no_reuse_of_published_or_stale_files() {
        let dir = Temp::new();
        let mut a = dir.allocate();
        assert_eq!(a.final_path.parent().unwrap(), dir.0.join("HR"));
        assert!(
            a.final_path
                .ends_with("HR-Device03-GH-uProtocol-19700101T000000000Z.csv")
        );
        a.file.write_all(b"complete").unwrap();
        a.file.sync_all().unwrap();
        drop(a.file);
        let b = dir.allocate();
        assert_eq!(b.segment, 2);
        drop(b);
        publish(&a.partial_path, &a.final_path).unwrap();
        assert!(!a.partial_path.exists());
        assert_eq!(fs::read(a.final_path).unwrap(), b"complete");
        assert_eq!(dir.allocate().segment, 3);
    }

    #[test]
    fn late_collision_retains_both_files() {
        let dir = Temp::new();
        let mut a = dir.allocate();
        assert_eq!(a.final_path.parent().unwrap(), dir.0.join("HR"));
        a.file.write_all(b"new").unwrap();
        drop(a.file);
        fs::write(&a.final_path, b"old").unwrap();
        assert!(publish(&a.partial_path, &a.final_path).is_err());
        assert_eq!(fs::read(&a.final_path).unwrap(), b"old");
        assert_eq!(fs::read(&a.partial_path).unwrap(), b"new");
    }

    #[test]
    fn cannot_publish_another_name_or_wrap_at_segment_limit() {
        let dir = Temp::new();
        let last = || reserve(&dir.0, 1, 123, "GH-RPC", 16, "cap_cfg", u32::MAX);
        let a = last().unwrap();
        drop(a.file);
        assert!(
            a.final_path
                .ends_with("CAP_CFG-Device123-GH-RPC-19700101T000000001Z-s4294967295.csv")
        );
        assert_eq!(last().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(publish(&a.partial_path, &dir.0.join("other.csv")).is_err());
        assert!(a.partial_path.exists());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn concurrent_writers_claim_unique_segments() {
        let dir = Temp::new();
        let mut segments = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| dir.allocate().segment))
                .collect();
            jobs.into_iter()
                .map(|j| j.join().unwrap())
                .collect::<Vec<_>>()
        });
        segments.sort_unstable();
        assert_eq!(segments, (1..=8).collect::<Vec<_>>());
    }
}
