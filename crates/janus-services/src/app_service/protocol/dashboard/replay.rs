//! Read-only, pull-paced dashboard recording source. No AppService connection,
//! transport, device identity, or recording sink is ever created. Call disk
//! operations on the worker, and publish snapshots (shared Arc records) to UI.
use super::{Feed, FeedOrigin, ProtocolRecord, RecordingIdentity, Window};
use crate::csv_replay::{PlaybackState, line, record};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Same display-ring bounds as live protocol records. This is intentional:
// replaying a very large file does not turn the dashboard into a CSV indexer.
const HISTORY_ROWS: usize = 256;
const HISTORY_BYTES: usize = 1 << 20;
const POLL_ROWS: usize = 128;
const POLL_BYTES: usize = 256 * 1024;
const MAX_FIELDS: usize = 1024;
const MAX_KEY_BYTES: usize = 128;
const LONG_HEADER: [&str; 4] = ["TimeMs", "Field", "Value", "Text"];
const ROUTE: &str = "recording";

#[derive(Clone, Debug, PartialEq)]
pub enum Clock {
    /// Exact integer milliseconds; timestamps must be nondecreasing.
    Milliseconds(String),
    /// Finite nonnegative seconds, rounded to the dashboard's milliseconds.
    Seconds(String),
    /// No recorded clock. Explicit sampling frequency, never guessed.
    SampleRateHz(f64),
}
#[derive(Clone, Debug, PartialEq)]
pub enum Format {
    /// The existing Janus long `TimeMs,Field,Value,Text` numeric recording.
    /// One *physical record* is one sample: identical timestamps cannot prove
    /// that independent fields came from the same original decoded frame.
    JanusLong,
    /// A header plus one complete CSV row per sample. Exact names are used,
    /// duplicate headers rejected, and empty/nonfinite/invalid fields absent.
    Wide {
        skip: usize,
        clock: Clock,
        fields: Vec<String>,
    },
}
#[derive(Debug)]
enum Schema {
    Long,
    Wide {
        width: usize,
        time: Option<usize>,
        clock: Clock,
        fields: Vec<(usize, String)>,
    },
}
#[derive(Debug)]
pub struct Poll {
    pub changed: bool,
    pub state: PlaybackState,
    pub wake_after: Option<Duration>,
    /// A malformed later record never discards the valid preceding prefix.
    pub error: Option<io::Error>,
}
pub struct Recording<R> {
    reader: R,
    schema: Schema,
    data_start: u64,
    feed: Feed,
    used: usize,
    state: PlaybackState,
    speed: f64,
    credit: Duration,
    base: Option<u64>,
    last_parsed: Option<u64>,
    last_seconds: Option<f64>,
    file_stamp: Option<(u64, std::time::SystemTime)>,
    index: u64,
    pending: Option<ProtocolRecord>,
}
fn bad(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}
fn key(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_KEY_BYTES && !name.chars().any(char::is_control)
}
fn empty_feed() -> Feed {
    Feed {
        origin: FeedOrigin::Recording(RecordingIdentity(Arc::new(()))),
        started: Instant::now(),
        window: Window::default(),
        raw: Default::default(),
        raw_supported: false,
        paused: false,
        closed: false,
        projection_cursor: None,
    }
}
fn parse_millis(s: &str) -> io::Result<u64> {
    s.trim()
        .parse::<u64>()
        .map_err(|_| bad("invalid recording timestamp in milliseconds"))
}
fn seconds_to_ms(s: f64) -> io::Result<u64> {
    // Reject saturation. u64::MAX rounds to 2^64 in f64, so the comparison
    // must be strict; an unrepresentable position is not time zero.
    let ms = (s * 1000.).round();
    if !s.is_finite() || s < 0. || !ms.is_finite() || ms >= u64::MAX as f64 {
        return Err(bad("recording timestamp out of range"));
    }
    Ok(ms as u64)
}
fn number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|x| x.is_finite())
}
impl Recording<BufReader<File>> {
    pub fn open(path: &Path, format: Format, cancel: &AtomicBool) -> io::Result<Self> {
        check(cancel)?;
        let file = crate::csv_preview::open_csv(path).map_err(io::Error::other)?;
        let metadata = file.metadata()?;
        let stamp = (metadata.len(), metadata.modified()?);
        let mut player = Self::new(BufReader::new(file), format, cancel)?;
        player.file_stamp = Some(stamp);
        player.verify_source()?;
        Ok(player)
    }
    /// Refuse common mutations of the still-open file (growth, truncation or
    /// a changed modification timestamp). The reader never reopens a path
    /// or claims a cryptographic integrity guarantee for arbitrary CSV.
    pub fn verify_source(&mut self) -> io::Result<()> {
        let metadata = self.reader.get_ref().metadata()?;
        let observed = (metadata.len(), metadata.modified()?);
        if self.file_stamp.is_some_and(|stamp| stamp != observed) {
            if self.state != PlaybackState::Failed {
                self.state = PlaybackState::Failed;
                self.feed.window.errors += 1;
            }
            self.pending = None;
            return Err(bad("recording source changed"));
        }
        Ok(())
    }
}
impl<R: BufRead + Seek> Recording<R> {
    pub fn new(mut reader: R, format: Format, cancel: &AtomicBool) -> io::Result<Self> {
        check(cancel)?;
        reader.rewind()?;
        let mut bom = [0; 3];
        match reader.read_exact(&mut bom) {
            Ok(()) if bom == [239, 187, 191] => {}
            Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => return Err(e),
            _ => reader.rewind()?,
        }
        let skip = match &format {
            Format::JanusLong => 0,
            Format::Wide { skip, .. } => *skip,
        };
        let mut scratch = Vec::new();
        for _ in 0..skip {
            check(cancel)?;
            scratch.clear();
            if !line(&mut reader, &mut scratch)? {
                return Err(bad("missing recording header"));
            }
        }
        let headers = record(&mut reader)?.ok_or_else(|| bad("missing recording header"))?;
        check(cancel)?;
        let schema = match format {
            Format::JanusLong => {
                if headers.iter().map(String::as_str).ne(LONG_HEADER) {
                    return Err(bad("expected the Janus protocol CSV header"));
                }
                Schema::Long
            }
            Format::Wide { clock, fields, .. } => {
                // Infer only from complete bounded evidence; malformed later
                // records still fail at playback after the preceding valid prefix.
                use crate::indexed_csv::{
                    HeaderEvidence, MAX_INDEXED_CSV_BYTES, MAX_INDEXED_CSV_CELLS,
                    MAX_INDEXED_CSV_ROWS, resolve_header,
                };
                let start = reader.stream_position()?;
                let size = reader.seek(SeekFrom::End(0))?;
                reader.seek(SeekFrom::Start(start))?;
                let mut evidence = HeaderEvidence::default();
                let mut complete = size <= MAX_INDEXED_CSV_BYTES;
                let mut rows = 0;
                let mut cells = headers.len() as u64;
                while complete {
                    check(cancel)?;
                    match record(&mut reader) {
                        Ok(Some(row)) => {
                            rows += 1;
                            cells = cells.saturating_add(row.len() as u64);
                            if rows > MAX_INDEXED_CSV_ROWS || cells > MAX_INDEXED_CSV_CELLS {
                                complete = false;
                            } else {
                                evidence.observe(&row);
                            }
                        }
                        Ok(None) => break,
                        Err(_) => {
                            complete = false;
                        }
                    }
                }
                reader.seek(SeekFrom::Start(start))?;
                let width = if complete {
                    evidence.width(&headers)
                } else {
                    headers.len()
                };
                let headers = resolve_header(&headers, width, false)
                    .map_err(|_| bad("invalid or duplicate recording header"))?;
                if headers.iter().any(|name| !key(name))
                    || headers.iter().collect::<HashSet<_>>().len() != headers.len()
                    || fields.len() > MAX_FIELDS
                {
                    return Err(bad("invalid or duplicate recording header"));
                }
                let time = match &clock {
                    Clock::Milliseconds(name) | Clock::Seconds(name) => Some(
                        headers
                            .iter()
                            .position(|h| h == name)
                            .ok_or_else(|| bad("recording time column not found"))?,
                    ),
                    Clock::SampleRateHz(rate) if rate.is_finite() && *rate > 0. => None,
                    Clock::SampleRateHz(_) => return Err(bad("invalid recording sampling rate")),
                };
                let selected = if fields.is_empty() {
                    headers
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| Some(*i) != time)
                        .map(|(i, h)| (i, h.clone()))
                        .collect::<Vec<_>>()
                } else {
                    fields
                        .iter()
                        .map(|name| {
                            let i = headers
                                .iter()
                                .position(|h| h == name)
                                .ok_or_else(|| bad("recording field not found"))?;
                            Ok((i, name.clone()))
                        })
                        .collect::<io::Result<Vec<_>>>()?
                };
                if selected.is_empty()
                    || selected.iter().any(|(i, _)| Some(*i) == time)
                    || selected
                        .iter()
                        .map(|(i, _)| i)
                        .collect::<HashSet<_>>()
                        .len()
                        != selected.len()
                {
                    return Err(bad("invalid or duplicate selected recording field"));
                }
                Schema::Wide {
                    width: headers.len(),
                    time,
                    clock,
                    fields: selected,
                }
            }
        };
        let data_start = reader.stream_position()?;
        Ok(Self {
            reader,
            schema,
            data_start,
            feed: empty_feed(),
            used: 0,
            state: PlaybackState::Paused,
            speed: 1.,
            credit: Duration::ZERO,
            base: None,
            last_parsed: None,
            last_seconds: None,
            file_stamp: None,
            index: 0,
            pending: None,
        })
    }
    /// Wide CSV headers are known before playback. Long recording names are
    /// discovered in the original records; absence cannot be inferred early.
    pub fn wide_fields(&self) -> Option<impl Iterator<Item = &str>> {
        match &self.schema {
            Schema::Wide { fields, .. } => Some(fields.iter().map(|(_, name)| name.as_str())),
            Schema::Long => None,
        }
    }
    /// A bounded immutable display snapshot; the file stays in the worker.
    pub fn feed(&self) -> &Feed {
        &self.feed
    }
    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn speed(&self) -> f64 {
        self.speed
    }
    pub fn set_speed(&mut self, speed: f64) -> io::Result<()> {
        if !speed.is_finite() || speed <= 0. {
            return Err(bad("invalid recording playback speed"));
        }
        self.speed = speed;
        Ok(())
    }
    pub fn play(&mut self) {
        if self.state == PlaybackState::Paused {
            self.state = PlaybackState::Playing;
        }
    }
    pub fn pause(&mut self) {
        if self.state == PlaybackState::Playing {
            self.state = PlaybackState::Paused;
        }
    }
    pub fn cancel(&mut self) {
        self.pending = None;
        self.state = PlaybackState::Cancelled;
    }
    /// Worker-only reset. Every successful seek creates a new generation and
    /// clears all retained rows, even when reloading the same local file.
    pub fn seek(&mut self, row: u64, cancel: &AtomicBool) -> io::Result<()> {
        self.pending = None;
        self.credit = Duration::ZERO;
        self.feed = empty_feed();
        self.used = 0;
        let result = (|| {
            check(cancel)?;
            self.reader.seek(SeekFrom::Start(self.data_start))?;
            self.index = 0;
            self.base = None;
            self.last_parsed = None;
            self.last_seconds = None;
            // Validate the requested record as well as its prefix. Hold it
            // for Play so the paused window remains empty and the first
            // admitted row pays no delay from the skipped prefix.
            for i in 0..=row {
                check(cancel)?;
                let next = self
                    .read_next()?
                    .ok_or_else(|| bad("recording seek beyond end"))?;
                if i == row {
                    check(cancel)?;
                    self.pending = Some(next);
                }
            }
            Ok(())
        })();
        // Cursor identifies the count of preceding records at the selected
        // position; the display stays empty until playback admits a real row.
        if result.is_ok() {
            self.feed.window.cursor = row;
        }
        self.state = match &result {
            Ok(()) => PlaybackState::Paused,
            Err(_) if cancel.load(Ordering::Relaxed) => PlaybackState::Cancelled,
            Err(_) => PlaybackState::Failed,
        };
        result
    }
    fn read_next(&mut self) -> io::Result<Option<ProtocolRecord>> {
        let Some(row) = record(&mut self.reader)? else {
            return Ok(None);
        };
        let (time, fields, text) = match &self.schema {
            Schema::Long => {
                if !(2..=LONG_HEADER.len()).contains(&row.len()) || !key(&row[1]) {
                    return Err(bad("invalid Janus recording record"));
                }
                let time = parse_millis(&row[0])?;
                // A text row uses numeric zero as an export placeholder. Never
                // introduce that zero into waveform data. Empty text is not
                // distinguishable from numeric zero in this v1 long CSV.
                if let Some(value) = row.get(3).filter(|s| !s.is_empty()) {
                    (time, vec![], vec![(row[1].clone(), value.clone())])
                } else {
                    (
                        time,
                        row.get(2)
                            .and_then(|cell| number(cell))
                            .map(|n| vec![(row[1].clone(), n)])
                            .unwrap_or_default(),
                        vec![],
                    )
                }
            }
            Schema::Wide {
                width,
                time,
                clock,
                fields,
            } => {
                if !crate::indexed_csv::plot_row_fits(&row, *width, true, *time) {
                    return Err(bad("recording row width differs from header"));
                }
                let time = match clock {
                    Clock::Milliseconds(_) => parse_millis(&row[time.unwrap()])?,
                    Clock::Seconds(_) => {
                        let seconds = number(&row[time.unwrap()])
                            .ok_or_else(|| bad("invalid recording time"))?;
                        if self.last_seconds.is_some_and(|last| last > seconds) {
                            return Err(bad("recording timestamp went backwards"));
                        }
                        let ms = seconds_to_ms(seconds)?;
                        self.last_seconds = Some(seconds);
                        ms
                    }
                    Clock::SampleRateHz(rate) => seconds_to_ms(self.index as f64 / rate)?,
                };
                let fields = fields
                    .iter()
                    .filter_map(|(i, name)| {
                        row.get(*i)
                            .and_then(|cell| number(cell))
                            .map(|n| (name.clone(), n))
                    })
                    .collect();
                (time, fields, vec![])
            }
        };
        if self.last_parsed.is_some_and(|prev| prev > time) {
            return Err(bad("recording timestamp went backwards"));
        }
        let base = *self.base.get_or_insert(time);
        self.last_parsed = Some(time);
        self.index = self
            .index
            .checked_add(1)
            .ok_or_else(|| bad("recording index overflow"))?;
        let row = ProtocolRecord {
            seq: self.index,
            time_ms: time - base,
            route: ROUTE.into(),
            rpc: None,
            gh: None,
            metadata: vec![],
            fields,
            text,
        };
        if row.cost() > HISTORY_BYTES {
            return Err(bad("recording row exceeds dashboard history budget"));
        }
        if self.feed.host_time(row.time_ms).is_none() {
            return Err(bad("recording clock outside display range"));
        }
        Ok(Some(row))
    }
    fn append(&mut self, row: ProtocolRecord) {
        let cost = row.cost();
        self.feed.window.cursor = row.seq;
        while !self.feed.window.rows.is_empty()
            && (self.feed.window.rows.len() >= HISTORY_ROWS || self.used + cost > HISTORY_BYTES)
        {
            self.used -= self.feed.window.rows.pop_front().unwrap().cost();
        }
        self.used += cost;
        self.feed.window.rows.push_back(Arc::new(row));
    }
    /// Supply elapsed active playback time, not time spent paused. A single
    /// poll is bounded by rows and payload; never sleep on the caller thread.
    pub fn poll(&mut self, elapsed: Duration, cancel: &AtomicBool) -> Poll {
        let before = (self.state, self.feed.watermark());
        let mut error = None;
        let mut wake_after = None;
        if matches!(self.state, PlaybackState::Paused | PlaybackState::Playing)
            && cancel.load(Ordering::Relaxed)
        {
            self.cancel();
        }
        if self.state == PlaybackState::Playing {
            match self.advance(elapsed, cancel) {
                Ok(wake) => wake_after = wake,
                Err(_) if cancel.load(Ordering::Relaxed) => self.cancel(),
                Err(e) => {
                    self.state = PlaybackState::Failed;
                    self.feed.window.errors += 1;
                    error = Some(e);
                }
            }
        }
        Poll {
            changed: before != (self.state, self.feed.watermark()),
            state: self.state,
            wake_after,
            error,
        }
    }
    fn advance(&mut self, elapsed: Duration, cancel: &AtomicBool) -> io::Result<Option<Duration>> {
        self.credit = self.credit.saturating_add(
            Duration::try_from_secs_f64(elapsed.as_secs_f64() * self.speed)
                .unwrap_or(Duration::MAX),
        );
        let mut used = 0;
        for _ in 0..POLL_ROWS {
            check(cancel)?;
            if self.pending.is_none() {
                self.pending = self.read_next()?;
            }
            check(cancel)?;
            let Some(next) = &self.pending else {
                self.state = PlaybackState::Completed;
                return Ok(None);
            };
            let cost = next.cost();
            if used > 0 && used + cost > POLL_BYTES {
                return Ok(Some(Duration::ZERO));
            }
            if let Some(last) = self.feed.window.rows.back() {
                let delay = Duration::from_millis(next.time_ms - last.time_ms);
                if delay > self.credit {
                    let wait = (delay - self.credit).as_secs_f64() / self.speed;
                    return Ok(Some(Duration::from_secs_f64(wait.clamp(0.000001, 0.1))));
                }
                self.credit -= delay;
            }
            used += cost;
            let next = self.pending.take().unwrap();
            self.append(next);
        }
        Ok(Some(Duration::ZERO))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::{Field, Group, Value};
    use std::io::Cursor;
    fn cancel() -> AtomicBool {
        AtomicBool::new(false)
    }
    fn wide(data: &str, clock: Clock) -> Recording<Cursor<&str>> {
        Recording::new(
            Cursor::new(data),
            Format::Wide {
                skip: 0,
                clock,
                fields: vec![],
            },
            &cancel(),
        )
        .unwrap()
    }
    #[test]
    fn exact_wide_rows_duplicate_timestamps_and_pause() {
        let mut r = wide(
            "TimeMs,x,y\n1000,1,\n1000,2,3\n1040,NaN,7\n1100,8,9",
            Clock::Milliseconds("TimeMs".into()),
        );
        assert!(r.feed().is_recording());
        assert!(
            r.feed().binding().is_none()
                && r.feed().session().is_none()
                && r.feed().route().is_none()
        );
        assert!(!r.feed().raw_supported());
        r.play();
        assert!(r.poll(Duration::ZERO, &cancel()).changed);
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[Field::Signal("x"), Field::Signal("y")],
            128,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].time_ms, 0);
        assert_eq!(rows[1].time_ms, 0);
        assert_eq!(rows[0].values, vec![Some(Value::Number(1.)), None]);
        assert_eq!(
            rows[1].values,
            vec![Some(Value::Number(2.)), Some(Value::Number(3.))]
        );
        r.pause();
        assert!(!r.poll(Duration::from_secs(60), &cancel()).changed);
        r.play();
        r.poll(Duration::from_millis(40), &cancel());
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[Field::Signal("x"), Field::Signal("y")],
            128,
        );
        assert_eq!(rows[2].values, vec![None, Some(Value::Number(7.))]);
        r.set_speed(2.).unwrap();
        let poll = r.poll(Duration::from_millis(30), &cancel());
        assert_eq!(poll.state, PlaybackState::Completed);
        assert_eq!(r.feed().rows().count(), 4);
    }
    #[test]
    fn csv_missing_headers_fixed_width_and_explicit_blanks() {
        let mut r = wide(
            "time,N/A,,N/A 2,\n0,1,2,3,,\n1,4,5,6,7,8",
            Clock::Milliseconds("time".into()),
        );
        r.play();
        let poll = r.poll(Duration::from_millis(10), &cancel());
        assert_eq!(poll.state, PlaybackState::Completed);
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[Field::Signal("N/A 3"), Field::Signal("N/A 5")],
            128,
        );
        assert_eq!(rows[0].values, [Some(Value::Number(2.)), None]);
        assert_eq!(
            rows[1].values,
            [Some(Value::Number(5.)), Some(Value::Number(8.))]
        );
        let mut r = wide("a,b,,,\n1,2,\n3,4,,", Clock::SampleRateHz(25.));
        r.play();
        assert_eq!(
            r.poll(Duration::from_secs(1), &cancel()).state,
            PlaybackState::Completed
        );
    }
    #[test]
    fn csv_missing_headers_replay_matrix() {
        for (raw, names) in [
            ("a,b,,,\n1,2\n3,4", vec!["a", "b"]),
            ("a,b\n1,2,3,\n4,5,6", vec!["a", "b", "N/A"]),
            ("a,,\"\",b\n1,2,3,4", vec!["a", "N/A", "N/A 2", "b"]),
            ("a,b\n1,2,,,\n3,4,\"\",", vec!["a", "b"]),
            ("a,b,c\n1,2,3\n4,5", vec!["a", "b", "c"]),
            ("a,b\n1,2\n\n", vec!["a", "b"]),
        ] {
            let mut r = wide(raw, Clock::SampleRateHz(25.));
            assert_eq!(r.wide_fields().unwrap().collect::<Vec<_>>(), names);
            r.play();
            assert_eq!(
                r.poll(Duration::from_secs(1), &cancel()).state,
                PlaybackState::Completed,
                "{raw:?}"
            );
        }
        let mut r = wide("a,b\n1,2,3\n4,5", Clock::SampleRateHz(25.));
        r.play();
        assert_eq!(
            r.poll(Duration::from_secs(1), &cancel()).state,
            PlaybackState::Failed
        );
        let fmt = Format::Wide {
            skip: 1,
            clock: Clock::Milliseconds("N/A".into()),
            fields: vec!["b".into()],
        };
        let mut r = Recording::new(
            Cursor::new("\u{feff}meta\r\na,b\r\n1,2,0\r\n3,4,10"),
            fmt,
            &cancel(),
        )
        .unwrap();
        r.play();
        assert_eq!(
            r.poll(Duration::from_secs(1), &cancel()).state,
            PlaybackState::Completed
        );
        assert_eq!(r.wide_fields().unwrap().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn wide_header_authoritative_empty_surplus_and_omitted_tail_are_compatible() {
        let mut r = wide(
            "TimeMs,x,y\n0,7,8,\n1,9\n2,10,0\n3,11,12,nonempty",
            Clock::Milliseconds("TimeMs".into()),
        );
        r.play();
        let poll = r.poll(Duration::from_millis(10), &cancel());
        assert_eq!(poll.state, PlaybackState::Failed);
        assert!(poll.error.is_some());
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[Field::Signal("x"), Field::Signal("y")],
            128,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].values,
            vec![Some(Value::Number(7.)), Some(Value::Number(8.))]
        );
        assert_eq!(rows[1].values, vec![Some(Value::Number(9.)), None]);
        assert_eq!(
            rows[2].values,
            vec![Some(Value::Number(10.)), Some(Value::Number(0.))]
        );
        assert_eq!(r.feed().watermark(), (3, 1, 0));

        for data in ["x,t\n7", "x,t\n7,", "x,t\n7,0, "] {
            let mut r = wide(data, Clock::Milliseconds("t".into()));
            r.play();
            assert_eq!(
                r.poll(Duration::ZERO, &cancel()).state,
                PlaybackState::Failed
            );
            assert_eq!(r.feed().rows().count(), 0);
        }
    }
    #[test]
    fn long_optional_trailing_cells_do_not_invent_fields() {
        let data = "TimeMs,Field,Value,Text\n0,x,7\n1,y\n2,x,0\n3,x,1,,";
        let mut r = Recording::new(Cursor::new(data), Format::JanusLong, &cancel()).unwrap();
        r.play();
        assert_eq!(
            r.poll(Duration::from_millis(10), &cancel()).state,
            PlaybackState::Failed
        );
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[Field::Signal("x"), Field::Signal("y")],
            128,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].values, vec![Some(Value::Number(7.)), None]);
        assert_eq!(rows[1].values, vec![None, None]);
        assert_eq!(rows[2].values, vec![Some(Value::Number(0.)), None]);
        for data in ["TimeMs,Field,Value,Text\n0", "TimeMs,Field,Value,Text\n,x"] {
            let mut r = Recording::new(Cursor::new(data), Format::JanusLong, &cancel()).unwrap();
            r.play();
            assert_eq!(
                r.poll(Duration::ZERO, &cancel()).state,
                PlaybackState::Failed
            );
        }
    }
    #[test]
    fn long_rows_do_not_fabricate_frames_or_numeric_text_placeholders() {
        let data =
            "TimeMs,Field,Value,Text\r\n50,x,1,\r\n50,y,2,\r\n50,note,0,\"A,B\"\r\n51,x,0,\r\n";
        let mut r = Recording::new(Cursor::new(data), Format::JanusLong, &cancel()).unwrap();
        r.play();
        r.poll(Duration::from_secs(1), &cancel());
        let rows = r.feed().recent_samples(
            Group::Generic,
            &[
                Field::Signal("x"),
                Field::Signal("y"),
                Field::Signal("note"),
                Field::Text("note"),
            ],
            128,
        );
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0].values,
            vec![Some(Value::Number(1.)), None, None, None]
        );
        assert_eq!(
            rows[1].values,
            vec![None, Some(Value::Number(2.)), None, None]
        );
        assert_eq!(
            rows[2].values,
            vec![None, None, None, Some(Value::Text("A,B"))]
        );
        assert_eq!(rows[3].values[0], Some(Value::Number(0.)));
    }
    #[test]
    fn review_recording_seek_requires_an_actual_target_record() {
        let clock = Clock::Milliseconds("TimeMs".into());
        let mut r = wide("TimeMs,x\n100,7\n140,9", clock.clone());
        let old = r.feed().clone();
        r.seek(1, &cancel()).unwrap();
        assert_eq!(r.state(), PlaybackState::Paused);
        assert!(!r.feed().same_origin(&old));
        assert_eq!(r.feed().watermark().0, 1);
        assert_eq!(r.feed().rows().count(), 0);
        r.play();
        assert_eq!(
            r.poll(Duration::ZERO, &cancel()).state,
            PlaybackState::Completed
        );
        let row = r.feed().rows().next().unwrap();
        assert_eq!((row.seq, row.time_ms, row.fields[0].1), (2, 40, 9.));
        assert_eq!(r.feed().rows().count(), 1);

        // Seek again with the second row already buffered. Its timestamp
        // must be measured from the newly admitted first record.
        for _ in 0..2 {
            r.seek(0, &cancel()).unwrap();
            r.play();
            r.poll(Duration::from_millis(39), &cancel());
            assert_eq!(r.feed().watermark().0, 1);
            assert_eq!(r.feed().rows().count(), 1);
        }
        r.poll(Duration::from_millis(1), &cancel());
        assert_eq!(r.feed().watermark().0, 2);
        assert_eq!(r.feed().rows().count(), 2);

        // The UI seeks to the third data row by skipping two records.
        assert!(
            r.seek(2, &cancel()).is_err(),
            "accepted a seek one past EOF"
        );
        assert_eq!(r.state(), PlaybackState::Failed);
        assert_eq!(r.feed().rows().count(), 0);
        assert!(
            wide("TimeMs,x\n", clock.clone())
                .seek(0, &cancel())
                .is_err()
        );
        let mut broken = wide("TimeMs,x\n100,7\ninvalid,9", clock);
        assert!(broken.seek(1, &cancel()).is_err());
        assert_eq!(broken.state(), PlaybackState::Failed);
    }
    #[test]
    fn selection_and_seek_generation_and_projection_are_independent() {
        let mut r = wide("a,b\n1,3\n2,5\n4,7", Clock::SampleRateHz(25.));
        r.play();
        r.poll(Duration::from_millis(80), &cancel());
        let original = r.feed().clone();
        let view = original.select_rows(Group::Generic, Field::Signal("a"), |v| {
            v == Some(Value::Number(4.))
        });
        assert!(original.same_origin(&view));
        assert_eq!(view.rows().count(), 1);
        let old = original.clone();
        r.seek(1, &cancel()).unwrap();
        assert!(!old.same_origin(r.feed()));
        assert_eq!(r.feed().rows().count(), 0);
        r.play();
        r.poll(Duration::ZERO, &cancel());
        assert_eq!(r.feed().rows().last().unwrap().time_ms, 40);
        assert_eq!(r.feed().rows().last().unwrap().seq, 2);
        assert_eq!(old.rows().count(), 3);
    }
    #[test]
    fn bounded_history_and_bad_input_retains_prefix_and_cancellation() {
        let mut csv = String::from("a\n");
        for i in 0..2000 {
            csv.push_str(&format!("{i}\n"));
        }
        csv.push_str("bad,width\n");
        let mut r = Recording::new(
            Cursor::new(csv),
            Format::Wide {
                skip: 0,
                clock: Clock::SampleRateHz(100.),
                fields: vec![],
            },
            &cancel(),
        )
        .unwrap();
        r.play();
        let mut polls = 0;
        loop {
            let poll = r.poll(Duration::from_secs(60), &cancel());
            polls += 1;
            assert!(r.feed().rows().count() <= HISTORY_ROWS && r.used <= HISTORY_BYTES);
            if poll.state == PlaybackState::Failed {
                assert!(poll.error.is_some());
                break;
            }
            assert!(polls < 100 && polls > 0);
        }
        assert!(polls > 1);
        assert_eq!(r.feed().watermark(), (2000, 1, 0));
        assert_eq!(r.feed().rows().last().unwrap().fields[0].1, 1999.);
        r.seek(0, &cancel()).unwrap();
        r.play();
        let stop = AtomicBool::new(true);
        assert_eq!(
            r.poll(Duration::ZERO, &stop).state,
            PlaybackState::Cancelled
        );
        assert_eq!(r.feed().rows().count(), 0);
    }
    #[test]
    fn reject_ambiguous_header_nonmonotonic_time_and_wrong_format() {
        let fmt = Format::Wide {
            skip: 0,
            clock: Clock::SampleRateHz(25.),
            fields: vec![],
        };
        assert!(Recording::new(Cursor::new("x,x\n1,2"), fmt, &cancel()).is_err());
        assert!(
            Recording::new(
                Cursor::new("TimeMs,Field,Value\n1,x,2"),
                Format::JanusLong,
                &cancel()
            )
            .is_err()
        );
        let mut r = wide("t,x\n1.5,42\n1.4,7", Clock::Seconds("t".into()));
        r.play();
        let poll = r.poll(Duration::from_secs(1), &cancel());
        assert_eq!(poll.state, PlaybackState::Failed);
        assert_eq!(r.feed().rows().count(), 1);
        let mut r = wide("t,x\n1.0004,42\n1.0003,7", Clock::Seconds("t".into()));
        r.play();
        assert_eq!(
            r.poll(Duration::from_secs(1), &cancel()).state,
            PlaybackState::Failed
        );
        assert_eq!(r.feed().rows().count(), 1);
        let mut r = wide("t,x\n-0.00001,42", Clock::Seconds("t".into()));
        r.play();
        assert_eq!(
            r.poll(Duration::ZERO, &cancel()).state,
            PlaybackState::Failed
        );
        assert!(r.feed().rows().next().is_none());
    }
}
