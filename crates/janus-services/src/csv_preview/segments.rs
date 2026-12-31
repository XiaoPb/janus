//! Bounded, read-only segment index for existing plot recordings. It stores byte
//! ranges, not values, and uses the same strict CSV quote/CRLF grammar as the
//! plot parser. One selected segment is read at a time; no source file is split
//! on disk or modified.
use super::*;
use std::{
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

const MAX_SEGMENT_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_SEGMENTS: usize = 4096;
const MAX_HEAD_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvSegment {
    /// One-based data record, excluding the metadata and header.
    pub first_record: u64,
    pub records: u64,
    start: u64,
    end: u64,
}

#[derive(Clone, Debug)]
pub struct CsvSegments {
    pub segments: Vec<CsvSegment>,
    pub skip: usize,
    pub header: bool,
    path: PathBuf,
    identity: FileIdentity,
    prefix_end: u64,
    resolved_header: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    size: u64,
    modified: SystemTime,
}

fn identity(file: &File) -> Result<FileIdentity, String> {
    let info = file
        .metadata()
        .map_err(|_| "Could not inspect the selected CSV file.")?;
    Ok(FileIdentity {
        size: info.len(),
        modified: info
            .modified()
            .map_err(|_| "Could not inspect the CSV modification time.")?,
    })
}

impl CsvSegments {
    pub fn resolved_header(&self) -> Option<&[String]> {
        self.resolved_header.as_deref()
    }

    pub fn verify_current(&self) -> Result<(), String> {
        let file = open_local_filtered(&self.path, None)?;
        if identity(&file)? != self.identity {
            return Err("CSV file changed since indexing; select it again.".into());
        }
        Ok(())
    }
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("CSV segment loading canceled.".into())
    } else {
        Ok(())
    }
}

/// Obtain only the first five complete physical lines for ordinary header
/// detection. Large inputs never enter the GUI's in-memory preview directly.
pub fn read_plot_csv_head(path: &Path) -> Result<String, String> {
    let file = open_local_filtered(path, None)?;
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    let mut lines = 0;
    while lines < 5 {
        let buffer = reader
            .fill_buf()
            .map_err(|_| "Could not read the selected CSV file.")?;
        if buffer.is_empty() {
            break;
        }
        let take = buffer
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buffer.len(), |n| {
                lines += 1;
                n + 1
            });
        if bytes.len() + take > MAX_HEAD_BYTES {
            return Err("CSV header preview exceeds 256 KiB.".into());
        }
        bytes.extend_from_slice(&buffer[..take]);
        reader.consume(take);
    }
    decode(bytes)
}

fn decode(mut bytes: Vec<u8>) -> Result<String, String> {
    if bytes.contains(&0) {
        return Err("CSV files cannot contain NUL bytes.".into());
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| "CSV preview requires UTF-8.".into())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Start,
    Unquoted,
    Quoted,
    AfterQuote,
}

struct IndexBuilder {
    has_header: bool,
    prefix_end: u64,
    header_cells: usize,
    width: Option<usize>,
    data_records: u64,
    segments: Vec<CsvSegment>,
    segment_cells: usize,
}

impl IndexBuilder {
    fn new(header: bool, prefix_end: u64, width: Option<usize>) -> Self {
        Self {
            has_header: header,
            prefix_end,
            header_cells: 0,
            width,
            data_records: 0,
            segments: vec![],
            segment_cells: 0,
        }
    }

    fn record(
        &mut self,
        start: u64,
        end: u64,
        cells: usize,
        last_value: usize,
    ) -> Result<(), String> {
        if cells > MAX_PLOT_COLUMNS {
            return Err(format!(
                "CSV data record {} exceeds {} columns.",
                self.data_records + 1,
                MAX_PLOT_COLUMNS
            ));
        }
        if self.has_header {
            self.has_header = false;
            self.prefix_end = end;
            self.header_cells = cells.max(self.width.unwrap_or(cells));
            self.width.get_or_insert(cells);
            if self.prefix_end >= MAX_PLOT_CSV_BYTES as u64 {
                return Err("CSV metadata and header exceed the segment budget.".into());
            }
            return Ok(());
        }
        let expected = *self.width.get_or_insert(cells);
        if expected != cells && (self.header_cells == 0 || last_value > expected) {
            return Err(format!(
                "CSV data record {}: expected {expected} columns, found {cells}.",
                self.data_records + 1
            ));
        }
        let cells = cells.max(expected);
        let record_bytes = end - start;
        if self.prefix_end + record_bytes > MAX_PLOT_CSV_BYTES as u64
            || self.header_cells + cells > MAX_PLOT_CELLS
        {
            return Err(format!(
                "CSV data record {} cannot fit in one segment.",
                self.data_records + 1
            ));
        }
        let split = self.segments.last().is_none_or(|part| {
            part.records >= MAX_PLOT_ROWS as u64
                || self.header_cells + self.segment_cells + cells > MAX_PLOT_CELLS
                || self.prefix_end + end - part.start > MAX_PLOT_CSV_BYTES as u64
        });
        if split {
            if self.segments.len() >= MAX_INDEX_SEGMENTS {
                return Err("CSV segment count exceeds the index limit.".into());
            }
            self.segments.push(CsvSegment {
                first_record: self.data_records + 1,
                records: 0,
                start,
                end: start,
            });
            self.segment_cells = 0;
        }
        let part = self.segments.last_mut().expect("segment allocated");
        part.end = end;
        part.records += 1;
        self.segment_cells += cells;
        self.data_records += 1;
        Ok(())
    }
}

/// Index a local old recording without allocating or retaining the full file.
/// This maintenance path covers the old 64 MiB recorder segments; larger
/// arbitrary datasets need a streaming plot backend rather than bigger heaps.
pub fn index_plot_csv(
    path: &Path,
    skip: usize,
    header: bool,
    cancel: &AtomicBool,
) -> Result<CsvSegments, String> {
    check_cancel(cancel)?;
    let file = open_local_filtered(path, None)?;
    let initial = identity(&file)?;
    if initial.size > MAX_SEGMENT_SOURCE_BYTES {
        return Err("CSV segment indexing supports files up to 64 MiB.".into());
    }
    let path = fs::canonicalize(path).map_err(|_| "Could not resolve the selected CSV file.")?;
    let mut reader = BufReader::new(file);
    let resolved_header = if header {
        Some(crate::indexed_csv::plot_segment_header(
            &mut reader,
            skip,
            cancel,
            initial.size,
        )?)
    } else {
        None
    };
    let mut offset = 0u64;
    if reader
        .fill_buf()
        .map_err(|_| "Could not read the selected CSV file.")?
        .starts_with(b"\xef\xbb\xbf")
    {
        reader.consume(3);
        offset = 3;
    }
    let mut remaining_skip = skip;
    let mut record_start = offset;
    let mut builder = IndexBuilder::new(header, offset, resolved_header.as_ref().map(Vec::len));
    let mut field = Field::Start;
    let mut cells = 1usize;
    // Width screening must not rewrite source bytes or split quoted records.
    // A doubled quote contributes one value byte, an empty quoted field none.
    let mut last_value = 0;
    let mut after_cr = false;
    let mut buffer = [0u8; 32 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = reader
            .read(&mut buffer)
            .map_err(|_| "Could not read the selected CSV file.")?;
        if n == 0 {
            break;
        }
        for &byte in &buffer[..n] {
            if offset >= initial.size {
                return Err("CSV file changed while indexing; select it again.".into());
            }
            if byte == 0 {
                return Err("CSV files cannot contain NUL bytes.".into());
            }
            if remaining_skip > 0 {
                offset += 1;
                if offset >= MAX_PLOT_CSV_BYTES as u64 {
                    return Err("CSV metadata exceeds the segment budget.".into());
                }
                if byte == b'\n' {
                    remaining_skip -= 1;
                    if remaining_skip == 0 {
                        record_start = offset;
                        builder.prefix_end = offset;
                    }
                }
                continue;
            }
            // CRLF must be a single record terminator even across read chunks.
            if after_cr {
                if byte == b'\n' {
                    offset += 1;
                }
                builder.record(record_start, offset, cells, last_value)?;
                last_value = 0;
                record_start = offset;
                cells = 1;
                field = Field::Start;
                after_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            offset += 1;
            match (field, byte) {
                (Field::Quoted, b'"') => field = Field::AfterQuote,
                (Field::Quoted, _) => last_value = cells,
                (Field::AfterQuote, b'"') => {
                    last_value = cells;
                    field = Field::Quoted;
                }
                (_, b',') => {
                    cells += 1;
                    if cells > MAX_PLOT_COLUMNS {
                        return Err(format!(
                            "CSV data record {} exceeds {} columns.",
                            builder.data_records + 1,
                            MAX_PLOT_COLUMNS
                        ));
                    }
                    field = Field::Start;
                }
                (_, b'\r') => after_cr = true,
                (_, b'\n') => {
                    builder.record(record_start, offset, cells, last_value)?;
                    last_value = 0;
                    record_start = offset;
                    cells = 1;
                    field = Field::Start;
                }
                (Field::Start, b'"') => field = Field::Quoted,
                (Field::AfterQuote, _) | (_, b'"') => {
                    return Err(format!("CSV misplaced quote near byte {}.", offset));
                }
                (_, _) => {
                    last_value = cells;
                    field = Field::Unquoted;
                }
            }
            if offset - record_start > MAX_PLOT_CSV_BYTES as u64 {
                return Err(format!(
                    "CSV data record {} cannot fit in one segment.",
                    builder.data_records + 1
                ));
            }
        }
    }
    if offset != initial.size || identity(reader.get_ref())? != initial {
        return Err("CSV file changed while indexing; select it again.".into());
    }
    if remaining_skip != 0 {
        return Err("CSV skip rows exceed the file.".into());
    }
    if field == Field::Quoted {
        return Err("CSV contains an unclosed quote.".into());
    }
    if after_cr || record_start < offset {
        builder.record(record_start, offset, cells, last_value)?;
    }
    check_cancel(cancel)?;
    if builder.segments.is_empty() {
        return Err("CSV contains no data records.".into());
    }
    Ok(CsvSegments {
        path,
        identity: initial,
        prefix_end: builder.prefix_end,
        skip,
        header,
        segments: builder.segments,
        resolved_header,
    })
}

/// Read only the selected range and its exact original metadata/header.
pub fn read_plot_csv_segment(
    source: &CsvSegments,
    part: usize,
    cancel: &AtomicBool,
) -> Result<String, String> {
    check_cancel(cancel)?;
    let part = source
        .segments
        .get(part)
        .ok_or("CSV segment is out of range.")?;
    let mut file = open_local_filtered(&source.path, None)?;
    if identity(&file)? != source.identity {
        return Err("CSV file changed since indexing; select it again.".into());
    }
    let total = source.prefix_end + part.end - part.start;
    if total > MAX_PLOT_CSV_BYTES as u64 {
        return Err("CSV segment exceeds the plot budget.".into());
    }
    let mut bytes = Vec::with_capacity(total as usize);
    (&mut file)
        .take(source.prefix_end)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the CSV segment header.")?;
    if bytes.len() as u64 != source.prefix_end {
        return Err("CSV file changed since indexing; select it again.".into());
    }
    check_cancel(cancel)?;
    file.seek(SeekFrom::Start(part.start))
        .map_err(|_| "Could not seek to the CSV segment.")?;
    (&mut file)
        .take(part.end - part.start)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the CSV segment.")?;
    if bytes.len() as u64 != total || identity(&file)? != source.identity {
        return Err("CSV file changed since indexing; select it again.".into());
    }
    check_cancel(cancel)?;
    decode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> (Self, File) {
            let p = std::env::temp_dir().join(format!(
                "janus-csv-segments-{}-{}.csv",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let file = File::create_new(&p).unwrap();
            (Self(p), file)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    #[test]
    fn csv_missing_headers_segments_keep_source_bytes() {
        let c = AtomicBool::new(false);
        let (f, mut file) = Fixture::new();
        let raw = "a,,b,\n1,2,3,,\n4,5,6,7,8";
        file.write_all(raw.as_bytes()).unwrap();
        drop(file);
        let index = index_plot_csv(&f.0, 0, true, &c).unwrap();
        assert_eq!(read_plot_csv_segment(&index, 0, &c).unwrap(), raw);
        assert_eq!(
            index.resolved_header().unwrap(),
            ["a", "N/A", "b", "N/A 2", "N/A 3"]
        );
    }
    #[test]
    fn csv_tail_legacy_segments_preserve_bytes_and_budget() {
        let c = AtomicBool::new(false);
        let (f, mut file) = Fixture::new();
        let raw = "x,y,z\r\n1,,3,\"\",\r\n2,4\r3,5,6,";
        file.write_all(raw.as_bytes()).unwrap();
        drop(file);
        let index = index_plot_csv(&f.0, 0, true, &c).unwrap();
        assert_eq!(read_plot_csv_segment(&index, 0, &c).unwrap(), raw);
        for raw in ["x,y\n1,2,,3,", "x,y\n1,2,\"\"\"\"", "x,y\n1,2,\"\r\n\""] {
            let (f, mut file) = Fixture::new();
            file.write_all(raw.as_bytes()).unwrap();
            drop(file);
            assert!(index_plot_csv(&f.0, 0, true, &c).is_err());
        }
        let (f, mut file) = Fixture::new();
        let width = MAX_PLOT_COLUMNS;
        let rows = MAX_PLOT_CELLS / width;
        writeln!(
            file,
            "{}",
            (0..width)
                .map(|i| format!("C{i}"))
                .collect::<Vec<_>>()
                .join(",")
        )
        .unwrap();
        file.write_all("1\n".repeat(rows).as_bytes()).unwrap();
        drop(file);
        let index = index_plot_csv(&f.0, 0, true, &c).unwrap();
        assert_eq!(index.segments.len(), 2);
        assert_eq!(index.segments[1].records, 1);
    }
    #[test]
    fn old_recording_over_8_mib_remains_readable_in_order() {
        let (fixture, mut file) = Fixture::new();
        writeln!(file, "seq,value").unwrap();
        for n in 0..70_000 {
            writeln!(file, "{n},{}", "1".repeat(130)).unwrap();
        }
        drop(file);
        assert!(read_plot_csv_content(&fixture.0).is_err());
        let stop = AtomicBool::new(false);
        let index = index_plot_csv(&fixture.0, 0, true, &stop).unwrap();
        assert!(index.segments.len() > 1);
        let mut next = 0;
        for (part, info) in index.segments.iter().enumerate() {
            let raw = read_plot_csv_segment(&index, part, &stop).unwrap();
            assert!(raw.len() <= MAX_PLOT_CSV_BYTES);
            assert_eq!(info.first_record, next + 1);
            assert_eq!(raw.lines().next(), Some("seq,value"));
            for line in raw.lines().skip(1) {
                assert_eq!(
                    line.split_once(',').unwrap().0.parse::<u64>().unwrap(),
                    next
                );
                next += 1;
            }
        }
        assert_eq!(next, 70_000);
        stop.store(true, Ordering::Release);
        assert!(read_plot_csv_segment(&index, 0, &stop).is_err());
    }
    #[test]
    fn segment_keeps_metadata_utf8_quoted_crlf_and_exact_last_record() {
        let (fixture, mut file) = Fixture::new();
        let prefix = "\u{feff}设备信息\r\nseq,\"说明\"\r\n";
        file.write_all(prefix.as_bytes()).unwrap();
        for n in 0..MAX_PLOT_ROWS {
            writeln!(file, "{n},\"a\"\"b\"").unwrap();
        }
        file.write_all("100000,\"中文\r\n尾巴\"".as_bytes())
            .unwrap();
        drop(file);
        let stop = AtomicBool::new(false);
        let index = index_plot_csv(&fixture.0, 1, true, &stop).unwrap();
        assert_eq!(index.segments.len(), 2);
        assert_eq!(index.segments[0].records, MAX_PLOT_ROWS as u64);
        assert_eq!(index.segments[1].first_record, MAX_PLOT_ROWS as u64 + 1);
        assert_eq!(
            read_plot_csv_segment(&index, 1, &stop).unwrap(),
            "设备信息\r\nseq,\"说明\"\r\n100000,\"中文\r\n尾巴\""
        );
        fs::OpenOptions::new()
            .append(true)
            .open(&fixture.0)
            .unwrap()
            .write_all(b"\r\n")
            .unwrap();
        assert!(
            read_plot_csv_segment(&index, 1, &stop)
                .unwrap_err()
                .contains("changed")
        );
    }
    #[test]
    fn cell_budget_counts_header_and_wide_rows() {
        let (fixture, mut file) = Fixture::new();
        let width = MAX_PLOT_COLUMNS;
        writeln!(
            file,
            "{}",
            (0..width)
                .map(|n| format!("C{n}"))
                .collect::<Vec<_>>()
                .join(",")
        )
        .unwrap();
        let row = vec!["1"; width].join(",");
        let rows = MAX_PLOT_CELLS / width;
        for _ in 0..rows {
            writeln!(file, "{row}").unwrap();
        }
        drop(file);
        let stop = AtomicBool::new(false);
        let index = index_plot_csv(&fixture.0, 0, true, &stop).unwrap();
        assert_eq!(index.segments.len(), 2);
        assert_eq!(index.segments[1].records, 1);
    }
    #[test]
    fn rejects_malformed_quote_width_and_cancellation() {
        let stop = AtomicBool::new(false);
        for raw in ["a,b\n1,\"unfinished", "a,b\n1,2,3", "a,b\n1,ab\"cd"] {
            let (fixture, mut file) = Fixture::new();
            file.write_all(raw.as_bytes()).unwrap();
            drop(file);
            assert!(index_plot_csv(&fixture.0, 0, true, &stop).is_err());
        }
        let (fixture, mut file) = Fixture::new();
        file.write_all(b"a,b\n1,2\n").unwrap();
        drop(file);
        stop.store(true, Ordering::Release);
        assert!(index_plot_csv(&fixture.0, 0, true, &stop).is_err());
    }
}
