//! Worker-only pull replay. Pause by withholding pulls; cancel by dropping the
//! reader or setting the seek flag. No background queues or implicit UI loads.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
mod playback;
pub use playback::{CsvPlayback, PlaybackBatch, PlaybackState};
const RECORD: usize = 1024 * 1024;
const FIELD: usize = 64 * 1024;
const COLS: usize = 1024;

#[derive(Clone, Debug)]
pub struct CsvConfig {
    /// Physical lines before the mandatory column header.
    pub skip: usize,
    /// Zero-based numeric timestamp column, in seconds; None uses data row index.
    pub time: Option<usize>,
    /// Zero-based source indices, in output order. Empty selects all except time.
    pub columns: Vec<usize>,
}
#[derive(Debug, PartialEq)]
pub enum Cell {
    Value(f64),
    Missing,
    Invalid,
}
#[derive(Debug, PartialEq)]
pub struct CsvRow {
    pub index: u64,
    pub time: f64,
    pub values: Vec<Cell>,
}
impl CsvRow {
    /// Delay relative to the prior row at a finite, positive playback rate.
    pub fn delay_from(&self, previous: &Self, speed: f64) -> io::Result<Duration> {
        if !speed.is_finite() || speed <= 0. {
            return Err(bad("invalid playback speed"));
        }
        Duration::try_from_secs_f64((self.time - previous.time) / speed)
            .map_err(|_| bad("invalid replay interval"))
    }
}
fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
// A physical line may span several buffer fills; never read past the budget.
pub(crate) fn line(r: &mut impl BufRead, b: &mut Vec<u8>) -> io::Result<bool> {
    let n = r.take((RECORD + 1 - b.len()) as u64).read_until(b'\n', b)?;
    if b.len() > RECORD {
        return Err(bad("CSV record exceeds 1 MiB"));
    }
    Ok(n != 0)
}
pub(crate) fn record(r: &mut impl BufRead) -> io::Result<Option<Vec<String>>> {
    let mut b = Vec::new();
    let mut fields = Vec::new();
    let mut field = Vec::new();
    let mut quoted = false;
    let mut closed = false;
    loop {
        let start = b.len();
        if !line(r, &mut b)? {
            if quoted {
                return Err(bad("unterminated CSV quote"));
            }
            return Ok(None);
        }
        let chunk = &b[start..];
        let content = if let Some(x) = chunk.strip_suffix(b"\n") {
            x.strip_suffix(b"\r").unwrap_or(x)
        } else {
            chunk
        };
        for &v in content.iter().chain(std::iter::once(&b',')) {
            if quoted {
                if v == b'"' {
                    quoted = false;
                    closed = true
                } else {
                    field.push(v)
                }
            } else if v == b',' {
                if fields.len() == COLS {
                    return Err(bad("too many CSV columns"));
                }
                fields.push(
                    String::from_utf8(std::mem::take(&mut field))
                        .map_err(|_| bad("expected UTF-8 CSV"))?,
                );
                closed = false;
            } else if v == b'"' && (closed || field.is_empty()) {
                if closed {
                    field.push(v)
                }
                quoted = true;
                closed = false;
            } else if closed || v == b'"' {
                return Err(bad("unexpected CSV quote or trailing characters"));
            } else {
                field.push(v)
            }
            if field.len() > FIELD {
                return Err(bad("CSV field exceeds 64 KiB"));
            }
        }
        if !quoted {
            return Ok(Some(fields));
        }
        // The synthetic delimiter above belongs to no field. Preserve embedded EOL.
        field.pop();
        field.extend_from_slice(&chunk[content.len()..]);
        if field.len() > FIELD {
            return Err(bad("CSV field exceeds 64 KiB"));
        }
    }
}

pub struct CsvReplay<R> {
    reader: R,
    config: CsvConfig,
    headers: Vec<String>,
    start: u64,
    index: u64,
    last: Option<f64>,
    failed: bool,
}
impl CsvReplay<BufReader<File>> {
    pub fn open(path: &Path, config: CsvConfig) -> io::Result<Self> {
        Self::new(
            BufReader::new(super::csv_preview::open_csv(path).map_err(io::Error::other)?),
            config,
        )
    }
}
impl<R: BufRead + Seek> CsvReplay<R> {
    pub fn new(reader: R, config: CsvConfig) -> io::Result<Self> {
        Self::new_with_cancel(reader, config, &AtomicBool::new(false))
    }
    pub fn new_with_cancel(
        mut reader: R,
        mut config: CsvConfig,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        if config.columns.len() > COLS {
            return Err(bad("too many selected columns"));
        }
        reader.rewind()?;
        let mut bom = [0; 3];
        match reader.read_exact(&mut bom) {
            Ok(()) if bom == [239, 187, 191] => {}
            Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => return Err(e),
            _ => reader.rewind()?,
        }

        let mut scratch = Vec::new();
        for _ in 0..config.skip {
            check(cancel)?;
            scratch.clear();
            if !line(&mut reader, &mut scratch)? {
                return Err(bad("missing CSV header"));
            }
        }
        check(cancel)?;
        let headers = record(&mut reader)?.ok_or_else(|| bad("missing CSV header"))?;
        let n = headers.len();
        if headers.iter().any(|s| s.trim().is_empty()) || config.time.is_some_and(|i| i >= n) {
            return Err(bad("empty header or invalid time column"));
        }
        if config.columns.is_empty() {
            config.columns = (0..n).filter(|&i| Some(i) != config.time).collect()
        }
        let mut seen = [false; COLS];
        if config.columns.is_empty()
            || config
                .columns
                .iter()
                .any(|&i| i >= n || Some(i) == config.time || std::mem::replace(&mut seen[i], true))
        {
            return Err(bad("invalid or duplicate CSV channel"));
        }
        let start = reader.stream_position()?;
        Ok(Self {
            reader,
            config,
            headers,
            start,
            index: 0,
            last: None,
            failed: false,
        })
    }
    pub fn headers(&self) -> &[String] {
        &self.headers
    }
    pub fn columns(&self) -> &[usize] {
        &self.config.columns
    }
    pub fn rewind(&mut self) -> io::Result<()> {
        self.failed = true;
        self.reader.seek(SeekFrom::Start(self.start))?;
        self.failed = false;
        self.index = 0;
        self.last = None;
        Ok(())
    }
    /// Linear, constant-memory seek. Next pull returns the zero-based data row.
    /// Cancellation leaves the cursor at the last fully consumed record.
    pub fn seek_row(&mut self, index: u64, cancel: &AtomicBool) -> io::Result<()> {
        check(cancel)?;
        if self.failed || index < self.index {
            self.rewind()?
        }
        while self.index < index {
            check(cancel)?;
            if self.next_row()?.is_none() {
                return Err(bad("seek beyond end"));
            }
        }
        Ok(())
    }
    /// Strict width and non-decreasing numeric time. A malformed record stops
    /// replay until rewind. Blank physical rows are not silently discarded.
    pub fn next_row(&mut self) -> io::Result<Option<CsvRow>> {
        if self.failed {
            return Err(bad("rewind after CSV error"));
        }
        self.failed = true;
        let Some(row) = record(&mut self.reader)? else {
            self.failed = false;
            return Ok(None);
        };
        if row.len() != self.headers.len() {
            return Err(bad("CSV row width differs from header"));
        }
        let number = |i: usize| row[i].trim().parse::<f64>().ok().filter(|x| x.is_finite());
        let time = match self.config.time {
            Some(i) => number(i).ok_or_else(|| bad("invalid CSV timestamp"))?,
            None => self.index as f64,
        };
        if self.last.is_some_and(|x| x > time) {
            return Err(bad("CSV timestamp went backwards"));
        }
        let values = self
            .config
            .columns
            .iter()
            .map(|&i| {
                if row[i].trim().is_empty() {
                    Cell::Missing
                } else {
                    number(i).map_or(Cell::Invalid, Cell::Value)
                }
            })
            .collect();
        let index = self.index;
        self.index += 1;
        self.last = Some(time);
        self.failed = false;
        Ok(Some(CsvRow {
            index,
            time,
            values,
        }))
    }
}
fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufWriter, Cursor, Write};
    fn config() -> CsvConfig {
        CsvConfig {
            skip: 0,
            time: None,
            columns: vec![],
        }
    }
    #[test]
    fn quoted_projection_seek_and_pacing() {
        let src = "\u{feff}messy \"info\r\nt,\"a,b\",\"q\"\"x\",memo\r\n1.5,,NaN,\"abc\r\ndef\"\r\n2,3,4,x";
        let mut r = CsvReplay::new(
            BufReader::with_capacity(1, Cursor::new(src)),
            CsvConfig {
                skip: 1,
                time: Some(0),
                columns: vec![2, 1],
            },
        )
        .unwrap();
        assert_eq!(r.headers(), ["t", "a,b", "q\"x", "memo"]);
        let a = r.next_row().unwrap().unwrap();
        assert_eq!(a.values, [Cell::Invalid, Cell::Missing]);
        let b = r.next_row().unwrap().unwrap();
        assert_eq!(b.values, [Cell::Value(4.), Cell::Value(3.)]);
        assert_eq!(b.delay_from(&a, 2.).unwrap(), Duration::from_millis(250));
        assert!(b.delay_from(&a, 0.).is_err());
        assert!(r.next_row().unwrap().is_none());
        r.seek_row(1, &AtomicBool::new(false)).unwrap();
        assert_eq!(r.next_row().unwrap(), Some(b));
    }
    #[test]
    fn limits_and_invalid_inputs() {
        for s in [
            "a,".repeat(COLS),
            "x".repeat(FIELD + 1),
            "x,".repeat(RECORD),
            "\"a\"b".into(),
            "\"a".into(),
        ] {
            assert!(CsvReplay::new(Cursor::new(s), config()).is_err());
        }
        for columns in [vec![1, 1], vec![0], vec![2]] {
            assert!(
                CsvReplay::new(
                    Cursor::new("t,a"),
                    CsvConfig {
                        time: Some(0),
                        columns,
                        ..config()
                    }
                )
                .is_err()
            );
        }
        for tail in ["1,2", "3", "NaN,2", "3,\"oops"] {
            let mut r = CsvReplay::new(
                Cursor::new(format!("t,v\n2,1\n{tail}")),
                CsvConfig {
                    time: Some(0),
                    ..config()
                },
            )
            .unwrap();
            r.next_row().unwrap();
            assert!(r.next_row().is_err());
            assert!(r.next_row().is_err());
            r.rewind().unwrap();
            assert_eq!(r.next_row().unwrap().unwrap().index, 0);
        }
    }
    #[test]
    fn large_local_file_streams_past_preview_budget() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!(
            "janus-replay-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut w = BufWriter::new(File::create_new(&path)?);
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let temp = Temp(path);
        writeln!(w, "a,b")?;
        for i in 0..120000 {
            writeln!(w, "{i},-12.25")?;
        }
        w.flush()?;
        drop(w);
        assert!(crate::read_csv_preview(&temp.0).is_err());
        let mut r = CsvReplay::open(&temp.0, config())?;
        assert_eq!(
            r.seek_row(100, &AtomicBool::new(true)).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(r.next_row()?.unwrap().index, 0);
        r.seek_row(119999, &AtomicBool::new(false))?;
        let row = r.next_row()?.unwrap();
        assert_eq!(row.time, 119999.);
        assert_eq!(row.values, [Cell::Value(119999.), Cell::Value(-12.25)]);
        assert!(r.next_row()?.is_none());
        Ok(())
    }
}
