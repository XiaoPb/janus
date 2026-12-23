//! Opt-in deterministic disk fixture; normal tests do not generate large files.
//! Set JANUS_INDEXED_CSV_PERF_MIB=100 or 1024 and run with --ignored --nocapture.
//! Results include the OS page cache; not sustained hardware/disk benchmarks.
use janus_services::{
    indexed_csv::{CsvOptions, IndexedCsv},
    indexed_csv_export::PlotCsvExport,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const FRACTION: i64 = 123456;
fn tick(row: u64) -> i64 {
    row as i64 * 1_000_000 + FRACTION
}
fn raw_x(row: u64) -> String {
    format!("{row:014}.{FRACTION:06}")
}
fn values(row: u64) -> [i64; 4] {
    [
        (row % 1000) as i64 - 500,
        (row % 200) as i64,
        -1_000_000 + (row % 2_000_000) as i64,
        (row % 17) as i64,
    ]
}
fn line(row: u64) -> String {
    let [a, b, c, d] = values(row);
    format!("{row:014}.{FRACTION:06},{a:+025},{b:+025},{c:+025},{d:+025}\n")
}
struct Fixture {
    dir: PathBuf,
    source: PathBuf,
    export: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "janus-indexed-csv-perf-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        Self {
            source: dir.join("generated.csv"),
            export: dir.join("selected-range.csv"),
            dir,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only the two expressly owned generated files; never recurse.
        let _ = fs::remove_file(&self.source);
        let _ = fs::remove_file(&self.export);
        let _ = fs::remove_dir(&self.dir);
    }
}
fn digest(path: &Path) -> [u8; 32] {
    let mut f = File::open(path).unwrap();
    let mut h = Sha256::new();
    let mut b = vec![0; 1024 * 1024];
    loop {
        let n = f.read(&mut b).unwrap();
        if n == 0 {
            break;
        }
        h.update(&b[..n]);
    }
    h.finalize().into()
}
fn hex(h: [u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}
fn percentile(samples: &mut [f64], p: usize) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[(samples.len() - 1) * p / 100]
}
fn check_nearest(source: &IndexedCsv, row: u64, c: &AtomicBool) {
    let actual = source.nearest(tick(row), c).unwrap().unwrap();
    assert_eq!(actual.row, row);
    assert_eq!(actual.x, tick(row));
    assert_eq!(actual.raw_x.as_deref(), Some(raw_x(row).as_str()));
    assert_eq!(actual.values, values(row).map(|x| Some(x as f64)));
}
#[test]
#[ignore = "opt-in 100 MiB or 1 GiB generated source and timed exact operations"]
fn indexed_csv_large_file_perf() {
    let Ok(mib) = std::env::var("JANUS_INDEXED_CSV_PERF_MIB") else {
        eprintln!("No large fixture generated; set JANUS_INDEXED_CSV_PERF_MIB=100 or 1024.");
        return;
    };
    let mib: u64 = mib.parse().unwrap();
    assert!(matches!(mib, 100 | 1024));
    let fixture = Fixture::new();
    let target = mib * 1024 * 1024;
    let header = b"X,A,B,C,D\n";
    let row_bytes = line(0).len() as u64;
    let rows = (target - header.len() as u64) / row_bytes;
    assert!(rows < 10_000_000);
    let start = Instant::now();
    let mut writer = BufWriter::with_capacity(
        1024 * 1024,
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&fixture.source)
            .unwrap(),
    );
    let mut hash = Sha256::new();
    writer.write_all(header).unwrap();
    hash.update(header);
    for row in 0..rows {
        let text = line(row);
        assert_eq!(text.len() as u64, row_bytes);
        writer.write_all(text.as_bytes()).unwrap();
        hash.update(text.as_bytes());
    }
    writer.flush().unwrap();
    writer.get_ref().sync_all().unwrap();
    drop(writer);
    let expected_hash: [u8; 32] = hash.finalize().into();
    let bytes = fs::metadata(&fixture.source).unwrap().len();
    assert_eq!(bytes, header.len() as u64 + rows * row_bytes);
    println!(
        "size_mib={mib} bytes={bytes} rows={rows} row_bytes={row_bytes} sha256={} generation_sync_ms={:.3}",
        hex(expected_hash),
        start.elapsed().as_secs_f64() * 1000.
    );
    let options = CsvOptions {
        numeric_x: true,
        time_column: Some(0),
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let source = Arc::new(IndexedCsv::open(&fixture.source, &options, &cancel, |_, _| {}).unwrap());
    println!("index_ms={:.3}", start.elapsed().as_secs_f64() * 1000.);
    let meta = source.metadata();
    assert_eq!(meta.rows, rows);
    assert_eq!(meta.extent, (tick(0), tick(rows - 1) + 1));
    assert_eq!(meta.names, ["A", "B", "C", "D"]);
    let start = Instant::now();
    let overview = source
        .query(&[0, 1, 2, 3], meta.extent, 1024, &cancel)
        .unwrap();
    let overview_ms = start.elapsed().as_secs_f64() * 1000.;
    assert!(
        overview
            .iter()
            .all(|t| t.stats.n == rows && t.points.len() <= 4096)
    );
    assert_eq!(
        (overview[0].stats.min, overview[0].stats.max),
        (-500., 499.)
    );
    assert_eq!((overview[1].stats.min, overview[1].stats.max), (0., 199.));
    println!(
        "overview_1024x4_ms={overview_ms:.3} points={:?}",
        overview.iter().map(|t| t.points.len()).collect::<Vec<_>>()
    );
    let mut timings = Vec::new();
    let mut seed = 0x31415926u64;
    for _ in 0..100 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let row = (seed >> 16) % rows;
        let start = Instant::now();
        check_nearest(&source, row, &cancel);
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let p50 = percentile(&mut timings, 50);
    let p95 = percentile(&mut timings, 95);
    println!("representative_nearest_100_p50_ms={p50:.3} p95_ms={p95:.3}");
    let middle = rows / 2;
    check_nearest(&source, middle, &cancel);
    let mut warm = vec![];
    for _ in 0..100 {
        let start = Instant::now();
        check_nearest(&source, middle, &cancel);
        warm.push(start.elapsed().as_secs_f64() * 1000.);
    }
    println!(
        "same_block_nearest_100_p95_ms={:.3}",
        percentile(&mut warm, 95)
    );
    check_nearest(&source, 0, &cancel);
    check_nearest(&source, rows - 1, &cancel);
    let lo = rows / 3;
    let hi = (lo + 10_000).min(rows);
    let start = Instant::now();
    let sub = source
        .query(&[0, 1, 2, 3], (tick(lo), tick(hi)), 128, &cancel)
        .unwrap();
    println!(
        "subrange_10000_stats_and_envelope_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.
    );
    for (i, trace) in sub.iter().enumerate() {
        let mut sum = 0i64;
        let mut min = i64::MAX;
        let mut max = i64::MIN;
        for n in lo..hi {
            let v = values(n)[i];
            sum += v;
            min = min.min(v);
            max = max.max(v);
        }
        assert_eq!(trace.stats.n, hi - lo);
        assert_eq!((trace.stats.min, trace.stats.max), (min as f64, max as f64));
        assert!((trace.stats.mean - sum as f64 / (hi - lo) as f64).abs() < 1e-6);
    }
    let export_hi = (lo + 100_000).min(rows);
    let plan = PlotCsvExport::new(
        Arc::clone(&source),
        vec![(0, 0), (1, 0), (2, 0), (3, 0)],
        (tick(lo), tick(export_hi)),
        false,
    )
    .unwrap();
    let start = Instant::now();
    let preview = plan.preview(&cancel).unwrap();
    println!(
        "export_preview_ms={:.3} shown={} truncated={}",
        start.elapsed().as_secs_f64() * 1000.,
        preview.shown,
        preview.truncated
    );
    assert_eq!(preview.shown, 1000);
    assert!(preview.truncated);
    let start = Instant::now();
    let result = plan.write(&fixture.export, &cancel).unwrap();
    println!(
        "export_100000_ms={:.3} rows={} bytes={}",
        start.elapsed().as_secs_f64() * 1000.,
        result.rows,
        result.bytes
    );
    assert_eq!(result.rows, export_hi - lo);
    assert_eq!(result.bytes, fs::metadata(&fixture.export).unwrap().len());
    let mut output = BufReader::new(File::open(&fixture.export).unwrap()).lines();
    assert!(output.next().unwrap().unwrap().contains('X'));
    let first = output.next().unwrap().unwrap();
    assert!(first.starts_with(&raw_x(lo)));
    let last = output.last().unwrap().unwrap();
    assert!(last.starts_with(&raw_x(export_hi - 1)));
    drop(plan);
    drop(source);
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let interrupted = IndexedCsv::open(&fixture.source, &options, &cancel, |processed, _| {
        if processed >= 1024 * 1024 {
            cancel.store(true, Ordering::Release)
        }
    });
    assert!(interrupted.is_err());
    println!(
        "canceled_index_elapsed_from_open_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.
    );
    assert_eq!(digest(&fixture.source), expected_hash);
    println!("source_unchanged=true exact_nearest_and_stats=true");
}
