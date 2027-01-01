//! Recording side channel. No file operations on the packet dispatcher.
pub mod naming;
mod recovery;
pub use recovery::recover_complete_rows;
#[cfg(test)]
mod tests;
use crate::{MAX_PLOT_CELLS, MAX_PLOT_COLUMNS, MAX_PLOT_CSV_BYTES, MAX_PLOT_ROWS, StreamBinding};
use janus_core::{
    SessionKey,
    diagnostic::{self, Domain, Incident, Operation, Reason, Severity},
};
use janus_protocols::{profile::Profile, session::StructuredEvent};
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_ROWS: usize = 8192;
const MAX_BYTES: usize = 16 << 20;
const MAX_FILES: usize = 4096;
// Existing partial recordings still use the old recovery size contract.
const ROTATE: u64 = 64 << 20;
const SEGMENT_BUDGET_ERROR: &str = "CSV record exceeds plot segment budget";

static ROWS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
/// Stable failure classes for the UI; never surface raw OS messages or data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureFailure {
    Io(io::ErrorKind),
    Projection,
    SegmentBudget,
    Backlog,
    Transport,
}
#[derive(Clone, Debug, Default)]
pub struct ProtocolCsvStatus {
    pub root: PathBuf,
    pub selected: Vec<u8>,
    pub active: bool,
    pub finished: bool,
    /// Cumulative accepted, written and durable counts, not instantaneous queue depth.
    pub queued: u64,
    pub written: u64,
    pub synced: u64,
    pub unmapped: u64,
    /// No ID: never silently group as ADT. No file is created.
    pub missing_function: u64,
    /// Earliest selected row not known durable. None for a publication-only failure.
    pub first_gap: Option<u64>,
    pub publish_failed: bool,
    pub error: Option<String>,
    pub failure: Option<CaptureFailure>,
    /// Actual staging files for currently recording functions, not published history.
    pub active_files: BTreeMap<u8, PathBuf>,
    pub files: Vec<PathBuf>,
    pub by_function: BTreeMap<u8, u64>,
}
fn record_failure(
    status: &mut ProtocolCsvStatus,
    key: Option<SessionKey>,
    failure: CaptureFailure,
    detail: String,
    os_code: Option<i32>,
) {
    if status.error.is_some() {
        return;
    }
    let reason = match failure {
        CaptureFailure::Io(kind) => diagnostic::reason_from_io(kind),
        CaptureFailure::Projection => Reason::Invalid,
        CaptureFailure::SegmentBudget => Reason::ResourceLimit,
        CaptureFailure::Backlog => Reason::QueueFull,
        CaptureFailure::Transport => Reason::Mismatch,
    };
    let mut incident = Incident::new(
        Domain::Capture,
        Operation::CaptureWrite,
        reason,
        Severity::Error,
    );
    if let Some(key) = key {
        incident = incident.with_session(key);
    }
    if let CaptureFailure::Io(kind) = failure {
        incident = incident.with_io(kind, os_code);
    }
    let id = diagnostic::report(incident);
    status.failure = Some(failure);
    status.error = Some(format!("{detail} [{id}]"));
}
type Shared = Arc<Mutex<ProtocolCsvStatus>>;
pub(crate) struct Monitor {
    pub binding: StreamBinding,
    state: Shared,
}
impl Monitor {
    pub fn status(&self) -> ProtocolCsvStatus {
        self.state.lock().unwrap().clone()
    }
    pub fn finished(&self) -> bool {
        self.state.lock().unwrap().finished
    }
}
struct Row {
    id: u8,
    layout: u64,
    cells: Vec<Option<i128>>,
    bytes: usize,
    simple: Option<SimpleCell>,
}
enum SimpleCell {
    Numeric(u64, String, f64),
    Text(u64, String, String),
}
impl Row {
    fn reserve(id: u8, layout: u64, cells: Vec<Option<i128>>) -> Option<Self> {
        let bytes = cells.capacity() * size_of::<Option<i128>>() + size_of::<Self>();
        Self::reserve_inner(id, layout, cells, None, bytes)
    }
    fn simple(cell: SimpleCell) -> Option<Self> {
        let bytes = size_of::<Self>()
            + match &cell {
                SimpleCell::Numeric(_, k, _) => k.capacity(),
                SimpleCell::Text(_, k, value) => k.capacity() + value.capacity(),
            };
        Self::reserve_inner(0, 0, vec![], Some(cell), bytes)
    }
    fn reserve_inner(
        id: u8,
        layout: u64,
        cells: Vec<Option<i128>>,
        simple: Option<SimpleCell>,
        bytes: usize,
    ) -> Option<Self> {
        ROWS.try_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
            (n < MAX_ROWS).then_some(n + 1)
        })
        .ok()?;
        if BYTES
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
                (n + bytes <= MAX_BYTES).then_some(n + bytes)
            })
            .is_err()
        {
            ROWS.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self {
            id,
            layout,
            cells,
            bytes,
            simple,
        })
    }
}
impl Drop for Row {
    fn drop(&mut self) {
        ROWS.fetch_sub(1, Ordering::AcqRel);
        BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
pub(crate) struct Sink {
    key: Option<SessionKey>,
    tx: Option<flume::Sender<Row>>,
    state: Shared,
    profile: Option<Arc<Profile>>,
    selected: Vec<u8>,
    simple_skip_tail: bool,
    pub since: Instant,
}
impl Sink {
    #[cfg(test)]
    pub fn start(
        root: &Path,
        binding: StreamBinding,
        profile: Arc<Profile>,
        selected: &[u8],
        display_name: &str,
    ) -> io::Result<(Self, Monitor)> {
        Self::start_with_session(root, binding, None, profile, selected, display_name, None)
    }
    pub fn start_with_session(
        root: &Path,
        binding: StreamBinding,
        key: Option<SessionKey>,
        profile: Arc<Profile>,
        selected: &[u8],
        display_name: &str,
        source_id: Option<&str>,
    ) -> io::Result<(Self, Monitor)> {
        naming::validate_root(root)?;
        if selected.is_empty()
            || selected.len() > 256
            || selected
                .iter()
                .any(|id| !profile.functions.iter().any(|f| f.id == *id))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut headers = BTreeMap::new();
        for spec in profile
            .functions
            .iter()
            .filter(|s| selected.contains(&s.id))
        {
            let p = &spec.csv;
            let header = header_for(p)?;
            headers.insert(spec.id, (spec.name.clone(), header, p.columns.len()));
        }
        if headers.len() != selected.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::start_worker(
            root,
            binding,
            key,
            Some(profile),
            selected,
            display_name,
            source_id,
            headers,
            false,
        )
    }

    pub fn start_simple(
        root: &Path,
        binding: StreamBinding,
        key: Option<SessionKey>,
        display_name: &str,
        source_id: Option<&str>,
        partial: bool,
    ) -> io::Result<(Self, Monitor)> {
        naming::validate_root(root)?;
        let Some(form) = janus_protocols::simple_schema::builtin(binding.protocol.id) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let headers = BTreeMap::from([(
            0,
            (
                form.function.clone(),
                "TimeMs,Field,Value,Text\r\n".into(),
                4,
            ),
        )]);
        Self::start_worker(
            root,
            binding,
            key,
            None,
            &[],
            display_name,
            source_id,
            headers,
            partial,
        )
    }

    fn start_worker(
        root: &Path,
        binding: StreamBinding,
        key: Option<SessionKey>,
        profile: Option<Arc<Profile>>,
        selected: &[u8],
        display_name: &str,
        source_id: Option<&str>,
        headers: BTreeMap<u8, (String, String, usize)>,
        partial: bool,
    ) -> io::Result<(Self, Monitor)> {
        let state = Arc::new(Mutex::new(ProtocolCsvStatus {
            root: root.into(),
            selected: selected.to_vec(),
            active: true,
            ..Default::default()
        }));
        let monitor = Monitor {
            binding,
            state: state.clone(),
        };
        let (tx, rx) = flume::bounded(MAX_ROWS);
        let worker = Worker {
            key,
            device: naming::device_key_with_source(display_name, binding.device_id, source_id),
            root: root.into(),
            headers,
            binding,
            start: janus_core::time::try_unix_now_ms()
                .ok_or_else(|| io::Error::other("CSV clock is outside the Unix epoch range"))?,
            state: state.clone(),
            open: BTreeMap::new(),
        };
        std::thread::Builder::new()
            .name("janus-function-csv".into())
            .spawn(move || worker.run(rx))?;
        Ok((
            Self {
                key,
                tx: Some(tx),
                state,
                profile,
                selected: selected.to_vec(),
                simple_skip_tail: partial,
                since: Instant::now(),
            },
            monitor,
        ))
    }
    pub fn stop(&mut self, reason: Option<(CaptureFailure, &str)>) {
        if self.tx.take().is_none() {
            return;
        }
        let mut s = self.state.lock().unwrap();
        s.active = false;
        s.active_files.clear();
        if let Some((failure, reason)) = reason {
            let gap = s.queued + 1;
            s.first_gap.get_or_insert(gap);
            record_failure(&mut s, self.key, failure, reason.into(), None);
        }
    }
    pub fn transport_gap(&mut self) {
        self.stop(None);
        let mut s = self.state.lock().unwrap();
        record_failure(
            &mut s,
            self.key,
            CaptureFailure::Transport,
            "Transport gap; loss unknown".into(),
            None,
        );
    }
    pub fn simple_excluded_prefix(&mut self, bytes: &[u8], at: Instant) -> usize {
        if self.profile.is_some() {
            return 0;
        }
        if at < self.since {
            self.simple_skip_tail = !bytes.ends_with(b"\n");
            return bytes.len();
        }
        if self.simple_skip_tail {
            let Some(lf) = bytes.iter().position(|b| *b == b'\n') else {
                return bytes.len();
            };
            self.simple_skip_tail = false;
            return lf + 1;
        }
        0
    }

    pub fn offer_numbers(&mut self, ms: u64, field: &str, value: f64) {
        if self.profile.is_some() || self.tx.is_none() || !value.is_finite() {
            return;
        }
        self.offer_simple(SimpleCell::Numeric(ms, field.into(), value));
    }

    pub fn offer_text(&mut self, ms: u64, field: &str, value: &str) {
        if self.profile.is_some() || self.tx.is_none() {
            return;
        }
        self.offer_simple(SimpleCell::Text(ms, field.into(), value.into()));
    }

    fn offer_simple(&mut self, cell: SimpleCell) {
        let Some(row) = Row::simple(cell) else {
            return self.stop(Some((CaptureFailure::Backlog, "CSV backlog limit")));
        };
        self.enqueue(row, 0);
    }

    pub fn skip_partial_wave(&mut self, partial: bool) {
        self.simple_skip_tail = partial;
    }
    pub fn offer(&mut self, event: &StructuredEvent, ms: u64) {
        if self.tx.is_none() {
            return;
        }
        let Some(profile) = &self.profile else {
            if std::mem::take(&mut self.simple_skip_tail) {
                return;
            }
            if let StructuredEvent::Line { fields, text } = event {
                for (k, v) in fields {
                    self.offer_numbers(ms, k, *v);
                }
                for (k, v) in text {
                    self.offer_text(ms, k, v);
                }
            }
            return;
        };
        let (id, layout) = match event {
            StructuredEvent::GhSample(s) => (
                s.function_id,
                layout_3220(
                    s.header.channel_mask,
                    s.header.data_type,
                    s.header.package_type,
                ),
            ),
            StructuredEvent::RpcSample(s) => {
                let Some(id) = s.id else {
                    self.state.lock().unwrap().missing_function += 1;
                    return;
                };
                (
                    id,
                    u64::from_le_bytes([
                        s.rawdata.len() as u8,
                        s.ipd_pa.len() as u8,
                        s.gs.len() as u8,
                        s.flags.len() as u8,
                        s.algo.len() as u8,
                        s.agc_info.len() as u8,
                        u8::from(s.timestamp.is_some()),
                        u8::from(s.slot_cfg.is_some()),
                    ]),
                )
            }
            _ => return,
        };
        if !self.selected.contains(&id) {
            return;
        }
        let Some(spec) = profile.functions.iter().find(|s| s.id == id) else {
            return;
        };
        let result = match event {
            StructuredEvent::GhSample(s) => spec.csv.project_3220(s, ms),
            StructuredEvent::RpcSample(s) => spec.csv.project_3036(s, ms),
            _ => return,
        };
        let Ok(projected) = result else {
            return self.stop(Some((CaptureFailure::Projection, "CSV projection failed")));
        };
        if projected.cells.len() != spec.csv.columns.len() {
            return self.stop(Some((CaptureFailure::Projection, "CSV width mismatch")));
        }
        let Some(row) = Row::reserve(id, layout, projected.cells) else {
            return self.stop(Some((CaptureFailure::Backlog, "CSV backlog limit")));
        };
        self.enqueue(row, projected.unmapped as u64);
    }
    fn enqueue(&mut self, row: Row, unmapped: u64) {
        let mut s = self.state.lock().unwrap();
        if !s.active {
            return;
        }
        if self.tx.as_ref().unwrap().try_send(row).is_err() {
            drop(s);
            return self.stop(Some((CaptureFailure::Backlog, "CSV queue unavailable")));
        }
        s.queued += 1;
        s.unmapped += unmapped;
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        self.stop(None)
    }
}
// Exclude absolute/delta, splice sequence and final-fragment flags.
fn layout_3220(mask: u32, data_type: u8, package_type: u8) -> u64 {
    u64::from(mask) | (u64::from(data_type) << 32) | (u64::from(package_type & !0x3a) << 40)
}
fn header_for(p: &janus_protocols::csv_projection::ColumnPlan) -> io::Result<String> {
    if !(1..=512).contains(&p.columns.len()) || !(1..=1024).contains(&p.data_start_row) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut header = String::new();
    for n in 1..p.data_start_row {
        if n == p.info_row {
            header.push_str(&escape(&p.info)?);
        }
        if n == p.header_row {
            for (i, name) in p.columns.iter().enumerate() {
                if i != 0 {
                    header.push(',')
                }
                header.push_str(&escape(name)?);
            }
        }
        header.push_str("\r\n");
    }

    Ok(header)
}
fn escape(s: &str) -> io::Result<String> {
    if s.chars().any(char::is_control) || s.trim_start().starts_with(['=', '+', '-', '@']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(if s.contains([',', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.into()
    })
}
fn safe_text_cell(s: &str) -> String {
    // Protect spreadsheet opens without allowing untrusted cells to create rows.
    // Keep meaningful characters; render control separators explicitly.
    let mut value = String::new();
    for c in s.chars() {
        if c.is_control() {
            value.extend(c.escape_default());
        } else {
            value.push(c);
        }
    }
    if value.trim_start().starts_with(['=', '+', '-', '@']) {
        value.insert(0, char::from(39));
    }
    if value.contains([',', '"']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}
struct Segment {
    writer: BufWriter<File>,
    partial: PathBuf,
    final_path: PathBuf,
    layout: u64,
    segment: u32,
    size: u64,
    rows: usize,
    cells: usize,
    pending: u64,
    first_pending: Option<u64>,
}
impl Segment {
    fn flush(&mut self, state: &Shared) -> io::Result<()> {
        self.writer.flush()?;
        self.writer.get_ref().sync_all()?;
        state.lock().unwrap().synced += std::mem::take(&mut self.pending);
        self.first_pending = None;
        Ok(())
    }
    fn publish(self, state: &Shared) -> io::Result<()> {
        debug_assert_eq!(self.pending, 0);
        drop(self.writer);
        if let Err(error) = naming::publish(&self.partial, &self.final_path) {
            state.lock().unwrap().publish_failed = true;
            return Err(error);
        }
        state.lock().unwrap().files.push(self.final_path);
        Ok(())
    }
}
struct Worker {
    key: Option<SessionKey>,
    device: naming::DeviceKey,
    root: PathBuf,
    headers: BTreeMap<u8, (String, String, usize)>,
    binding: StreamBinding,
    start: u64,
    state: Shared,
    open: BTreeMap<u8, Segment>,
}
impl Worker {
    fn close(&mut self, id: u8) -> io::Result<()> {
        // Keep the segment registered until sync succeeds: interleaved streams
        // can make the lowest non-durable row smaller than synced+1.
        self.open.get_mut(&id).unwrap().flush(&self.state)?;
        self.state.lock().unwrap().active_files.remove(&id);
        self.open.remove(&id).unwrap().publish(&self.state)
    }
    fn write(&mut self, row: Row) -> io::Result<()> {
        let mut line = match &row.simple {
            Some(SimpleCell::Numeric(ms, k, v)) => format!("{ms},{},{v},", safe_text_cell(k)),
            Some(SimpleCell::Text(ms, k, v)) => {
                format!("{ms},{},0,{}", safe_text_cell(k), safe_text_cell(v))
            }
            None => String::new(),
        };
        for (i, v) in row.cells.iter().enumerate() {
            if i != 0 {
                line.push(',')
            }
            // Missing numeric cells are zero only in exported data, not in Plot.
            match v {
                Some(v) => line.push_str(&v.to_string()),
                None => line.push('0'),
            }
        }
        line.push_str("\r\n");
        let (_, header, columns) = &self.headers[&row.id];
        let columns = *columns;
        let row_columns = if row.simple.is_some() {
            4
        } else {
            row.cells.len()
        };
        // Never publish a recording segment which exceeds the same limits used
        // by the plot importer. A row which cannot fit fails visibly; the
        // worker keeps all already durable records and reports the first gap.
        if columns != row_columns
            || columns > MAX_PLOT_COLUMNS
            || header.len().saturating_add(line.len()) > MAX_PLOT_CSV_BYTES
            || columns.saturating_mul(2) > MAX_PLOT_CELLS
        {
            // Publish all previously accepted rows before reporting the first
            // rejected row; no partial segment is silently discarded.
            while let Some(&id) = self.open.keys().next() {
                self.close(id)?;
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                SEGMENT_BUDGET_ERROR,
            ));
        }
        if self.open.get(&row.id).is_none_or(|s| {
            s.layout != row.layout
                || s.size + line.len() as u64 > MAX_PLOT_CSV_BYTES as u64
                || s.rows >= MAX_PLOT_ROWS
                || s.cells + columns > MAX_PLOT_CELLS
        }) {
            let mut next = 1;
            if let Some(old) = self.open.get(&row.id) {
                next = old
                    .segment
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("CSV segment exhausted"))?;
                self.close(row.id)?;
            }
            if self.state.lock().unwrap().files.len() + self.open.len() >= MAX_FILES {
                return Err(io::Error::other("segment limit"));
            }
            let (name, header, _) = &self.headers[&row.id];
            let r = naming::reserve_named(
                &self.root,
                self.start,
                &self.device,
                self.binding.protocol.id,
                name,
                next,
            )?;
            let mut writer = BufWriter::new(r.file);
            writer.write_all(header.as_bytes())?;
            self.open.insert(
                row.id,
                Segment {
                    writer,
                    partial: r.partial_path,
                    final_path: r.final_path,
                    layout: row.layout,
                    segment: r.segment,
                    size: header.len() as u64,
                    rows: 0,
                    cells: columns,
                    pending: 0,
                    first_pending: None,
                },
            );
        }
        let file = self.open.get_mut(&row.id).unwrap();
        file.writer.write_all(line.as_bytes())?;
        file.size += line.len() as u64;
        file.pending += 1;
        file.rows += 1;
        file.cells += columns;
        let mut s = self.state.lock().unwrap();
        if s.active {
            s.active_files
                .entry(row.id)
                .or_insert_with(|| file.partial.clone());
        }
        s.written += 1;
        file.first_pending.get_or_insert(s.written);
        *s.by_function.entry(row.id).or_default() += 1;
        Ok(())
    }
    fn drain(&mut self, rx: flume::Receiver<Row>) -> io::Result<()> {
        let mut deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match rx.recv_deadline(deadline) {
                Ok(row) => self.write(row)?,
                Err(flume::RecvTimeoutError::Disconnected) => break,
                Err(flume::RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= deadline {
                for file in self.open.values_mut() {
                    if file.pending > 0 {
                        file.flush(&self.state)?
                    }
                }
                deadline = Instant::now() + Duration::from_secs(1);
            }
        }
        while let Some(&id) = self.open.keys().next() {
            self.close(id)?;
        }
        Ok(())
    }
    fn run(mut self, rx: flume::Receiver<Row>) {
        let result = self.drain(rx);
        let mut s = self.state.lock().unwrap();
        s.active = false;
        s.active_files.clear();
        if let Err(e) = result {
            let stage = if s.publish_failed {
                "publication"
            } else {
                "I/O"
            };
            if e.kind() == io::ErrorKind::InvalidData && e.to_string() == SEGMENT_BUDGET_ERROR {
                record_failure(
                    &mut s,
                    self.key,
                    CaptureFailure::SegmentBudget,
                    SEGMENT_BUDGET_ERROR.into(),
                    None,
                );
            } else {
                record_failure(
                    &mut s,
                    self.key,
                    CaptureFailure::Io(e.kind()),
                    format!("CSV {stage}: {:?}", e.kind()),
                    e.raw_os_error(),
                );
            }
            s.first_gap = self
                .open
                .values()
                .filter_map(|file| file.first_pending)
                .chain(s.first_gap)
                .chain((s.written < s.queued).then_some(s.written + 1))
                .min();
        }
        s.finished = true;
    }
}
