//! Explicit local filesystem baselines. Generated data only; not GUI or hardware.
//! cargo test -p janus-services --test capture_v2_perf --release -- --ignored --nocapture
use janus_services::{
    Boundary, Direction, Route, SessionKey, TransportType,
    capture_v2::{Header, Reader, Record, RecoveryReason, Status, Writer},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const BLOCK: usize = 64 * 1024;
const MIB: usize = 1024 * 1024;
const CHILD_PATH: &str = "JANUS_CAPTURE_CRASH_FIXTURE";
const CHILD_TOKEN: &str = "JANUS_CAPTURE_CRASH_TOKEN";
const MARKER: &str = "fixture.marker";

fn unique_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "janus-capture-perf-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn header() -> Header {
    Header {
        transport: TransportType::Tcp,
        session: SessionKey {
            session_id: 1,
            epoch: 1,
        },
        started_unix_ms: 1_700_000_000_000,
    }
}

fn payload(n: u64) -> Vec<u8> {
    // Deterministic, non-text data including 00/FF; every frame carries its
    // own ordinal, and checking compares all bytes rather than just a prefix.
    let mut raw = vec![0; BLOCK];
    for (i, chunk) in raw.chunks_exact_mut(8).enumerate() {
        let word = n.wrapping_mul(0x9e3779b97f4a7c15) ^ (i as u64).wrapping_mul(0xbf58476d1ce4e5b9);
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    raw[..8].copy_from_slice(&n.to_le_bytes());
    raw[8] = 0;
    raw[9] = 255;
    raw
}

fn record(n: u64) -> Record {
    Record {
        ordinal: n,
        source_sequence: n * 3 + 1,
        elapsed_us: n * 100,
        direction: if n % 2 == 0 {
            Direction::Rx
        } else {
            Direction::Tx
        },
        boundary: Boundary::Stream,
        route: Route::Default,
        retain: false,
        mqtt_qos: None,
        bytes: Arc::from(payload(n)),
    }
}

fn verify(r: Record, n: u64) {
    assert_eq!(r, record(n), "record mismatch at ordinal {n}");
}

fn digest(path: &Path) -> [u8; 32] {
    let mut file = File::open(path).unwrap();
    let mut hash = Sha256::new();
    let mut buf = vec![0; MIB];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    hash.finalize().into()
}

fn percentile(sorted: &[Duration], percent: usize) -> f64 {
    let at = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
    sorted[at].as_secs_f64() * 1000.0
}

fn bench(mib: usize) {
    let dir = unique_dir();
    let path = dir.join("generated.jcap");
    let count = (mib * MIB / BLOCK) as u64;
    let stop = AtomicBool::new(false);

    let wall = Instant::now();
    let mut writer = Writer::create(&path, header()).unwrap();
    for n in 0..count {
        writer.append(&record(n)).unwrap();
    }
    assert_eq!(writer.finish().unwrap(), path);
    let write_time = wall.elapsed();
    let original = digest(&path);
    let original_len = fs::metadata(&path).unwrap().len();
    let wall = Instant::now();
    let mut reader = Reader::open(&path, &stop).unwrap();
    let index_time = wall.elapsed();
    assert_eq!(reader.status(), Status::Complete);
    assert_eq!(reader.count(), count);
    let wall = Instant::now();
    for n in 0..count {
        verify(reader.next_record().unwrap().unwrap(), n);
    }
    assert!(reader.next_record().unwrap().is_none());
    let read_time = wall.elapsed();

    // Deterministically distribute 100 seek targets across the complete
    // source (including first/last), report seek + read of target record.
    let mut samples = Vec::with_capacity(100);
    for i in 0..100u64 {
        let n = match i {
            0 => 0,
            1 => count - 1,
            _ => (i.wrapping_mul(0x9e3779b97f4a7c15) ^ (i << 17)) % count,
        };
        let now = Instant::now();
        reader.seek_record(n).unwrap();
        let r = reader.next_record().unwrap().unwrap();
        samples.push(now.elapsed());
        verify(r, n);
    }
    samples.sort_unstable();
    // Validate exact time seek as well; time is strictly increasing here.
    reader.seek_time((count / 2) * 100).unwrap();
    verify(reader.next_record().unwrap().unwrap(), count / 2);
    drop(reader);

    let cancelled = AtomicBool::new(false);
    let wall = Instant::now();
    let error = Reader::open_with_progress(&path, &cancelled, |done, total| {
        if done > 0 && done < total {
            cancelled.store(true, Ordering::Relaxed);
        }
    })
    .err()
    .expect("mid-index cancellation must be observed");
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    let cancel_time = wall.elapsed();
    assert_eq!(fs::metadata(&path).unwrap().len(), original_len);
    assert_eq!(
        digest(&path),
        original,
        "replay or cancellation modified capture"
    );

    println!(
        "JCAP {mib} MiB payload, block={} KiB, records={count}, file_bytes={original_len}",
        BLOCK / 1024
    );
    println!(
        "write+sync+publish {:.3}s {:.2} MiB/s; checksum/index {:.3}s {:.2} MiB/s; full exact reader verify {:.3}s {:.2} MiB/s",
        write_time.as_secs_f64(),
        mib as f64 / write_time.as_secs_f64(),
        index_time.as_secs_f64(),
        mib as f64 / index_time.as_secs_f64(),
        read_time.as_secs_f64(),
        mib as f64 / read_time.as_secs_f64()
    );
    println!(
        "100 seek + read target p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms; mid-index cancellation {:.3}ms wall from open",
        percentile(&samples, 50),
        percentile(&samples, 95),
        percentile(&samples, 99),
        percentile(&samples, 100),
        cancel_time.as_secs_f64() * 1000.0
    );
    println!(
        "all deterministic records and original SHA-256 preserved; no GUI/hardware measurement"
    );
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}

#[test]
#[ignore = "explicit 100 MiB generated offline performance baseline"]
fn capture_v2_100_mib() {
    bench(100);
}

#[test]
#[ignore = "explicit 1 GiB generated offline performance baseline"]
fn capture_v2_1_gib() {
    bench(1024);
}

// This child is not an independent workload. It can only write into a new
// fixture parent created by the test and marked with a unique token.
#[test]
#[ignore = "internal child of abrupt-process test only"]
fn abrupt_writer_child() {
    let Some(dir) = std::env::var_os(CHILD_PATH).map(PathBuf::from) else {
        return;
    };
    let token = std::env::var(CHILD_TOKEN).expect("missing fixture token");
    assert!(
        dir.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("janus-capture-perf-"))
    );
    assert_eq!(
        dir.parent().unwrap().canonicalize().unwrap(),
        std::env::temp_dir().canonicalize().unwrap()
    );
    assert!(!fs::symlink_metadata(&dir).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), token);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let mut writer = Writer::create(&dir.join("abrupt.jcap"), header()).unwrap();
    for n in 0..32 {
        writer.append(&record(n)).unwrap();
    }
    fs::write(dir.join("ready"), b"ready").unwrap();
    // The parent kills this process. No writer finish/abort or destructors.
    loop {
        thread::sleep(Duration::from_secs(1));
        std::hint::black_box(&writer);
    }
}

#[test]
#[ignore = "explicit child process termination fixture; no real capture data"]
fn abrupt_writer_leaves_only_recoverable_prefix() {
    let dir = unique_dir();
    let token = dir.file_name().unwrap().to_string_lossy().into_owned();
    fs::write(dir.join(MARKER), &token).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "abrupt_writer_child", "--ignored", "--nocapture"])
        .env(CHILD_PATH, &dir)
        .env(CHILD_TOKEN, &token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let ready = loop {
        if dir.join("ready").is_file() {
            break true;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(20));
    };
    // Terminate and reap before any assertions, including timeout.
    let killed = child.kill();
    let result = child.wait().unwrap();
    assert!(ready, "child did not finish generating fixture");
    killed.unwrap();
    assert!(!result.success(), "abrupt child returned normally");
    let final_path = dir.join("abrupt.jcap");
    let partial = dir.join("abrupt.jcap.partial");
    assert!(!final_path.exists());
    let original = digest(&partial);
    let stop = AtomicBool::new(false);
    let mut reader = Reader::open(&partial, &stop).unwrap();
    assert!(matches!(
        reader.status(),
        Status::RecoveredPrefix(RecoveryReason::Unfinished | RecoveryReason::Truncated)
    ));
    let count = reader.count();
    assert!((1..=32).contains(&count));
    for n in 0..count {
        verify(reader.next_record().unwrap().unwrap(), n);
    }
    assert!(reader.next_record().unwrap().is_none());
    drop(reader);
    assert_eq!(digest(&partial), original);
    println!(
        "abrupt writer terminated without footer; recovered {count}/32 exact records; original partial SHA-256 unchanged"
    );
    // No recursive deletion, only names owned by this particular fixture.
    for name in ["abrupt.jcap.partial", "ready", MARKER] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    fs::remove_dir(&dir).unwrap();
}
