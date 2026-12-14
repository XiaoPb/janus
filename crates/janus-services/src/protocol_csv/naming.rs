//! Flat, non-identifying names under an existing user-selected directory.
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

// Convert Unix milliseconds to the proleptic Gregorian UTC date in bounded
// work (400-year cycles, then at most 399 years). No local-time/DST dependency.
fn timestamp(ms: u64) -> io::Result<String> {
    if ms >= 253_402_300_800_000 {
        return Err(invalid("CSV UTC year exceeds 9999"));
    }
    let mut days = ms / 86_400_000;
    let mut year = 1970 + days / 146_097 * 400;
    days %= 146_097;
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    loop {
        let length = 365 + u64::from(leap(year));
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let mut month = 1;
    for length in [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    Ok(format!(
        "{year:04}{month:02}{:02}T{:02}{:02}{:02}{:03}Z",
        days + 1,
        ms / 3_600_000 % 24,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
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

/// Use a local opaque device ordinal and trusted protocol/function keys,
/// not a transport address, display name, user-provided label or path.
pub fn reserve(
    root: &Path,
    start_unix_ms: u64,
    device_id: u64,
    protocol: &str,
    function_id: u8,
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
    #[cfg(windows)]
    if !matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(invalid("CSV requires a local drive path"));
    }
    let stamp = timestamp(start_unix_ms)?;
    let key = function_key.to_ascii_uppercase();
    let protocol = protocol.to_ascii_lowercase();
    let prefix = format!("{stamp}_dev{device_id:02}_{protocol}_f{function_id:02}-{key}");
    for segment in first_segment..=first_segment.saturating_add(999) {
        let final_path = root.join(format!("{prefix}_s{segment:04}.csv"));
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
    if !final_path.is_absolute()
        || final_path.extension().is_none_or(|e| e != "csv")
        || partial_path != final_path.with_extension("csv.partial")
        || !fs::symlink_metadata(partial_path)?.is_file()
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
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    #[test]
    fn utc_boundary_dates() {
        assert_eq!(timestamp(0).unwrap(), "19700101T000000000Z");
        assert_eq!(timestamp(951_782_400_123).unwrap(), "20000229T000000123Z");
        assert_eq!(timestamp(4_107_542_400_000).unwrap(), "21000301T000000000Z");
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
        assert!(
            a.final_path
                .ends_with("19700101T000000000Z_dev03_gh-uprotocol_f01-HR_s0001.csv")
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
                .ends_with("19700101T000000001Z_dev123_gh-rpc_f16-CAP_CFG_s4294967295.csv")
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
