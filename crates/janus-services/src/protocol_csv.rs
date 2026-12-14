//! Recording side channel. No file operations on the packet dispatcher.
pub mod naming;
mod recovery;
pub use recovery::recover_complete_rows;
#[cfg(test)]
mod tests;
use crate::StreamBinding;
use janus_protocols::{profile::Profile, session::StructuredEvent};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_ROWS: usize = 8192;
const MAX_BYTES: usize = 16 << 20;
const MAX_FILES: usize = 4096;
const ROTATE: u64 = 64 << 20;
static ROWS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
#[derive(Clone, Debug, Default)]
pub struct ProtocolCsvStatus {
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
    pub files: Vec<PathBuf>,
    pub by_function: BTreeMap<u8, u64>,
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
}
impl Row {
    fn reserve(id: u8, layout: u64, cells: Vec<Option<i128>>) -> Option<Self> {
        let bytes = cells.capacity() * size_of::<Option<i128>>() + size_of::<Self>();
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
    tx: Option<flume::Sender<Row>>,
    state: Shared,
    profile: Arc<Profile>,
    selected: Vec<u8>,
    pub since: Instant,
}
impl Sink {
    pub fn start(
        root: &Path,
        binding: StreamBinding,
        profile: Arc<Profile>,
        selected: &[u8],
    ) -> io::Result<(Self, Monitor)> {
        #[cfg(windows)]
        if !matches!(root.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if !root.is_absolute()
            || root
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || !root.is_dir()
            || selected.is_empty()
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
            headers.insert(spec.id, (spec.name.clone(), header));
        }
        if headers.len() != selected.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let state = Arc::new(Mutex::new(ProtocolCsvStatus {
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
            root: root.into(),
            headers,
            binding,
            start: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_millis() as u64,
            state: state.clone(),
            open: BTreeMap::new(),
        };
        std::thread::Builder::new()
            .name("janus-function-csv".into())
            .spawn(move || worker.run(rx))?;
        Ok((
            Self {
                tx: Some(tx),
                state,
                profile,
                selected: selected.to_vec(),
                since: Instant::now(),
            },
            monitor,
        ))
    }
    pub fn stop(&mut self, reason: Option<&str>) {
        if self.tx.take().is_none() {
            return;
        }
        let mut s = self.state.lock().unwrap();
        s.active = false;
        if let Some(reason) = reason {
            let gap = s.queued + 1;
            s.first_gap.get_or_insert(gap);
            s.error.get_or_insert_with(|| reason.into());
        }
    }
    pub fn transport_gap(&mut self) {
        self.stop(None);
        self.state
            .lock()
            .unwrap()
            .error
            .get_or_insert_with(|| "Transport gap; loss unknown".into());
    }
    pub fn offer(&mut self, event: &StructuredEvent, ms: u64) {
        if self.tx.is_none() {
            return;
        }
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
        let Some(spec) = self.profile.functions.iter().find(|s| s.id == id) else {
            return;
        };
        let result = match event {
            StructuredEvent::GhSample(s) => spec.csv.project_3220(s, ms),
            StructuredEvent::RpcSample(s) => spec.csv.project_3036(s, ms),
            _ => return,
        };
        let Ok(projected) = result else {
            return self.stop(Some("CSV projection failed"));
        };
        if projected.cells.len() != spec.csv.columns.len() {
            return self.stop(Some("CSV width mismatch"));
        }
        let Some(row) = Row::reserve(id, layout, projected.cells) else {
            return self.stop(Some("CSV backlog limit"));
        };
        let mut s = self.state.lock().unwrap();
        if !s.active {
            return;
        }
        if self.tx.as_ref().unwrap().try_send(row).is_err() {
            drop(s);
            return self.stop(Some("CSV queue unavailable"));
        }
        s.queued += 1;
        s.unmapped += projected.unmapped as u64;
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
struct Segment {
    writer: BufWriter<File>,
    partial: PathBuf,
    final_path: PathBuf,
    layout: u64,
    segment: u32,
    size: u64,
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
    root: PathBuf,
    headers: BTreeMap<u8, (String, String)>,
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
        self.open.remove(&id).unwrap().publish(&self.state)
    }
    fn write(&mut self, row: Row) -> io::Result<()> {
        let mut line = String::new();
        for (i, v) in row.cells.iter().enumerate() {
            if i != 0 {
                line.push(',')
            }
            if let Some(v) = v {
                line.push_str(&v.to_string())
            }
        }
        line.push_str("\r\n");
        if self
            .open
            .get(&row.id)
            .is_none_or(|s| s.layout != row.layout || s.size + line.len() as u64 > ROTATE)
        {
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
            let (name, header) = &self.headers[&row.id];
            let r = naming::reserve(
                &self.root,
                self.start,
                self.binding.device_id,
                self.binding.protocol.id,
                row.id,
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
                    pending: 0,
                    first_pending: None,
                },
            );
        }
        let file = self.open.get_mut(&row.id).unwrap();
        file.writer.write_all(line.as_bytes())?;
        file.size += line.len() as u64;
        file.pending += 1;
        let mut s = self.state.lock().unwrap();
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
        if let Err(e) = result {
            let stage = if s.publish_failed {
                "publication"
            } else {
                "I/O"
            };
            s.error = Some(format!("CSV {stage}: {:?}", e.kind()));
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
