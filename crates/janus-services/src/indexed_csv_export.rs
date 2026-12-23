//! Lossless selected-range CSV export from an opened, indexed plot source.
//! Preview is bounded independently from output; neither path rewrites the source.
use crate::{
    capture_export::{ExportFormat, destination, publish_limited},
    indexed_csv::{CsvAxis, CsvRow, CsvStats, IndexedCsv},
};
use std::{
    io::{self, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const MAX_PLOT_CSV_EXPORT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_PLOT_CSV_PREVIEW_ROWS: u64 = 1000;
pub const MAX_PLOT_CSV_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
const NS: u64 = 1_000_000_000;
const NUMERIC_X_SCALE: u64 = 1_000_000;

/// An immutable selection. Hold the original indexed reader, not a pathname;
/// reopening a modified file must not silently change the selected export.
#[derive(Clone, Debug)]
pub struct PlotCsvExport {
    source: Arc<IndexedCsv>,
    channels: Vec<(usize, i64)>,
    range: (i64, i64),
    include_stats: bool,
    display_axis: CsvAxis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlotCsvPreview {
    /// Complete CSV header, displayed data rows and optional exact stats footer.
    /// Never use this text as the full output when `truncated` is true.
    pub text: String,
    pub shown: u64,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlotCsvExportSummary {
    pub rows: u64,
    pub bytes: u64,
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("CSV export canceled.".into())
    } else {
        Ok(())
    }
}
fn io_error(error: impl ToString) -> io::Error {
    io::Error::other(error.to_string())
}

fn raw_range(extent: (i64, i64), range: (i64, i64), delta: i64) -> Option<(i64, i64)> {
    // Shift using widened integers; clamping before converting preserves an
    // endpoint at i64::MIN/MAX without wrap or false inclusion.
    let start = (i128::from(range.0) - i128::from(delta)).max(i128::from(extent.0));
    let end = (i128::from(range.1) - i128::from(delta)).min(i128::from(extent.1));
    (start < end).then(|| (start as i64, end as i64))
}

fn includes(range: (i64, i64), x: i64, delta: i64) -> bool {
    let shifted = i128::from(x) + i128::from(delta);
    i128::from(range.0) <= shifted && shifted < i128::from(range.1)
}

fn field(out: &mut impl Write, value: &str, always_quote: bool) -> io::Result<()> {
    if !always_quote && !value.contains([',', '"', '\r', '\n']) {
        return out.write_all(value.as_bytes());
    }
    out.write_all(b"\"")?;
    // Emit escaped quotes incrementally, not another copy of a long field.
    for part in value.split_inclusive('"') {
        out.write_all(part.as_bytes())?;
        if part.ends_with('"') {
            out.write_all(b"\"")?;
        }
    }
    out.write_all(b"\"")
}

fn numeric_x_display(x: i64) -> String {
    let magnitude = x.unsigned_abs();
    let whole = magnitude / NUMERIC_X_SCALE;
    let decimals = magnitude % NUMERIC_X_SCALE;
    let sign = if x < 0 { "-" } else { "" };
    if decimals == 0 {
        format!("{sign}{whole}")
    } else {
        let fraction = format!("{decimals:06}");
        format!("{sign}{whole}.{}", fraction.trim_end_matches('0'))
    }
}

fn generated_x(axis: &CsvAxis, x: i64) -> String {
    match axis {
        CsvAxis::Index => x.to_string(),
        CsvAxis::Regular { hz } => (x as f64 / hz).to_string(),
        CsvAxis::Numeric { .. } => numeric_x_display(x),
        CsvAxis::Time { .. } => format!(
            "{}{}.{:09}",
            if x < 0 { "-" } else { "" },
            x.unsigned_abs() / NS,
            x.unsigned_abs() % NS,
        ),
    }
}

fn stats_footer(out: &mut impl Write, stats: &[CsvStats]) -> io::Result<()> {
    for (metric, label) in ["# Count", "# Min", "# Max", "# Mean", "# Diff"]
        .iter()
        .enumerate()
    {
        out.write_all(label.as_bytes())?;
        for stat in stats {
            out.write_all(b",")?;
            if metric == 0 {
                write!(out, "{}", stat.n)?;
            } else if stat.n != 0 {
                write!(
                    out,
                    "{}",
                    [stat.min, stat.max, stat.mean, stat.max - stat.min][metric - 1]
                )?;
            }
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// Appends only within the byte budget. If a partial row would overflow, the
/// caller rolls back to its previous row boundary; invalid CSV is never shown.
struct PreviewBuffer<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
    overflow: bool,
}
impl Write for PreviewBuffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.overflow = true;
            return Err(io::Error::other("CSV preview byte limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PlotCsvExport {
    pub fn new(
        source: Arc<IndexedCsv>,
        channels: Vec<(usize, i64)>,
        range: (i64, i64),
        include_stats: bool,
    ) -> Result<Self, String> {
        if channels.is_empty()
            || channels.len() > 4
            || range.0 >= range.1
            || channels.iter().enumerate().any(|(i, (col, _))| {
                *col >= source.metadata().names.len()
                    || channels[..i].iter().any(|(earlier, _)| earlier == col)
            })
        {
            return Err("Invalid indexed CSV export selection.".into());
        }
        let display_axis = source.metadata().axis.clone();
        Ok(Self {
            source,
            channels,
            range,
            include_stats,
            display_axis,
        })
    }

    /// Index and regular axes use the same original row ticks. A change to
    /// the displayed sampling rate never re-indexes or alters the source.
    pub fn with_rate_override(mut self, rate: Option<f64>) -> Result<Self, String> {
        if !matches!(
            &self.source.metadata().axis,
            CsvAxis::Index | CsvAxis::Regular { .. }
        ) || rate.is_some_and(|hz| !hz.is_finite() || hz <= 0. || !(10_000.0 / hz).is_finite())
        {
            return Err("Invalid CSV display sampling rate.".into());
        }
        self.display_axis = match rate {
            Some(hz) => CsvAxis::Regular { hz },
            None => CsvAxis::Index,
        };
        Ok(self)
    }

    /// Sorted and merged union; disjoint shifted intervals are not scanned.
    /// Underlying records remain in original order (including duplicate X).
    fn ranges(&self) -> Vec<(i64, i64)> {
        let extent = self.source.metadata().extent;
        let mut intervals: Vec<_> = self
            .channels
            .iter()
            .filter_map(|&(_, delta)| raw_range(extent, self.range, delta))
            .collect();
        intervals.sort_unstable();
        let mut union: Vec<(i64, i64)> = Vec::new();
        for (lo, hi) in intervals {
            if let Some(end) = union.last_mut().filter(|last| lo <= last.1) {
                end.1 = end.1.max(hi);
            } else {
                union.push((lo, hi));
            }
        }
        union
    }

    fn header(&self, out: &mut impl Write) -> io::Result<()> {
        let meta = self.source.metadata();
        let axis = match &self.display_axis {
            CsvAxis::Time { unix: true, .. } => "Timestamp",
            CsvAxis::Time { .. } | CsvAxis::Regular { .. } => "Time",
            CsvAxis::Index => "Index",
            CsvAxis::Numeric { name } => name,
        };
        field(
            out,
            meta.source_x.as_deref().unwrap_or(axis),
            matches!(&self.display_axis, CsvAxis::Numeric { .. }),
        )?;
        for &(column, _) in &self.channels {
            out.write_all(b",")?;
            field(out, &meta.names[column], true)?;
        }
        out.write_all(b"\n")
    }

    fn row(&self, out: &mut impl Write, row: &CsvRow) -> io::Result<()> {
        let meta = self.source.metadata();
        if let Some(raw) = &row.raw_x {
            field(out, raw, false)?;
        } else if meta.source_x.is_some() {
            // Never substitute a formatted axis coordinate for an explicit raw X.
            return Err(io_error("CSV raw X field is missing."));
        } else {
            out.write_all(generated_x(&self.display_axis, row.x).as_bytes())?;
        }
        for &(column, delta) in &self.channels {
            out.write_all(b",")?;
            if includes(self.range, row.x, delta) {
                let value = row
                    .values
                    .get(column)
                    .ok_or_else(|| io_error("CSV export column is missing."))?;
                if let Some(value) = value {
                    write!(out, "{value}")?;
                }
            }
        }
        out.write_all(b"\n")
    }

    // Use one exact original-value statistics query for both preview and file
    // output. This also keeps floating-point aggregation order identical.
    fn exact_stats(&self, cancel: &AtomicBool) -> Result<Vec<CsvStats>, String> {
        let mut stats = Vec::with_capacity(self.channels.len());
        for &(col, delta) in &self.channels {
            check_cancel(cancel)?;
            let stat =
                if let Some(range) = raw_range(self.source.metadata().extent, self.range, delta) {
                    self.source
                        .query(&[col], range, 1, cancel)?
                        .first()
                        .ok_or("CSV range statistics unavailable.")?
                        .stats
                } else {
                    CsvStats::default()
                };
            stats.push(stat);
        }
        Ok(stats)
    }

    /// First at most 1,000 complete data rows and 2 MiB of UTF-8 text. If
    /// requested, stats describe the *entire* frozen selection, not the prefix.
    pub fn preview(&self, cancel: &AtomicBool) -> Result<PlotCsvPreview, String> {
        self.preview_with_limits(
            cancel,
            MAX_PLOT_CSV_PREVIEW_ROWS,
            MAX_PLOT_CSV_PREVIEW_BYTES,
        )
    }

    fn preview_with_limits(
        &self,
        cancel: &AtomicBool,
        max_rows: u64,
        max_bytes: usize,
    ) -> Result<PlotCsvPreview, String> {
        check_cancel(cancel)?;
        self.source.verify_current(cancel)?;
        let mut footer = Vec::new();
        if self.include_stats {
            stats_footer(&mut footer, &self.exact_stats(cancel)?).map_err(|e| e.to_string())?;
        }
        if footer.len() > max_bytes {
            return Err(
                "CSV statistics exceed the preview byte limit; save the full selection instead."
                    .into(),
            );
        }
        let data_budget = max_bytes - footer.len();
        let mut bytes = Vec::new();
        self.header(&mut PreviewBuffer {
            bytes: &mut bytes,
            limit: data_budget,
            overflow: false,
        })
        .map_err(|_| {
            "CSV header exceeds the preview byte limit; save the full selection instead."
                .to_string()
        })?;
        let mut shown = 0;
        let mut truncated = false;
        for range in self.ranges() {
            self.source.visit_rows_while(range, cancel, |row| {
                if shown >= max_rows {
                    truncated = true;
                    return Ok(false);
                }
                let before = bytes.len();
                let mut out = PreviewBuffer {
                    bytes: &mut bytes,
                    limit: data_budget,
                    overflow: false,
                };
                match self.row(&mut out, &row) {
                    Ok(()) => shown += 1,
                    Err(_) if out.overflow => {
                        bytes.truncate(before);
                        truncated = true;
                        return Ok(false);
                    }
                    Err(e) => return Err(e.to_string()),
                }
                Ok(true)
            })?;
            if truncated {
                break;
            }
        }
        // visit_rows_while verifies the whole last block before returning the
        // prefix, so a changed block cannot leak partially validated rows.
        self.source.verify_current(cancel)?;
        check_cancel(cancel)?;
        bytes.extend_from_slice(&footer);
        let text =
            String::from_utf8(bytes).map_err(|_| "CSV preview encoding failed.".to_string())?;
        Ok(PlotCsvPreview {
            text,
            shown,
            truncated,
        })
    }

    /// Stream the entire selection to a new `.csv` pathname. The old source,
    /// preview and any pre-existing/racing output remain unchanged.
    pub fn write(&self, path: &Path, cancel: &AtomicBool) -> Result<PlotCsvExportSummary, String> {
        self.write_with_limit(path, cancel, MAX_PLOT_CSV_EXPORT_BYTES)
    }

    fn write_with_limit(
        &self,
        path: &Path,
        cancel: &AtomicBool,
        max_bytes: u64,
    ) -> Result<PlotCsvExportSummary, String> {
        check_cancel(cancel)?;
        self.source.verify_current(cancel)?;
        let parent = destination(path, ExportFormat::Csv).map_err(|e| e.to_string())?;
        let stats = if self.include_stats {
            self.exact_stats(cancel)?
        } else {
            vec![]
        };
        publish_limited(
            path,
            &parent,
            cancel,
            max_bytes,
            "indexed CSV export exceeds 4 GiB output limit",
            |out| {
                let mut count = 0;
                self.header(out)?;
                for range in self.ranges() {
                    self.source
                        .visit_rows(range, cancel, |row| {
                            check_cancel(cancel)?;
                            self.row(out, &row).map_err(|e| e.to_string())?;
                            count += 1;
                            Ok(())
                        })
                        .map_err(io_error)?;
                }
                if self.include_stats {
                    stats_footer(out, &stats)?;
                }
                check_cancel(cancel).map_err(io_error)?;
                Ok(PlotCsvExportSummary {
                    rows: count,
                    bytes: max_bytes - out.remaining(),
                })
            },
            || self.source.verify_current(cancel).map_err(io_error),
        )
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexed_csv::CsvOptions;
    use std::{fs, path::PathBuf, sync::atomic::AtomicU64};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        dir: PathBuf,
        path: PathBuf,
        source: Arc<IndexedCsv>,
    }
    impl Fixture {
        fn open(text: &str, options: CsvOptions) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "janus-indexed-export-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            let path = dir.join("source.csv");
            fs::write(&path, text).unwrap();
            let source = Arc::new(
                IndexedCsv::open(&path, &options, &AtomicBool::new(false), |_, _| {}).unwrap(),
            );
            Self { dir, path, source }
        }
        fn cleanup(self) {
            drop(self.source);
            fs::remove_file(&self.path).unwrap();
            fs::remove_dir(self.dir).unwrap();
        }
    }
    fn numeric_options() -> CsvOptions {
        CsvOptions {
            time_column: Some(0),
            numeric_x: true,
            ..Default::default()
        }
    }
    #[test]
    fn exact_raw_x_duplicates_shifted_union_order_missing_zero_and_stats() {
        let text = "X,A,B\n\" 1e0 \",0,10\n1,2,\n2,3,20\n3,,30\n4,5,40\n";
        let f = Fixture::open(text, numeric_options());
        let stop = AtomicBool::new(false);
        let request = PlotCsvExport::new(
            f.source.clone(),
            vec![(0, 1_000_000), (1, -1_000_000)],
            (2_000_000, 4_000_000),
            true,
        )
        .unwrap();
        let preview = request.preview(&stop).unwrap();
        assert_eq!(preview.shown, 5);
        assert!(!preview.truncated);
        let expected = "\"X\",\"A\",\"B\"\n 1e0 ,0,\n1,2,\n2,3,\n3,,30\n4,,40\n# Count,3,2\n# Min,0,30\n# Max,3,40\n";
        assert!(preview.text.starts_with(expected), "{}", preview.text);
        assert!(preview.text.ends_with("# Diff,3,10\n"));
        let out = f.dir.join("saved.csv");
        let summary = request.write(&out, &stop).unwrap();
        let written = fs::read_to_string(&out).unwrap();
        assert_eq!(summary.rows, 5);
        assert_eq!(summary.bytes, written.len() as u64);
        assert_eq!(written, preview.text);
        assert!(written.starts_with(expected));
        assert_eq!(fs::read_to_string(&f.path).unwrap(), text);
        fs::remove_file(out).unwrap();
        drop(request);
        f.cleanup();
    }
    #[test]
    fn preview_truncates_complete_rows_and_full_save_is_not_preview() {
        let mut text = String::from("A\n");
        for n in 0..1001 {
            text.push_str(&format!("{n}\n"));
        }
        let f = Fixture::open(
            &text,
            CsvOptions {
                rate: None,
                ..Default::default()
            },
        );
        let stop = AtomicBool::new(false);
        let request = PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 1001), true).unwrap();
        let preview = request.preview(&stop).unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.shown, 1000);
        assert!(preview.text.contains("# Count,1001\n"));
        assert!(!preview.text.contains("\n1000,1000\n"));
        let out = f.dir.join("full.csv");
        assert_eq!(request.write(&out, &stop).unwrap().rows, 1001);
        assert!(
            fs::read_to_string(&out)
                .unwrap()
                .contains("\n1000,1000\n# Count,1001\n")
        );
        fs::remove_file(out).unwrap();
        drop(request);
        f.cleanup();
    }
    #[test]
    fn overlarge_first_row_is_not_a_partial_csv_row_and_can_still_be_saved() {
        let text = format!("X,A\n{}1,0\n", " ".repeat(80));
        let f = Fixture::open(&text, numeric_options());
        let stop = AtomicBool::new(false);
        let request =
            PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 2_000_000), false).unwrap();
        let preview = request.preview_with_limits(&stop, 100, 32).unwrap();
        assert_eq!(preview.shown, 0);
        assert!(preview.truncated);
        assert_eq!(preview.text, "\"X\",\"A\"\n");
        let out = f.dir.join("full.csv");
        assert_eq!(request.write(&out, &stop).unwrap().rows, 1);
        assert!(
            fs::read_to_string(&out)
                .unwrap()
                .ends_with(&format!("{}1,0\n", " ".repeat(80)))
        );
        assert!(request.preview_with_limits(&stop, 100, 2).is_err());
        fs::remove_file(out).unwrap();
        drop(request);
        f.cleanup();
    }
    #[test]
    fn destination_collision_cancellation_and_bounded_failure_never_publish() {
        let text = "A\n1\n2\n3\n";
        let f = Fixture::open(
            text,
            CsvOptions {
                rate: None,
                ..Default::default()
            },
        );
        let stop = AtomicBool::new(false);
        let request = PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 3), false).unwrap();
        let out = f.dir.join("existing.csv");
        fs::write(&out, b"keep").unwrap();
        assert!(request.write(&out, &stop).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"keep");
        assert!(request.write(&f.path, &stop).is_err());
        assert_eq!(fs::read_to_string(&f.path).unwrap(), text);
        let new = f.dir.join("new.csv");
        assert!(request.write_with_limit(&new, &stop, 11).is_err());
        assert!(!new.exists());
        stop.store(true, Ordering::Release);
        assert!(request.preview(&stop).is_err());
        assert!(request.write(&new, &stop).is_err());
        assert!(!new.exists());
        assert_eq!(fs::read_dir(&f.dir).unwrap().count(), 2);
        fs::remove_file(out).unwrap();
        drop(request);
        f.cleanup();
    }
    #[test]
    fn generated_x_uses_frozen_display_rate_override_and_explicit_axis_is_unchanged() {
        let f = Fixture::open("A\n1\n2\n3\n", CsvOptions::default());
        let stop = AtomicBool::new(false);
        let request = PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 3), false).unwrap();
        assert_eq!(
            request.preview(&stop).unwrap().text,
            "Time,\"A\"\n0,1\n0.04,2\n0.08,3\n"
        );
        let as_index = request.clone().with_rate_override(None).unwrap();
        assert_eq!(
            as_index.preview(&stop).unwrap().text,
            "Index,\"A\"\n0,1\n1,2\n2,3\n"
        );
        let faster = request.clone().with_rate_override(Some(50.)).unwrap();
        assert_eq!(
            faster.preview(&stop).unwrap().text,
            "Time,\"A\"\n0,1\n0.02,2\n0.04,3\n"
        );
        assert!(request.clone().with_rate_override(Some(f64::NAN)).is_err());
        let path = f.dir.join("rate.csv");
        faster.write(&path, &stop).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            faster.preview(&stop).unwrap().text
        );
        fs::remove_file(&path).unwrap();
        drop(request);
        drop(as_index);
        drop(faster);
        f.cleanup();
        let f = Fixture::open("X,A\n1e0,7\n", numeric_options());
        let request =
            PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 2_000_000), false).unwrap();
        assert!(request.clone().with_rate_override(Some(25.)).is_err());
        assert_eq!(request.preview(&stop).unwrap().text, "\"X\",\"A\"\n1e0,7\n");
        drop(request);
        f.cleanup();
    }
    #[test]
    fn widened_range_and_half_open_endpoint_are_checked() {
        assert_eq!(raw_range((-9, 9), (i64::MIN, i64::MIN + 9), i64::MAX), None);
        assert_eq!(
            raw_range((-9, 9), (i64::MAX - 9, i64::MAX), i64::MAX),
            Some((-9, 0))
        );
        assert!(!includes((i64::MAX - 9, i64::MAX), 0, i64::MAX));
        assert!(includes((i64::MAX - 9, i64::MAX), -1, i64::MAX));
        assert_eq!(
            generated_x(
                &CsvAxis::Time {
                    unix: false,
                    quantum: 1
                },
                -1
            ),
            "-0.000000001"
        );
        assert_eq!(
            generated_x(&CsvAxis::Numeric { name: "X".into() }, -1),
            "-0.000001"
        );
    }
    #[cfg(unix)]
    #[test]
    fn retained_source_change_refuses_export_without_final_or_temp() {
        let f = Fixture::open(
            "A\n1\n2\n",
            CsvOptions {
                rate: None,
                ..Default::default()
            },
        );
        let stop = AtomicBool::new(false);
        let request = PlotCsvExport::new(f.source.clone(), vec![(0, 0)], (0, 2), false).unwrap();
        fs::write(&f.path, "A\n3\n4\n5\n").unwrap();
        let out = f.dir.join("new.csv");
        assert!(request.preview(&stop).is_err());
        assert!(request.write(&out, &stop).is_err());
        assert!(!out.exists());
        assert_eq!(fs::read_dir(&f.dir).unwrap().count(), 1);
        drop(request);
        f.cleanup();
    }
}
