//! Bounded read-only CSV source. File operations must run on background workers.
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub const MAX_INDEXED_CSV_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_INDEXED_CSV_ROWS: u64 = 10_000_000;
pub const MAX_INDEXED_CSV_CELLS: u64 = 100_000_000;
pub const MAX_INDEXED_CSV_COLUMNS: usize = 512;
pub const MAX_INDEXED_CSV_RECORD_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_INDEXED_CSV_INDEX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_INDEXED_CSV_BUCKETS: usize = 4096;
pub const MAX_INDEXED_CSV_CACHE_BYTES: usize = 16 * 1024 * 1024;
const NS: i64 = 1_000_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct CsvOptions {
    pub skip: usize,
    pub header: bool,
    pub rate: Option<f64>,
    pub allow_na: bool,
    pub auto_time: bool,
    pub time_column: Option<usize>,
    pub numeric_x: bool,
    /// Zero-based source columns; empty selects all except X; original order.
    pub columns: Vec<usize>,
}
impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            skip: 0,
            header: true,
            rate: Some(25.),
            allow_na: false,
            auto_time: true,
            time_column: None,
            numeric_x: false,
            columns: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum CsvAxis {
    Index,
    Regular { hz: f64 },
    Numeric { name: String },
    Time { unix: bool, quantum: i64 },
}
#[derive(Clone, Debug, PartialEq)]
pub struct CsvMetadata {
    pub axis: CsvAxis,
    pub names: Vec<String>,
    pub source_x: Option<String>,
    /// Unshifted half-open range in exact ticks.
    pub extent: (i64, i64),
    pub rows: u64,
    pub blank_cells: u64,
    pub na_cells: u64,
    pub nonzero: Vec<bool>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CsvRow {
    /// Original zero-based data record and one-based physical line.
    pub row: u64,
    pub line: u64,
    pub x: i64,
    pub raw_x: Option<String>,
    pub values: Vec<Option<f64>>,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct CsvStats {
    pub n: u64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}
impl CsvStats {
    fn add(&mut self, v: f64) {
        self.merge(Self {
            n: 1,
            min: v,
            max: v,
            mean: v,
        });
    }
    fn merge(&mut self, b: Self) {
        if b.n == 0 {
            return;
        }
        if self.n == 0 {
            *self = b;
            return;
        }
        let n = self.n + b.n;
        self.min = self.min.min(b.min);
        self.max = self.max.max(b.max);
        self.mean = self.mean * (self.n as f64 / n as f64) + b.mean * (b.n as f64 / n as f64);
        self.n = n;
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderPoint {
    pub row: u64,
    pub x: i64,
    pub y: f64,
    pub gap: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TraceWindow {
    pub column: usize,
    pub points: Vec<RenderPoint>,
    pub stats: CsvStats,
}

fn canceled(c: &AtomicBool) -> Result<(), String> {
    if c.load(Ordering::Acquire) {
        Err("CSV operation canceled.".into())
    } else {
        Ok(())
    }
}
fn changed() -> String {
    "CSV file changed since indexing; select it again.".into()
}
#[derive(Clone, Copy)]
struct Limits {
    bytes: u64,
    rows: u64,
    cells: u64,
    record: usize,
    index: usize,
    cache_bytes: usize,
    block_rows: u64,
    block_bytes: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: MAX_INDEXED_CSV_BYTES,
            rows: MAX_INDEXED_CSV_ROWS,
            cells: MAX_INDEXED_CSV_CELLS,
            record: MAX_INDEXED_CSV_RECORD_BYTES,
            index: MAX_INDEXED_CSV_INDEX_BYTES,
            cache_bytes: MAX_INDEXED_CSV_CACHE_BYTES,
            block_rows: 4096,
            block_bytes: 4 * 1024 * 1024,
        }
    }
}
#[cfg(windows)]
fn local_path(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    if !p.is_absolute() {
        return false;
    }
    let Some(Component::Prefix(prefix)) = p.components().next() else {
        return false;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(b) | Prefix::VerbatimDisk(b) => b,
        _ => return false,
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let root = [u16::from(letter), 58, 92, 0];
    // SAFETY: NUL-terminated stack drive root.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}
#[cfg(not(windows))]
fn local_path(p: &Path) -> bool {
    p.is_absolute()
}
fn open_read(p: &Path) -> Result<File, String> {
    if !fs::metadata(p).map_err(|e| e.to_string())?.is_file() {
        return Err("Select a regular CSV file.".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Keep writers and deletion out while the indexed reader is open.
        options.share_mode(1);
    }
    let file = options
        .open(p)
        .map_err(|e| format!("Could not open CSV: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Select a regular CSV file.".into());
    }
    Ok(file)
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: (i64, i64),
    #[cfg(windows)]
    volume: u32,
    #[cfg(windows)]
    index: u64,
    #[cfg(windows)]
    creation: u64,
}
#[cfg(windows)]
fn platform_id(file: &File) -> Result<(u32, u64), String> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct Info {
        attributes: u32,
        created: [u32; 2],
        accessed: [u32; 2],
        written: [u32; 2],
        volume: u32,
        size_hi: u32,
        size_lo: u32,
        links: u32,
        index_hi: u32,
        index_lo: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<Info>::uninit();
    // SAFETY: live borrowed File handle; repr(C) matches BY_HANDLE_FILE_INFORMATION.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(format!(
            "Could not identify CSV: {}",
            std::io::Error::last_os_error()
        ));
    }
    let i = unsafe { info.assume_init() };
    Ok((
        i.volume,
        (u64::from(i.index_hi) << 32) | u64::from(i.index_lo),
    ))
}
impl Identity {
    fn of(f: &File) -> Result<Self, String> {
        let m = f.metadata().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        #[cfg(windows)]
        let (volume, index) = platform_id(f)?;
        if !m.is_file() {
            return Err("Select a regular CSV file.".into());
        }
        Ok(Self {
            size: m.len(),
            modified: m.modified().map_err(|e| e.to_string())?,
            #[cfg(unix)]
            dev: m.dev(),
            #[cfg(unix)]
            ino: m.ino(),
            #[cfg(unix)]
            ctime: (m.ctime(), m.ctime_nsec()),
            #[cfg(windows)]
            volume,
            #[cfg(windows)]
            index,
            #[cfg(windows)]
            creation: m.creation_time(),
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Start,
    Unquoted,
    Quoted,
    Closed,
}
struct Record {
    start: u64,
    end: u64,
    line: u64,
    cells: Vec<String>,
    raw: Vec<u8>,
}
struct RecordReader<R> {
    input: R,
    offset: u64,
    line: u64,
    limit: usize,
}
impl<R: BufRead> RecordReader<R> {
    fn new(input: R, offset: u64, line: u64, limit: usize) -> Self {
        Self {
            input,
            offset,
            line,
            limit,
        }
    }
    fn byte(&mut self) -> Result<Option<u8>, String> {
        let b = self
            .input
            .fill_buf()
            .map_err(|e| e.to_string())?
            .first()
            .copied();
        if b.is_some() {
            self.input.consume(1);
            self.offset += 1;
        }
        Ok(b)
    }
    fn peek(&mut self) -> Result<Option<u8>, String> {
        Ok(self
            .input
            .fill_buf()
            .map_err(|e| e.to_string())?
            .first()
            .copied())
    }
    fn bom_and_skip(&mut self, skip: usize, cancel: &AtomicBool) -> Result<(), String> {
        if self
            .input
            .fill_buf()
            .map_err(|e| e.to_string())?
            .starts_with(b"\xef\xbb\xbf")
        {
            self.input.consume(3);
            self.offset += 3;
        }
        let mut total = 0usize;
        for _ in 0..skip {
            let mut line = Vec::new();
            loop {
                if total % 32768 == 0 {
                    canceled(cancel)?;
                }
                let b = self.byte()?.ok_or("CSV skip rows exceed the file.")?;
                total += 1;
                if total > self.limit {
                    return Err("CSV metadata exceeds its byte limit.".into());
                }
                if b == 0 {
                    return Err("CSV files cannot contain NUL bytes.".into());
                }
                line.push(b);
                if b == b'\n' {
                    break;
                }
            }
            std::str::from_utf8(&line).map_err(|_| "CSV requires UTF-8.")?;
            self.line += 1;
        }
        Ok(())
    }
    fn next(&mut self, cancel: &AtomicBool) -> Result<Option<Record>, String> {
        canceled(cancel)?;
        let start = self.offset;
        let origin = self.line;
        let mut cells = Vec::new();
        let mut field = Vec::new();
        let mut raw = Vec::new();
        let mut state = Field::Start;
        let push = |cells: &mut Vec<String>, field: &mut Vec<u8>| -> Result<(), String> {
            if cells.len() >= MAX_INDEXED_CSV_COLUMNS {
                return Err(format!("CSV physical line {origin} exceeds 512 columns."));
            }
            cells.push(
                String::from_utf8(std::mem::take(field))
                    .map_err(|_| format!("CSV requires UTF-8 at physical line {origin}."))?,
            );
            Ok(())
        };
        loop {
            if raw.len() % 32768 == 0 {
                canceled(cancel)?;
            }
            let Some(b) = self.byte()? else {
                if state == Field::Quoted {
                    return Err(format!("CSV unclosed quote at physical line {origin}."));
                }
                if raw.is_empty() {
                    return Ok(None);
                }
                push(&mut cells, &mut field)?;
                break;
            };
            if raw.len() >= self.limit {
                return Err(format!(
                    "CSV record at physical line {origin} exceeds the record byte limit."
                ));
            }
            raw.push(b);
            if b == 0 {
                return Err(format!("CSV contains NUL at physical line {}.", self.line));
            }
            match (state, b) {
                (Field::Quoted, b'"') => state = Field::Closed,
                (Field::Quoted, _) => {
                    field.push(b);
                    if b == b'\n' {
                        self.line += 1;
                    }
                }
                (Field::Closed, b'"') => {
                    field.push(b'"');
                    state = Field::Quoted;
                }
                (_, b',') => {
                    push(&mut cells, &mut field)?;
                    state = Field::Start;
                }
                (_, b'\n' | b'\r') => {
                    if b == b'\r' && self.peek()? == Some(b'\n') {
                        self.byte()?;
                        if raw.len() >= self.limit {
                            return Err(format!(
                                "CSV record at physical line {origin} exceeds the record byte limit."
                            ));
                        }
                        raw.push(b'\n');
                    }
                    push(&mut cells, &mut field)?;
                    self.line += 1;
                    break;
                }
                (Field::Start, b'"') => state = Field::Quoted,
                (Field::Closed, _) | (_, b'"') => {
                    return Err(format!(
                        "CSV misplaced quote at physical line {}.",
                        self.line
                    ));
                }
                (_, _) => {
                    field.push(b);
                    state = Field::Unquoted;
                }
            }
        }
        Ok(Some(Record {
            start,
            end: self.offset,
            line: origin,
            cells,
            raw,
        }))
    }
}

// Match existing memory parser exact fixed-point conversion.
fn seconds_header(name: &str) -> Option<bool> {
    match name.to_ascii_lowercase().as_str() {
        "time" | "time (s)" => Some(false),
        "timestamp" | "timestamp (s)" => Some(true),
        _ => None,
    }
}
fn decimal(s: &str, precision: u32) -> Option<i64> {
    let a = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, frac) = a.split_once('.').unwrap_or((a, ""));
    if whole.is_empty()
        || s.ends_with('.')
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > precision as usize {
        return None;
    }
    let base = whole
        .parse::<i64>()
        .ok()?
        .checked_mul(10_i64.pow(precision))?;
    let tail = if frac.is_empty() {
        0
    } else {
        frac.parse::<i64>().ok()? * 10_i64.pow(precision - frac.len() as u32)
    };
    let v = base.checked_add(tail)?;
    if s.starts_with('-') {
        v.checked_neg()
    } else {
        Some(v)
    }
}
fn numeric_x(text: &str) -> Option<i64> {
    let sign = if text.starts_with('-') { -1_i128 } else { 1 };
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (coefficient, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = coefficient.split_once('.').unwrap_or((coefficient, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut value = 0_i128;
    let mut zeroes = 0_u32;
    for digit in whole.bytes().chain(fraction.bytes()) {
        if !digit.is_ascii_digit() {
            return None;
        }
        if digit == b'0' {
            zeroes += 1;
        } else {
            if value != 0 {
                value = value.checked_mul(10_i128.checked_pow(zeroes + 1)?)?;
            }
            value = value.checked_add(i128::from(digit - b'0'))?;
            zeroes = 0;
        }
    }
    if value == 0 {
        return Some(0);
    }
    let power =
        6_i64 + i64::from(exponent) - i64::try_from(fraction.len()).ok()? + i64::from(zeroes);
    let ticks = value.checked_mul(10_i128.checked_pow(u32::try_from(power).ok()?)?)?;
    i64::try_from(sign.checked_mul(ticks)?).ok()
}
/// Bounded evidence for a positional CSV schema. A wider implicit table
/// requires at least two records covering every real data column. Blank surplus
/// cells alone never create new columns.
#[derive(Clone, Debug, Default)]
pub struct HeaderEvidence {
    rows: u64,
    min: usize,
    last_value: usize,
}
impl HeaderEvidence {
    pub fn observe(&mut self, row: &[String]) {
        self.rows += 1;
        self.min = if self.rows == 1 {
            row.len()
        } else {
            self.min.min(row.len())
        };
        self.last_value = self
            .last_value
            .max(row.iter().rposition(|v| !v.is_empty()).map_or(0, |i| i + 1));
    }

    pub fn width(&self, header: &[String]) -> usize {
        let declared = header.len();
        if self.rows == 0 {
            return declared;
        }
        if self.rows >= 2 && self.min >= self.last_value && self.last_value > declared {
            return self.last_value;
        }
        let last_named = header
            .iter()
            .rposition(|v| !v.trim().is_empty())
            .map_or(0, |i| i + 1);
        declared.min(last_named.max(self.last_value))
    }
}

/// Preserve positions and genuine names; assign collision-free placeholders in
/// original column order, including when an explicit N/A already exists.
pub fn resolve_header(header: &[String], width: usize, trim: bool) -> Result<Vec<String>, usize> {
    if width == 0 {
        return Err(0);
    }
    let mut names = Vec::with_capacity(width);
    let mut seen = HashSet::new();
    let mut reserved = HashSet::new();
    for i in 0..width {
        let value = header.get(i).map(String::as_str).unwrap_or("");
        let name = if trim { value.trim() } else { value };
        if name.trim().is_empty() {
            names.push(String::new());
        } else {
            let key = if trim {
                name.to_lowercase()
            } else {
                name.to_owned()
            };
            if !seen.insert(key) {
                return Err(i);
            }
            reserved.insert(name.to_lowercase());
            names.push(name.to_owned());
        }
    }
    let mut suffix = 1;
    for name in &mut names {
        if !name.is_empty() {
            continue;
        }
        loop {
            let candidate = if suffix == 1 {
                "N/A".into()
            } else {
                format!("N/A {suffix}")
            };
            suffix += 1;
            if reserved.insert(candidate.to_lowercase()) {
                *name = candidate;
                break;
            }
        }
    }
    Ok(names)
}

fn scan_header<R: BufRead + Seek>(
    reader: &mut RecordReader<R>,
    head: &Record,
    cancel: &AtomicBool,
    limits: Limits,
    size: u64,
    progress: &mut impl FnMut(u64),
) -> Result<Vec<String>, String> {
    let (start, line) = (reader.offset, reader.line);
    let mut evidence = HeaderEvidence::default();
    let mut cells = head.cells.len() as u64;
    while let Some(row) = reader.next(cancel)? {
        if row.end > size {
            return Err(changed());
        }
        evidence.observe(&row.cells);
        cells = cells
            .checked_add(row.cells.len() as u64)
            .ok_or("CSV cell limit.")?;
        if evidence.rows > limits.rows {
            return Err("CSV exceeds the indexed row limit.".into());
        }
        if cells > limits.cells {
            return Err("CSV exceeds the indexed cell limit.".into());
        }
        progress(row.end);
    }
    reader
        .input
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    reader.line = line;
    reader.offset = start;
    resolve_header(&head.cells, evidence.width(&head.cells), true).map_err(|i| {
        format!(
            "CSV invalid or duplicate header at physical line {}, column {}.",
            head.line,
            i + 1
        )
    })
}

/// Use the identical global header policy for legacy segment imports,
/// while keeping the original file and individual segment byte ranges intact.
pub(crate) fn plot_segment_header<R: BufRead + Seek>(
    input: &mut R,
    skip: usize,
    cancel: &AtomicBool,
    size: u64,
) -> Result<Vec<String>, String> {
    let mut reader = RecordReader::new(input, 0, 1, MAX_INDEXED_CSV_RECORD_BYTES);
    reader.bom_and_skip(skip, cancel)?;
    let head = reader.next(cancel)?.ok_or("CSV contains no records.")?;
    let result = scan_header(
        &mut reader,
        &head,
        cancel,
        Limits {
            rows: size,
            cells: size.saturating_add(1),
            ..Limits::default()
        },
        size,
        &mut |_| {},
    );
    reader
        .input
        .seek(SeekFrom::Start(0))
        .map_err(|e| e.to_string())?;
    result
}

/// A declared header fixes field positions. Only omitted Y cells and
/// genuinely empty extra fields are compatible; preserve whitespace,
/// quotes and any other nonempty decoded overflow as a width error.
pub fn plot_row_fits(cells: &[String], width: usize, header: bool, x: Option<usize>) -> bool {
    cells.len() == width
        || (header
            && x.is_none_or(|i| i < cells.len())
            && cells.iter().skip(width).all(String::is_empty))
}

#[derive(Clone, Debug)]
struct Schema {
    header: bool,
    width: usize,
    time: Option<usize>,
    selected: Vec<usize>,
    axis: CsvAxis,
    names: Vec<String>,
    source_x: Option<String>,
    allow_na: bool,
    numeric_x: bool,
}
impl Schema {
    fn new(head: &Record, o: &CsvOptions, resolved: Option<Vec<String>>) -> Result<Self, String> {
        let names =
            resolved.unwrap_or_else(|| (1..=head.cells.len()).map(|i| format!("C{i}")).collect());
        let width = names.len();
        let time = if o.numeric_x {
            Some(o.time_column.ok_or("Select a numeric X column.")?)
        } else {
            o.time_column.or_else(|| {
                names
                    .iter()
                    .position(|n| o.auto_time && seconds_header(n).is_some())
            })
        };
        if time.is_some_and(|i| i >= width) {
            return Err("CSV X column is out of range.".into());
        }
        let axis = if let Some(i) = time {
            if o.numeric_x {
                CsvAxis::Numeric {
                    name: names[i].clone(),
                }
            } else {
                CsvAxis::Time {
                    unix: seconds_header(&names[i]).unwrap_or(false),
                    quantum: NS,
                }
            }
        } else if let Some(hz) = o.rate {
            if !hz.is_finite() || hz <= 0. || !(10_000.0 / hz).is_finite() {
                return Err("Invalid CSV sample rate.".into());
            }
            CsvAxis::Regular { hz }
        } else {
            CsvAxis::Index
        };
        let mut selected = vec![o.columns.is_empty(); width];
        for &i in &o.columns {
            if i >= width || selected[i] || Some(i) == time {
                return Err(format!(
                    "CSV invalid/reused selected column {}.",
                    i.saturating_add(1)
                ));
            }
            selected[i] = true;
        }
        if let Some(i) = time {
            selected[i] = false;
        }
        let selected: Vec<_> = selected
            .into_iter()
            .enumerate()
            .filter_map(|(i, yes)| yes.then_some(i))
            .collect();
        if selected.is_empty() {
            return Err("Select at least one numeric CSV column.".into());
        }
        let source_x = o.time_column.map(|i| names[i].clone());
        let names = selected.iter().map(|&i| names[i].clone()).collect();
        Ok(Self {
            header: o.header,
            width,
            time,
            selected,
            axis,
            names,
            source_x,
            allow_na: o.allow_na,
            numeric_x: o.numeric_x,
        })
    }
    fn parse(&self, rec: &Record, ordinal: u64) -> Result<(CsvRow, u64, u64, Option<i64>), String> {
        if !plot_row_fits(&rec.cells, self.width, self.header, self.time) {
            return Err(format!(
                "CSV physical line {} (data row {}): expected {} columns, found {}.",
                rec.line,
                ordinal + 1,
                self.width,
                rec.cells.len()
            ));
        }
        let mut x = ordinal as i64;
        let mut raw_x = None;
        let mut quantum = None;
        if let Some(i) = self.time {
            let original = &rec.cells[i];
            let s = original.trim();
            x = if self.numeric_x {
                numeric_x(s)
            } else {
                decimal(s, 9)
            }
            .ok_or_else(|| {
                format!(
                    "CSV invalid X at physical line {}, column {} (data row {}).",
                    rec.line,
                    i + 1,
                    ordinal + 1
                )
            })?;
            if self.source_x.is_some() {
                raw_x = Some(original.clone());
            }
            if !self.numeric_x {
                let precision = s.split_once('.').map_or(0, |(_, p)| p.len().min(9));
                quantum = Some(10_i64.pow(9 - precision as u32));
            }
        }
        let mut values = Vec::with_capacity(self.selected.len());
        let (mut blank, mut na) = (0, 0);
        for &i in &self.selected {
            let s = rec.cells.get(i).map_or("", |cell| cell.trim());
            let v = if s.is_empty() {
                blank += 1;
                None
            } else if self.allow_na && s == "N/A" {
                na += 1;
                None
            } else {
                Some(
                    s.parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| {
                            format!(
                                "CSV invalid number at physical line {}, column {} (data row {}).",
                                rec.line,
                                i + 1,
                                ordinal + 1
                            )
                        })?,
                )
            };
            values.push(v);
        }
        Ok((
            CsvRow {
                row: ordinal,
                line: rec.line,
                x,
                raw_x,
                values,
            },
            blank,
            na,
            quantum,
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Summary {
    stats: CsvStats,
    first: Option<RenderPoint>,
    last: Option<RenderPoint>,
    min: Option<RenderPoint>,
    max: Option<RenderPoint>,
    leading_gap: bool,
    trailing_gap: bool,
    gap: bool,
}
impl Summary {
    fn add(&mut self, row: &CsvRow, column: usize) {
        let Some(y) = row.values[column] else {
            if self.first.is_none() {
                self.leading_gap = true;
            }
            self.trailing_gap = true;
            self.gap = true;
            return;
        };
        let p = RenderPoint {
            row: row.row,
            x: row.x,
            y,
            gap: false,
        };
        self.stats.add(y);
        if self.first.is_none() {
            self.first = Some(p);
        }
        self.last = Some(p);
        if self.min.is_none_or(|v| y < v.y) {
            self.min = Some(p);
        }
        if self.max.is_none_or(|v| y > v.y) {
            self.max = Some(p);
        }
        self.trailing_gap = false;
    }
    fn merge(&mut self, b: &Self) {
        self.stats.merge(b.stats);
        self.gap |= self.trailing_gap || b.gap;
        if b.first.is_none() {
            if b.gap {
                self.trailing_gap = true;
                if self.first.is_none() {
                    self.leading_gap = true;
                }
            }
            return;
        }
        if self.first.is_none() {
            self.first = b.first;
            self.leading_gap |= b.leading_gap;
        }
        self.last = b.last;
        if let Some(v) = b.min
            && self.min.is_none_or(|p| v.y < p.y)
        {
            self.min = Some(v);
        }
        if let Some(v) = b.max
            && self.max.is_none_or(|p| v.y > p.y)
        {
            self.max = Some(v);
        }
        self.trailing_gap = b.trailing_gap;
    }
}
#[derive(Debug)]
struct Block {
    start: u64,
    end: u64,
    row: u64,
    rows: u64,
    line: u64,
    first_x: i64,
    last_x: i64,
    hash: [u8; 32],
    summaries: Box<[Summary]>,
}
struct Builder {
    start: u64,
    end: u64,
    row: u64,
    rows: u64,
    line: u64,
    first_x: i64,
    last_x: i64,
    hash: Sha256,
    summaries: Box<[Summary]>,
}
impl Builder {
    fn new(rec: &Record, row: &CsvRow, cols: usize) -> Self {
        Self {
            start: rec.start,
            end: rec.start,
            row: row.row,
            rows: 0,
            line: rec.line,
            first_x: row.x,
            last_x: row.x,
            hash: Sha256::new(),
            summaries: vec![Summary::default(); cols].into_boxed_slice(),
        }
    }
    fn add(&mut self, rec: &Record, row: &CsvRow) {
        self.end = rec.end;
        self.rows += 1;
        self.last_x = row.x;
        self.hash.update(&rec.raw);
        for (i, s) in self.summaries.iter_mut().enumerate() {
            s.add(row, i);
        }
    }
    fn finish(self) -> Block {
        Block {
            start: self.start,
            end: self.end,
            row: self.row,
            rows: self.rows,
            line: self.line,
            first_x: self.first_x,
            last_x: self.last_x,
            hash: self.hash.finalize().into(),
            summaries: self.summaries,
        }
    }
}
#[derive(Debug)]
struct CachedBlock {
    index: usize,
    rows: Vec<CsvRow>,
}
#[derive(Debug)]
struct ReaderState {
    file: File,
    cache: Option<CachedBlock>,
}
#[derive(Debug)]
pub struct IndexedCsv {
    path: PathBuf,
    requested_path: PathBuf,
    identity: Identity,
    file: Mutex<ReaderState>,
    schema: Schema,
    metadata: CsvMetadata,
    blocks: Vec<Block>,
    record_limit: usize,
    cache_limit: usize,
}
impl IndexedCsv {
    /// Preflight explicit local paths before any caller reads a CSV header or
    /// the ordinary small-file preview. This does not resolve, inspect, or
    /// open the file; Windows checks the lexical disk prefix and drive type.
    /// POSIX does not attest the physical locality of every mounted filesystem.
    pub fn validate_local_path(path: &Path) -> Result<(), String> {
        if !local_path(path) {
            return Err("Select an absolute local CSV file.".into());
        }
        Ok(())
    }

    pub fn open(
        path: &Path,
        options: &CsvOptions,
        cancel: &AtomicBool,
        progress: impl FnMut(u64, u64),
    ) -> Result<Self, String> {
        Self::with_limits(path, options, cancel, progress, Limits::default())
    }
    fn with_limits(
        path: &Path,
        options: &CsvOptions,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64, u64),
        limits: Limits,
    ) -> Result<Self, String> {
        canceled(cancel)?;
        Self::validate_local_path(path)?;
        let requested_path = path.to_owned();
        let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
        if !local_path(&path) {
            return Err("CSV reader does not open network shares.".into());
        }
        let file = open_read(&path)?;
        let identity = Identity::of(&file)?;
        if identity.size > limits.bytes {
            return Err("CSV exceeds the indexed source byte limit.".into());
        }
        progress(0, identity.size);
        let mut reader = RecordReader::new(
            BufReader::with_capacity(64 * 1024, file),
            0,
            1,
            limits.record,
        );
        reader.bom_and_skip(options.skip, cancel)?;
        let head = reader.next(cancel)?.ok_or("CSV contains no records.")?;
        let mut scan_reported = 0;
        let resolved = if options.header {
            Some(scan_header(
                &mut reader,
                &head,
                cancel,
                limits,
                identity.size,
                &mut |end| {
                    if end.saturating_sub(scan_reported) >= 1024 * 1024 {
                        scan_reported = end;
                        progress(end / 2, identity.size);
                    }
                },
            )?)
        } else {
            None
        };
        let mut schema = Schema::new(&head, options, resolved)?;
        let mut total_cells = if options.header {
            schema.width.max(head.cells.len()) as u64
        } else {
            0
        };
        if total_cells > limits.cells {
            return Err("CSV exceeds the indexed cell limit.".into());
        }
        let mut blocks: Vec<Block> = vec![];
        let mut current: Option<Builder> = None;
        // Count both schema and public metadata copies, including the
        // explicit numeric axis name (separate from the raw X header).
        let axis_name_bytes = match &schema.axis {
            CsvAxis::Numeric { name } => name.capacity() + name.len(),
            _ => 0,
        };
        let mut used = std::mem::size_of::<Self>()
            + (schema.names.capacity() + schema.names.len()) * std::mem::size_of::<String>()
            + schema
                .names
                .iter()
                .map(|n| n.capacity() + n.len())
                .sum::<usize>()
            + schema
                .source_x
                .as_ref()
                .map_or(0, |n| n.capacity() + n.len())
            + axis_name_bytes
            + schema.selected.capacity() * std::mem::size_of::<usize>()
            + schema.selected.len() * std::mem::size_of::<bool>()
            + path.capacity()
            + requested_path.capacity();
        if used > limits.index {
            return Err("CSV sparse index exceeds its memory budget.".into());
        }
        let per_summary = schema.selected.len() * std::mem::size_of::<Summary>();
        let mut rows = 0;
        let (mut blank_cells, mut na_cells) = (0, 0);
        let mut last_x = None;
        let mut first_x = None;
        let mut reported = 0;
        let mut first = (!options.header).then_some(head);
        loop {
            canceled(cancel)?;
            let rec = if let Some(rec) = first.take() {
                Some(rec)
            } else {
                reader.next(cancel)?
            };
            let Some(rec) = rec else { break };
            if rec.end > identity.size {
                return Err(changed());
            }
            if rows >= limits.rows {
                return Err("CSV exceeds the indexed row limit.".into());
            }
            total_cells = total_cells
                .checked_add(rec.cells.len().max(schema.width) as u64)
                .ok_or("CSV cell limit.")?;
            if total_cells > limits.cells {
                return Err("CSV exceeds the indexed cell limit.".into());
            }
            let (row, blank, na, q) = schema.parse(&rec, rows)?;
            if last_x.is_some_and(|last| last > row.x) {
                return Err(format!(
                    "CSV X values are not nondecreasing at physical line {} (data row {}).",
                    row.line,
                    rows + 1
                ));
            }
            first_x.get_or_insert(row.x);
            last_x = Some(row.x);
            if let (Some(q), CsvAxis::Time { quantum, .. }) = (q, &mut schema.axis) {
                *quantum = (*quantum).min(q);
            }
            blank_cells += blank;
            na_cells += na;
            if current.as_ref().is_some_and(|b| {
                b.rows >= limits.block_rows || rec.end - b.start > limits.block_bytes
            }) {
                blocks.push(current.take().unwrap().finish());
            }
            if current.is_none() {
                used = used
                    .checked_add(per_summary)
                    .ok_or("CSV sparse index exceeds its memory budget.")?;
                let needed = (blocks.len() + 1).saturating_mul(std::mem::size_of::<Block>());
                if used.saturating_add(needed) > limits.index {
                    return Err("CSV sparse index exceeds its memory budget.".into());
                }
                blocks
                    .try_reserve_exact(1)
                    .map_err(|_| "CSV sparse index allocation failed.")?;
                if used.saturating_add(blocks.capacity() * std::mem::size_of::<Block>())
                    > limits.index
                {
                    return Err("CSV sparse index exceeds its memory budget.".into());
                }
                current = Some(Builder::new(&rec, &row, schema.selected.len()));
                if rec.end.saturating_sub(reported) >= 256 * 1024 {
                    progress(
                        if options.header {
                            identity.size / 2 + rec.end / 2
                        } else {
                            rec.end
                        },
                        identity.size,
                    );
                    reported = rec.end;
                }
            }
            current.as_mut().unwrap().add(&rec, &row);
            rows += 1;
        }
        if let Some(b) = current {
            blocks.push(b.finish());
        }
        let (Some(first), Some(last)) = (first_x, last_x) else {
            return Err("CSV contains no data records.".into());
        };
        let step = match schema.axis {
            CsvAxis::Time { quantum, .. } => quantum,
            _ => 1,
        };
        let end = last
            .checked_add(step)
            .filter(|end| *end != i64::MAX && end.checked_sub(first).is_some())
            .ok_or("CSV X extent exceeds the supported exact range.")?;
        let consumed = reader.offset;
        let file = reader.input.into_inner();
        if consumed != identity.size
            || Identity::of(&file)? != identity
            || Self::check_current_path(&requested_path, &path, &identity).is_err()
        {
            return Err(changed());
        }
        canceled(cancel)?;
        progress(identity.size, identity.size);
        canceled(cancel)?;
        let nonzero = (0..schema.selected.len())
            .map(|i| {
                blocks.iter().any(|b| {
                    let s = b.summaries[i].stats;
                    s.n > 0 && (s.min != 0. || s.max != 0.)
                })
            })
            .collect();
        let metadata = CsvMetadata {
            axis: schema.axis.clone(),
            names: schema.names.clone(),
            source_x: schema.source_x.clone(),
            extent: (first, end),
            rows,
            blank_cells,
            na_cells,
            nonzero,
        };
        Ok(Self {
            path,
            requested_path,
            identity,
            file: Mutex::new(ReaderState { file, cache: None }),
            schema,
            metadata,
            blocks,
            record_limit: limits.record,
            cache_limit: limits.cache_bytes,
        })
    }
    pub fn metadata(&self) -> &CsvMetadata {
        &self.metadata
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn lock(&self, cancel: &AtomicBool) -> Result<MutexGuard<'_, ReaderState>, String> {
        loop {
            canceled(cancel)?;
            match self.file.try_lock() {
                Ok(f) => return Ok(f),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
                Err(TryLockError::Poisoned(_)) => return Err("CSV reader failed.".into()),
            }
        }
    }
    fn check_current_path(
        requested: &Path,
        canonical: &Path,
        identity: &Identity,
    ) -> Result<(), String> {
        // Recheck both lexical drive types before path resolution. A mapped
        // drive may have changed while the source was open.
        Self::validate_local_path(requested).map_err(|_| changed())?;
        Self::validate_local_path(canonical).map_err(|_| changed())?;
        let resolved = fs::canonicalize(requested).map_err(|_| changed())?;
        if resolved != canonical {
            return Err(changed());
        }
        Self::validate_local_path(&resolved).map_err(|_| changed())?;
        if Identity::of(&open_read(&resolved).map_err(|_| changed())?).map_err(|_| changed())?
            != *identity
        {
            return Err(changed());
        }
        Ok(())
    }
    fn verify(&self, file: &File) -> Result<(), String> {
        if Identity::of(file).map_err(|_| changed())? != self.identity {
            return Err(changed());
        }
        Self::check_current_path(&self.requested_path, &self.path, &self.identity)
    }
    pub fn verify_current(&self, cancel: &AtomicBool) -> Result<(), String> {
        let f = self.lock(cancel)?;
        self.verify(&f.file)
    }
    fn read_block(
        &self,
        file: &mut File,
        b: &Block,
        cancel: &AtomicBool,
        mut row_fn: impl FnMut(CsvRow) -> Result<(), String>,
    ) -> Result<(), String> {
        canceled(cancel)?;
        file.seek(SeekFrom::Start(b.start))
            .map_err(|e| e.to_string())?;
        let mut reader = RecordReader::new(
            BufReader::with_capacity(64 * 1024, file.take(b.end - b.start)),
            b.start,
            b.line,
            self.record_limit,
        );
        let mut hash = Sha256::new();
        for ordinal in b.row..b.row + b.rows {
            let rec = reader.next(cancel)?.ok_or_else(changed)?;
            hash.update(&rec.raw);
            let (row, _, _, _) = self.schema.parse(&rec, ordinal).map_err(|_| changed())?;
            row_fn(row)?;
        }
        if reader.offset != b.end || <[u8; 32]>::from(hash.finalize()) != b.hash {
            return Err(changed());
        }
        Ok(())
    }
    fn blocks_for(&self, (start, end): (i64, i64)) -> std::ops::Range<usize> {
        if start >= end {
            return 0..0;
        }
        self.blocks.partition_point(|b| b.last_x < start)
            ..self.blocks.partition_point(|b| b.first_x < end)
    }
    /// Exact rows in original order. Consumer must stage output and only
    /// publish after Ok, since a block digest can fail after callback delivery.
    pub fn visit_rows(
        &self,
        range: (i64, i64),
        cancel: &AtomicBool,
        mut row_fn: impl FnMut(CsvRow) -> Result<(), String>,
    ) -> Result<(), String> {
        self.visit_rows_while(range, cancel, |row| {
            row_fn(row)?;
            Ok(true)
        })
    }
    /// Stop delivering rows when the callback returns false, but read the
    /// rest of that block to verify its digest before returning success.
    pub fn visit_rows_while(
        &self,
        range: (i64, i64),
        cancel: &AtomicBool,
        mut row_fn: impl FnMut(CsvRow) -> Result<bool, String>,
    ) -> Result<(), String> {
        let mut f = self.lock(cancel)?;
        self.verify(&f.file)?;
        for i in self.blocks_for(range) {
            let mut keep = true;
            self.read_block(&mut f.file, &self.blocks[i], cancel, |row| {
                if keep && row.x >= range.0 && row.x < range.1 {
                    keep = row_fn(row)?;
                }
                Ok(())
            })?;
            if !keep {
                break;
            }
        }
        canceled(cancel)?;
        self.verify(&f.file)
    }
    /// One verified decoded block opportunistically accelerates repeated hover.
    /// Very wide/long blocks are streamed instead to keep the cache bounded.
    fn inspect_cached(
        &self,
        state: &mut ReaderState,
        i: usize,
        cancel: &AtomicBool,
        mut callback: impl FnMut(&CsvRow),
    ) -> Result<(), String> {
        if let Some(cache) = state.cache.as_ref().filter(|c| c.index == i) {
            for row in &cache.rows {
                canceled(cancel)?;
                callback(row);
            }
            return Ok(());
        }
        state.cache = None;
        let b = &self.blocks[i];
        let count = b.rows as usize;
        let mut bytes = count * std::mem::size_of::<CsvRow>();
        let mut candidate = (bytes <= self.cache_limit).then(|| Vec::with_capacity(count));
        self.read_block(&mut state.file, b, cancel, |row| {
            callback(&row);
            if candidate.is_some() {
                bytes = bytes
                    .saturating_add(row.values.capacity() * std::mem::size_of::<Option<f64>>())
                    .saturating_add(row.raw_x.as_ref().map_or(0, |s| s.capacity()));
                if bytes > self.cache_limit {
                    candidate = None;
                } else if let Some(rows) = candidate.as_mut() {
                    rows.push(row);
                }
            }
            Ok(())
        })?;
        state.cache = candidate.map(|rows| CachedBlock { index: i, rows });
        Ok(())
    }
    fn row_locked(
        &self,
        file: &mut ReaderState,
        ordinal: u64,
        cancel: &AtomicBool,
    ) -> Result<Option<CsvRow>, String> {
        if ordinal >= self.metadata.rows {
            return Ok(None);
        }
        let i = self.blocks.partition_point(|b| b.row + b.rows <= ordinal);
        let mut found = None;
        self.inspect_cached(file, i, cancel, |row| {
            if row.row == ordinal {
                found = Some(row.clone());
            }
        })?;
        Ok(found)
    }
    pub fn row(&self, ordinal: u64, cancel: &AtomicBool) -> Result<Option<CsvRow>, String> {
        let mut f = self.lock(cancel)?;
        self.verify(&f.file)?;
        let result = self.row_locked(&mut f, ordinal, cancel)?;
        self.verify(&f.file)?;
        Ok(result)
    }
    /// Exact first duplicate, predecessor on ties, never substitute missing.
    pub fn nearest(&self, x: i64, cancel: &AtomicBool) -> Result<Option<CsvRow>, String> {
        let mut f = self.lock(cancel)?;
        self.verify(&f.file)?;
        if !(self.metadata.extent.0..self.metadata.extent.1).contains(&x) {
            return Ok(None);
        }
        let i = self.blocks.partition_point(|b| b.last_x < x);
        let mut before: Option<(u64, i64)> = None;
        let mut after: Option<(u64, i64)> = None;
        if i < self.blocks.len() {
            self.inspect_cached(&mut f, i, cancel, |row| {
                if row.x < x {
                    before = Some((row.row, row.x));
                } else if after.is_none() {
                    after = Some((row.row, row.x));
                }
            })?;
        }
        if before.is_none() && i > 0 && after.is_none_or(|(_, v)| v != x) {
            let b = &self.blocks[i - 1];
            before = Some((b.row + b.rows - 1, b.last_x));
        }
        let candidate = match (before, after) {
            (Some(a), Some(b)) => Some(
                if i128::from(x) - i128::from(a.1) <= i128::from(b.1) - i128::from(x) {
                    a
                } else {
                    b
                },
            ),
            (a, None) => a,
            (None, b) => b,
        };
        let result = if let Some((ordinal, _)) = candidate {
            self.row_locked(&mut f, ordinal, cancel)?
        } else {
            None
        };
        self.verify(&f.file)?;
        Ok(result)
    }
    /// Bounded min/max/first/last envelope with exact raw-range statistics.
    /// Full blocks contained in a single bucket reuse index summaries; boundary
    /// and cross-bucket blocks read original rows and verify their digest.
    /// Summary-only reads verify source identity, not every summarized byte.
    /// A missing record conservatively breaks any affected coalesced stroke.
    pub fn query(
        &self,
        columns: &[usize],
        range: (i64, i64),
        buckets: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<TraceWindow>, String> {
        if columns.is_empty()
            || columns.len() > 4
            || buckets == 0
            || buckets > MAX_INDEXED_CSV_BUCKETS
            || columns.iter().any(|&c| c >= self.metadata.names.len())
            || columns.iter().copied().collect::<HashSet<_>>().len() != columns.len()
        {
            return Err("Invalid indexed plot query.".into());
        }
        let mut f = self.lock(cancel)?;
        self.verify(&f.file)?;
        let bucket = |x: i64| -> usize {
            if range.0 >= range.1 {
                return 0;
            }
            (((i128::from(x) - i128::from(range.0)) * buckets as i128)
                / (i128::from(range.1) - i128::from(range.0)))
            .clamp(0, (buckets - 1) as i128) as usize
        };
        let mut bins = vec![vec![Summary::default(); buckets]; columns.len()];
        for i in self.blocks_for(range) {
            canceled(cancel)?;
            let b = &self.blocks[i];
            let first = bucket(b.first_x);
            let last = bucket(b.last_x);
            if b.first_x >= range.0 && b.last_x < range.1 && first == last {
                for (n, &col) in columns.iter().enumerate() {
                    bins[n][first].merge(&b.summaries[col]);
                }
            } else {
                self.read_block(&mut f.file, b, cancel, |row| {
                    if row.x >= range.0 && row.x < range.1 {
                        let bin = bucket(row.x);
                        for (n, &col) in columns.iter().enumerate() {
                            bins[n][bin].add(&row, col);
                        }
                    }
                    Ok(())
                })?;
            }
        }
        let mut result = Vec::with_capacity(columns.len());
        for (n, &column) in columns.iter().enumerate() {
            let mut trace = TraceWindow {
                column,
                points: Vec::with_capacity(buckets * 4),
                stats: CsvStats::default(),
            };
            let mut gap = true;
            for bin in &bins[n] {
                trace.stats.merge(bin.stats);
                if bin.first.is_none() {
                    gap |= bin.gap;
                    continue;
                }
                let mut points = [bin.first, bin.min, bin.max, bin.last]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                points.sort_unstable_by_key(|p| p.row);
                points.dedup_by_key(|p| p.row);
                for (j, mut p) in points.into_iter().enumerate() {
                    p.gap = bin.gap || (j == 0 && (gap || bin.leading_gap));
                    trace.points.push(p);
                }
                gap = bin.trailing_gap;
            }
            result.push(trace);
        }
        canceled(cancel)?;
        self.verify(&f.file)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    static ID: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new(data: &[u8]) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "janus-indexed-csv-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            let p = dir.join("source.csv");
            fs::write(&p, data).unwrap();
            Self(p)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_dir(self.0.parent().unwrap());
        }
    }
    fn two_rows() -> Limits {
        Limits {
            block_rows: 2,
            ..Limits::default()
        }
    }
    fn open_small(f: &Fixture, o: &CsvOptions) -> IndexedCsv {
        IndexedCsv::with_limits(&f.0, o, &AtomicBool::new(false), |_, _| {}, two_rows()).unwrap()
    }
    #[test]
    fn csv_missing_headers_fixed_width_and_explicit_blanks() {
        let f = Fixture::new(b"\xef\xbb\xbftime,N/A,,N/A 2,\r\n0,1,2,3,,\r\n1,4,5,6,7,8\r\n");
        let s = open_small(&f, &CsvOptions::default());
        let c = AtomicBool::new(false);
        assert_eq!(
            s.metadata().names,
            ["N/A", "N/A 3", "N/A 2", "N/A 4", "N/A 5"]
        );
        assert_eq!(
            s.row(0, &c).unwrap().unwrap().values,
            [Some(1.), Some(2.), Some(3.), None, None]
        );
        assert_eq!(
            s.row(1, &c).unwrap().unwrap().values,
            [Some(4.), Some(5.), Some(6.), Some(7.), Some(8.)]
        );
        let f = Fixture::new(b"a,b,,,\n1,2,\n3,4,,");
        let s = open_small(&f, &CsvOptions::default());
        assert_eq!(s.metadata().names, ["a", "b"]);
        let f = Fixture::new(b"a,b\n1,2,3\n4,5");
        assert!(IndexedCsv::open(&f.0, &CsvOptions::default(), &c, |_, _| {}).is_err());
    }
    #[test]
    fn csv_missing_headers_matrix() {
        let cancel = AtomicBool::new(false);
        for (raw, names, values) in [
            ("a,b\n1,2\n3,4", vec!["a", "b"], vec![Some(3.), Some(4.)]),
            (
                "a,b\n1,2,,,\n3,4,\"\",",
                vec!["a", "b"],
                vec![Some(3.), Some(4.)],
            ),
            ("a,b,,,\n1,2\n3,4", vec!["a", "b"], vec![Some(3.), Some(4.)]),
            (
                "a,,b,\n1,2,3,\n4,5,6",
                vec!["a", "N/A", "b"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,\"\", ,b\n1,2,3,4\n5,6,7,8",
                vec!["a", "N/A", "N/A 2", "b"],
                vec![Some(5.), Some(6.), Some(7.), Some(8.)],
            ),
            (
                "a,b\n1,2,,,\n3,4,5,6",
                vec!["a", "b", "N/A", "N/A 2"],
                vec![Some(3.), Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,b\n1,2,3,\n4,5,6",
                vec!["a", "b", "N/A"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
            (
                "a,b,c\n1,2,3\n4,5",
                vec!["a", "b", "c"],
                vec![Some(4.), Some(5.), None],
            ),
            ("a,b\n1,2\n", vec!["a", "b"], vec![Some(1.), Some(2.)]),
            ("a,b\n1,2\n\n", vec!["a", "b"], vec![None, None]),
            (
                "\"a,b\",\"c\"\"d\",\"line\nname\"\r\n1,2,3\r\n4,5,6",
                vec!["a,b", "c\"d", "line\nname"],
                vec![Some(4.), Some(5.), Some(6.)],
            ),
        ] {
            let f = Fixture::new(raw.as_bytes());
            let s = open_small(&f, &CsvOptions::default());
            assert_eq!(s.metadata().names, names, "{raw:?}");
            assert_eq!(
                s.row(s.metadata().rows - 1, &cancel)
                    .unwrap()
                    .unwrap()
                    .values,
                values,
                "{raw:?}"
            );
            assert_eq!(fs::read(&f.0).unwrap(), raw.as_bytes());
        }
        for raw in [
            "a,b\n1,2,3\n4,5",
            "a,b\n1,2,3\n4,5,6,7",
            "a,a\n1,2",
            "a,b\n1,2, ",
            "a,b\n1,\"2",
            "x,time\n1",
            "a,b\n1,2,3",
        ] {
            let f = Fixture::new(raw.as_bytes());
            assert!(
                IndexedCsv::open(&f.0, &CsvOptions::default(), &cancel, |_, _| {}).is_err(),
                "{raw:?}"
            );
        }
        let f = Fixture::new(b"axis,v\n1,2,10\n2,4,20");
        let x = CsvOptions {
            numeric_x: true,
            time_column: Some(2),
            columns: vec![1],
            ..Default::default()
        };
        let s = open_small(&f, &x);
        assert_eq!(s.metadata().source_x.as_deref(), Some("N/A"));
        assert_eq!(s.metadata().names, ["v"]);
        assert_eq!(
            s.row(1, &cancel).unwrap().unwrap().raw_x.as_deref(),
            Some("20")
        );
        let f = Fixture::new(b"1,2\n3,4");
        let s = open_small(
            &f,
            &CsvOptions {
                header: false,
                ..Default::default()
            },
        );
        assert_eq!(s.metadata().names, ["C1", "C2"]);
        let f = Fixture::new(b"1,2\n3,4,5");
        assert!(
            IndexedCsv::open(
                &f.0,
                &CsvOptions {
                    header: false,
                    ..Default::default()
                },
                &cancel,
                |_, _| {}
            )
            .is_err()
        );
        let f = Fixture::new(b"a,b\n1,N/A\n2, ");
        let s = open_small(
            &f,
            &CsvOptions {
                allow_na: true,
                ..Default::default()
            },
        );
        assert_eq!(s.metadata().na_cells, 1);
        assert_eq!(s.metadata().blank_cells, 1);
    }

    #[test]
    fn csv_missing_headers_real_large_index_and_segments() {
        let mut raw = String::from("seq,value\n");
        // Exactly one implicit column, empty until the final record.
        for i in 0..70_000 {
            raw.push_str(&format!(
                "{},0.{},{}\n",
                i,
                "0".repeat(120),
                if i == 69_999 { "77" } else { "" }
            ));
        }
        assert!(raw.len() > 8 * 1024 * 1024);
        let f = Fixture::new(raw.as_bytes());
        let c = AtomicBool::new(false);
        let o = CsvOptions {
            numeric_x: true,
            time_column: Some(0),
            ..Default::default()
        };
        let mut progress = 0;
        let s = IndexedCsv::open(&f.0, &o, &c, |bytes, max| {
            assert!((progress..=max).contains(&bytes));
            progress = bytes;
        })
        .unwrap();
        assert_eq!(s.metadata().names, ["value", "N/A"]);
        assert_eq!(s.metadata().rows, 70_000);
        assert_eq!(s.row(0, &c).unwrap().unwrap().values[1], None);
        assert_eq!(s.row(69_999, &c).unwrap().unwrap().values[1], Some(77.));
        let query = s.query(&[1], s.metadata().extent, 32, &c).unwrap();
        assert_eq!(query[0].stats.n, 1);
        let parts = crate::index_plot_csv(&f.0, 0, true, &c).unwrap();
        assert!(parts.segments.len() > 1);
        assert_eq!(parts.resolved_header().unwrap(), ["seq", "value", "N/A"]);
        assert_eq!(fs::read(&f.0).unwrap(), raw.as_bytes());
    }

    #[test]
    fn csv_tail_requery_keeps_gaps_selected_columns_and_raw_x() {
        let f = Fixture::new(b"x,a,b,c\r\n 1 ,2,,4,,\"\"\r\n2,5\r\n3,7,8,9,");
        let o = CsvOptions {
            time_column: Some(0),
            numeric_x: true,
            columns: vec![2, 3],
            ..Default::default()
        };
        let c = AtomicBool::new(false);
        let s = open_small(&f, &o);
        assert_eq!(s.metadata().blank_cells, 3);
        assert_eq!(s.metadata().names, ["b", "c"]);
        let first = s.row(0, &c).unwrap().unwrap();
        assert_eq!(first.raw_x.as_deref(), Some(" 1 "));
        assert_eq!(first.values, [None, Some(4.)]);
        assert_eq!(s.row(1, &c).unwrap().unwrap().values, [None, None]);
        assert_eq!(s.row(2, &c).unwrap().unwrap().values, [Some(8.), Some(9.)]);
        let q = s.query(&[1], s.metadata().extent, 32, &c).unwrap();
        assert_eq!(q[0].stats.n, 2);
        assert!(q[0].points[1].gap);
        let limits = Limits {
            cells: 18,
            ..two_rows()
        };
        assert!(
            IndexedCsv::with_limits(&f.0, &o, &c, |_, _| {}, limits)
                .unwrap_err()
                .contains("cell limit")
        );
        let missing = Fixture::new(b"a,time\n1");
        assert!(IndexedCsv::open(&missing.0, &CsvOptions::default(), &c, |_, _| {}).is_err());
        let extra = Fixture::new(b"x,a,b,c\n1,2,3,4,,5,");
        assert!(IndexedCsv::open(&extra.0, &o, &c, |_, _| {}).is_err());
        let plain = Fixture::new(b"1,2\n3");
        assert!(
            IndexedCsv::open(
                &plain.0,
                &CsvOptions {
                    header: false,
                    ..Default::default()
                },
                &c,
                |_, _| {}
            )
            .is_err()
        );
    }
    #[test]
    fn exact_numeric_duplicates_across_blocks_and_predecessor_tie() {
        let f = Fixture::new(
            b"x,a,b\r\n 1.0 ,0,10\r\n1,2,20\r\n1e0,3,30\r\n3,4,40\r\n3,5,50\r\n5,6,60",
        );
        let o = CsvOptions {
            numeric_x: true,
            time_column: Some(0),
            ..Default::default()
        };
        let s = open_small(&f, &o);
        let c = AtomicBool::new(false);
        assert_eq!(s.metadata().rows, 6);
        assert_eq!(s.blocks.len(), 3);
        assert_eq!(s.metadata().extent, (1_000_000, 5_000_001));
        let first = s.nearest(1_000_000, &c).unwrap().unwrap();
        assert_eq!(first.row, 0);
        assert_eq!(first.raw_x.as_deref(), Some(" 1.0 "));
        assert_eq!(first.values[0], Some(0.));
        assert_eq!(s.nearest(2_000_000, &c).unwrap().unwrap().row, 2);
        assert_eq!(s.nearest(3_000_000, &c).unwrap().unwrap().row, 3);
        assert_eq!(s.nearest(4_000_000, &c).unwrap().unwrap().row, 4);
        assert_eq!(s.row(5, &c).unwrap().unwrap().line, 7);
        assert!(s.nearest(5_000_001, &c).unwrap().is_none());
    }
    #[test]
    fn strict_multiline_crlf_utf8_and_raw_explicit_time() {
        let f=Fixture::new("\u{feff}INFO\r\nTimestamp (s),\"备注\n字段\",测量\r\n\" 1700000000.000000001 \",\"带\"\"引号\r\n的注释\",1\r\n1700000000.000000003,\"其它\",N/A\r\n1700000000.000000004,\"尾\",".as_bytes());
        let o = CsvOptions {
            skip: 1,
            time_column: Some(0),
            allow_na: true,
            columns: vec![2],
            ..Default::default()
        };
        let s = open_small(&f, &o);
        let c = AtomicBool::new(false);
        assert_eq!(
            s.metadata().axis,
            CsvAxis::Time {
                unix: true,
                quantum: 1
            }
        );
        assert_eq!(s.metadata().names, ["测量"]);
        assert_eq!(s.metadata().blank_cells, 1);
        assert_eq!(s.metadata().na_cells, 1);
        let mut rows = vec![];
        s.visit_rows(s.metadata().extent, &c, |row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
        assert_eq!(rows.iter().map(|r| r.line).collect::<Vec<_>>(), [4, 6, 7]);
        assert_eq!(rows[0].raw_x.as_deref(), Some(" 1700000000.000000001 "));
        assert_eq!(rows[0].x, 1_700_000_000_000_000_001);
        assert_eq!(rows[1].values, [None]);
        assert_eq!(rows[2].values, [None]);
        assert_eq!(s.row(1, &c).unwrap(), Some(rows[1].clone()));
    }
    #[test]
    fn raw_order_and_exact_summary_boundary_gap() {
        let f = Fixture::new(b"a,b\n1,20\n,30\n-99,40\n5,50\n99,60\n6,70\n0,80");
        let s = open_small(&f, &CsvOptions::default());
        let c = AtomicBool::new(false);
        let t = s.query(&[0, 1], (1, 6), 1, &c).unwrap();
        assert_eq!(t[0].stats.n, 4);
        assert_eq!(t[0].stats.min, -99.);
        assert_eq!(t[0].stats.max, 99.);
        assert!((t[0].stats.mean - 2.75).abs() < 1e-10);
        assert_eq!(t[1].stats.n, 5);
        assert!((t[1].stats.mean - 50.).abs() < 1e-10);
        assert!(t[0].points.iter().all(|p| p.gap));
        assert!(t.iter().all(|v| v.points.len() <= 4));
        assert_eq!(s.nearest(1, &c).unwrap().unwrap().values[0], None);
        let mut rows = vec![];
        s.visit_rows((1, 6), &c, |row| {
            rows.push(row.row);
            Ok(())
        })
        .unwrap();
        assert_eq!(rows, [1, 2, 3, 4, 5]);
        let full = s.query(&[0], s.metadata().extent, 32, &c).unwrap();
        assert_eq!(
            full[0].points.iter().map(|p| p.row).collect::<Vec<_>>(),
            [0, 2, 3, 4, 5, 6]
        );
        assert!(full[0].points[1].gap);
        assert!(!full[0].points[2].gap);
    }
    #[test]
    fn invalid_source_reports_physical_line_and_data_row() {
        let c = AtomicBool::new(false);
        for (text, options, needle) in [
            (
                "x,a\n2,1\n1,2",
                CsvOptions {
                    numeric_x: true,
                    time_column: Some(0),
                    ..Default::default()
                },
                "physical line 3 (data row 2)",
            ),
            ("a,A\n1,2", CsvOptions::default(), "duplicate header"),
            ("a,b\n1,\"oops", CsvOptions::default(), "unclosed quote"),
            (
                "a,b\n1,2\n3,4,5",
                CsvOptions::default(),
                "expected 2 columns",
            ),
            ("a\nN/A", CsvOptions::default(), "invalid number"),
        ] {
            let f = Fixture::new(text.as_bytes());
            assert!(
                IndexedCsv::open(&f.0, &options, &c, |_, _| {})
                    .unwrap_err()
                    .contains(needle)
            );
        }
        let f = Fixture::new(b"a\n\xff");
        assert!(
            IndexedCsv::open(&f.0, &CsvOptions::default(), &c, |_, _| {})
                .unwrap_err()
                .contains("UTF-8")
        );
    }
    #[test]
    fn local_path_gate_rejects_invalid_prefix_before_opening() {
        assert!(IndexedCsv::validate_local_path(Path::new("relative.csv")).is_err());
        #[cfg(windows)]
        for path in [
            r"\\server\share\not-a-real-source.csv",
            r"\\?\UNC\server\share\not-a-real-source.csv",
            r"\\.\COM1",
            r"C:relative.csv",
            r"\rooted-without-volume.csv",
        ] {
            assert!(
                IndexedCsv::validate_local_path(Path::new(path)).is_err(),
                "{path}"
            );
        }
        // Only preflight the existing local temporary volume, no file open,
        // mapped-drive creation or network connection is part of this test.
        assert!(
            IndexedCsv::validate_local_path(&std::env::temp_dir().join("not-created.csv")).is_ok()
        );
    }
    #[test]
    fn hard_bounds_and_cancel() {
        let f = Fixture::new(b"a,b\n1,2\n3,4\n5,6");
        let o = CsvOptions::default();
        let c = AtomicBool::new(false);
        for l in [
            Limits {
                bytes: 4,
                ..Limits::default()
            },
            Limits {
                rows: 2,
                ..Limits::default()
            },
            Limits {
                cells: 5,
                ..Limits::default()
            },
            Limits {
                record: 2,
                ..Limits::default()
            },
            Limits {
                index: 1,
                ..Limits::default()
            },
        ] {
            assert!(IndexedCsv::with_limits(&f.0, &o, &c, |_, _| {}, l).is_err());
        }
        let mut progress = vec![];
        let s = IndexedCsv::open(&f.0, &o, &c, |a, b| progress.push((a, b))).unwrap();
        assert_eq!(progress.first().unwrap().0, 0);
        assert_eq!(progress.last().unwrap().0, progress.last().unwrap().1);
        c.store(true, Ordering::Release);
        assert!(s.query(&[0], (0, 3), 2, &c).is_err());
        assert!(s.row(0, &c).is_err());
        assert!(IndexedCsv::open(&f.0, &o, &c, |_, _| {}).is_err());
    }
    #[test]
    fn source_change_is_rejected_or_windows_sharing_denies_writer() {
        let f = Fixture::new(b"a\n1\n2\n3");
        let c = AtomicBool::new(false);
        let s = open_small(&f, &CsvOptions::default());
        match OpenOptions::new().append(true).open(&f.0) {
            Ok(mut writer) => {
                use std::io::Write;
                writer.write_all(b"\n4").unwrap();
                drop(writer);
                assert!(s.verify_current(&c).is_err());
            }
            Err(e) => {
                #[cfg(windows)]
                {
                    // Windows ERROR_SHARING_VIOLATION (32) can map to
                    // Uncategorized, rather than PermissionDenied. Denial
                    // must be the specific sharing/access error, not generic.
                    assert!(matches!(e.raw_os_error(), Some(32 | 5)), "{e:?}");
                    s.verify_current(&c).unwrap();
                    assert_eq!(s.row(2, &c).unwrap().unwrap().values, [Some(3.)]);
                    assert_eq!(fs::read(&f.0).unwrap(), b"a\n1\n2\n3");
                }
                #[cfg(not(windows))]
                panic!("{e}");
            }
        }
    }
    #[test]
    fn preview_stops_callback_but_verifies_entire_block_and_cache_is_exact() {
        let f = Fixture::new(b"a,b\n0,1\n0,2\n0,3");
        let c = AtomicBool::new(false);
        let mut s = open_small(&f, &CsvOptions::default());
        assert_eq!(s.metadata().nonzero, [false, true]);
        assert_eq!(
            s.nearest(0, &c).unwrap().unwrap().values,
            [Some(0.), Some(1.)]
        );
        assert_eq!(s.file.lock().unwrap().cache.as_ref().unwrap().rows.len(), 2);
        let mut called = 0;
        s.visit_rows_while((0, 3), &c, |_| {
            called += 1;
            Ok(false)
        })
        .unwrap();
        assert_eq!(called, 1);
        s.blocks[0].hash[0] ^= 1;
        assert!(s.visit_rows_while((0, 3), &c, |_| Ok(false)).is_err());
    }
    #[test]
    fn metadata_copies_and_oversized_cache_are_budgeted() {
        let c = AtomicBool::new(false);
        let f = Fixture::new(format!("{},b\n1,2\n2,3", "x".repeat(4096)).as_bytes());
        let o = CsvOptions {
            numeric_x: true,
            time_column: Some(0),
            ..Default::default()
        };
        assert!(
            IndexedCsv::with_limits(
                &f.0,
                &o,
                &c,
                |_, _| {},
                Limits {
                    index: 12 * 1024,
                    ..Limits::default()
                }
            )
            .unwrap_err()
            .contains("index exceeds")
        );
        let s = IndexedCsv::with_limits(
            &f.0,
            &o,
            &c,
            |_, _| {},
            Limits {
                index: 64 * 1024,
                cache_bytes: 1,
                ..Limits::default()
            },
        )
        .unwrap();
        assert_eq!(s.row(1, &c).unwrap().unwrap().values, [Some(3.)]);
        assert!(s.file.lock().unwrap().cache.is_none());
    }
    #[test]
    fn record_parser_chunk_edges_quotes_and_limit() {
        let input = b"\"a\"\"b\",x\r\n\"c\r\nd\",q\nend,";
        let mut r = RecordReader::new(BufReader::with_capacity(2, &input[..]), 0, 1, 64);
        let c = AtomicBool::new(false);
        let a = r.next(&c).unwrap().unwrap();
        assert_eq!(a.cells, ["a\"b", "x"]);
        let b = r.next(&c).unwrap().unwrap();
        assert_eq!(b.line, 2);
        assert_eq!(b.cells, ["c\r\nd", "q"]);
        let d = r.next(&c).unwrap().unwrap();
        assert_eq!(d.line, 4);
        assert_eq!(d.cells, ["end", ""]);
        assert!(r.next(&c).unwrap().is_none());
    }
}
