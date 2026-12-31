//! One display cursor per concrete session, binding and route. The samples are
//! shared with protocol history. Pausing never mutates that history or the sink.
use super::{AppService, History, ProtocolRecord, StreamBinding};
use crate::{SessionKey, TransportState};
use std::{collections::VecDeque, sync::Arc};

mod raw;
pub mod reference;
pub mod replay;
pub use raw::RawRx;
pub(crate) use raw::RawWindow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Generic,
    Rpc(Option<u8>),
    Gh { function: u8, revision: u64 },
    Gatt { service: u16, characteristic: u16 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field<'a> {
    Signal(&'a str),
    Text(&'a str),
    Metadata(&'a str),
    Frame,
    DeviceTime,
    Slot,
    Flag(usize),
    Algorithm(usize),
    Agc(usize),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    Number(f64),
    Text(&'a str),
    Unsigned(u64),
    Signed(i32),
    Words(u32, u32),
}
impl Value<'_> {
    pub fn bit(self, index: u8) -> Option<bool> {
        let bits = match self {
            Self::Unsigned(v) => v,
            Self::Signed(v) if index < 32 => u64::from(v as u32),
            _ => return None,
        };
        Some(bits & 1u64.checked_shl(u32::from(index))? != 0)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Point<'a> {
    pub seq: u64,
    pub time_ms: u64,
    pub gap_before: bool,
    pub value: Option<Value<'a>>,
}
// One bounded, exact-record read for tables and synchronized multi-field views.
// Missing fields remain absent; no nearest-point or cross-source matching.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleRow<'a> {
    pub seq: u64,
    pub time_ms: u64,
    pub gap_before: bool,
    pub values: Vec<Option<Value<'a>>>,
}
pub fn group(row: &ProtocolRecord) -> Group {
    if let Some(r) = &row.rpc {
        Group::Rpc(r.id)
    } else if let Some(g) = row.gh {
        Group::Gh {
            function: g.function_id,
            revision: g.revision,
        }
    } else if let Some(rest) = row.route.strip_prefix("ble/gatt/") {
        let mut parts = rest.split('/');
        let service = parts
            .next()
            .filter(|p| p.len() == 4)
            .and_then(|p| u16::from_str_radix(p, 16).ok());
        let characteristic = parts
            .next()
            .filter(|p| p.len() == 4)
            .and_then(|p| u16::from_str_radix(p, 16).ok());
        if let (Some(service), Some(characteristic), Some("rx"), None) =
            (service, characteristic, parts.next(), parts.next())
        {
            Group::Gatt {
                service,
                characteristic,
            }
        } else {
            Group::Generic
        }
    } else {
        Group::Generic
    }
}
fn route_matches(row: &ProtocolRecord, route: &str) -> bool {
    row.route == route || (route == "ble/gatt/rx" && matches!(group(row), Group::Gatt { .. }))
}
fn read<'a>(row: &'a ProtocolRecord, field: Field<'_>) -> Option<Value<'a>> {
    let rpc = row.rpc.as_deref();
    let gh = row.gh;
    let lookup = |entries: &[(String, f64)], key: &str| {
        entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| *v)
            .filter(|v| v.is_finite())
            .map(Value::Number)
    };
    match field {
        Field::Signal(k) => lookup(&row.fields, k),
        Field::Metadata(k) => lookup(&row.metadata, k),
        Field::Text(k) => row
            .text
            .iter()
            .find(|(name, _)| name == k)
            .map(|(_, s)| Value::Text(s)),
        Field::Frame => rpc
            .map(|s| u64::from(s.frame_cnt))
            .or_else(|| gh.map(|g| u64::from(g.frame_id)))
            .map(Value::Unsigned),
        Field::DeviceTime => rpc?.timestamp.map(Value::Unsigned),
        Field::Slot => rpc
            .and_then(|s| s.slot_cfg)
            .map(|v| Value::Unsigned(v.into()))
            .or_else(|| gh?.slot_cfg.map(Value::Signed)),
        Field::Flag(i) => rpc?.flags.get(i).map(|v| Value::Unsigned(u64::from(*v))),
        Field::Algorithm(i) => rpc?.algo.get(i).copied().map(Value::Signed),
        Field::Agc(i) => rpc?.agc_info.get(i).map(|&(a, b)| Value::Words(a, b)),
    }
}
#[derive(Debug, Default, Clone)]
struct Window {
    rows: VecDeque<Arc<ProtocolRecord>>,
    filtered_breaks: std::collections::BTreeSet<u64>,
    cursor: u64,
    lost: u64,
    errors: u64,
}
impl Window {
    fn update(&mut self, history: &History, route: &str) {
        // Evict on exactly the same boundary as the service. A paused view
        // can retain at most one old history window.
        let first = history
            .rows
            .front()
            .map_or(history.stats.records, |r| r.seq - 1);
        self.lost += first.saturating_sub(self.cursor);
        if history.stats.errors != self.errors {
            // GATT errors are represented by a gap row for the exact
            // characteristic. They must not erase unrelated service readings.
            if route != "ble/gatt/rx" {
                self.rows.clear();
            }
            self.errors = history.stats.errors;
        }
        while self.rows.front().is_some_and(|r| r.seq <= first) {
            self.rows.pop_front();
        }
        for row in history
            .rows
            .iter()
            .skip(self.cursor.saturating_sub(first) as usize)
        {
            if route_matches(row, route) {
                self.rows.push_back(row.clone());
            }
        }
        self.cursor = history.stats.records;
    }
    fn recent_samples<'a>(
        &'a self,
        source: Group,
        fields: &[Field<'_>],
        limit: usize,
    ) -> Vec<SampleRow<'a>> {
        // A single extra row establishes whether the oldest displayed record
        // follows a real predecessor even when the presentation is truncated.
        let limit = limit.min(128);
        if limit == 0 || fields.is_empty() || fields.len() > 16 {
            return Vec::new();
        }
        let rows = self
            .rows
            .iter()
            .rev()
            .filter(|r| group(r) == source)
            .take(limit + 1)
            .collect::<Vec<_>>();
        let mut previous = None;
        let mut output = Vec::with_capacity(rows.len().min(limit));
        for (i, row) in rows.iter().rev().enumerate() {
            let gap = previous.is_none()
                || row.gh.is_some_and(|g| g.discontinuity)
                || row.rpc.as_ref().is_some_and(|s| {
                    previous.is_some_and(|n: u32| n.wrapping_add(1) != s.frame_cnt)
                })
                || self.filtered_breaks.contains(&row.seq);
            // Generic and GH records still have a predecessor even without RPC.
            previous = Some(row.rpc.as_ref().map_or(0, |s| s.frame_cnt));
            if rows.len() > limit && i == 0 {
                continue;
            }
            output.push(SampleRow {
                seq: row.seq,
                time_ms: row.time_ms,
                gap_before: gap,
                values: fields.iter().map(|&field| read(row, field)).collect(),
            });
        }
        output
    }
    fn points<'a>(
        &'a self,
        source: Group,
        field: Field<'a>,
    ) -> impl Iterator<Item = Point<'a>> + 'a {
        let mut previous = None;
        let mut gap = true;
        self.rows
            .iter()
            .filter(move |r| group(r) == source)
            .map(move |row| {
                let value = read(row, field);
                let discontinuity = row.gh.is_some_and(|g| g.discontinuity)
                    || row.rpc.as_ref().is_some_and(|s| {
                        let last = previous.replace(s.frame_cnt);
                        last.is_some_and(|v: u32| v.wrapping_add(1) != s.frame_cnt)
                    });
                let point = Point {
                    seq: row.seq,
                    time_ms: row.time_ms,
                    gap_before: gap
                        || discontinuity
                        || value.is_none()
                        || self.filtered_breaks.contains(&row.seq),
                    value,
                };
                gap = point.value.is_none();
                point
            })
    }
}
#[derive(Debug, Clone, Copy)]
struct ProjectionCursor {
    group: Group,
    seen: u64,
    // The last rejected input may be evicted independently of a pinned
    // accepted row when other groups or a section mask occupy the ring.
    rejected: Option<u64>,
}

/// A recording generation is a process-local identity, not a connection ID.
/// Its clones compare by allocation identity, even for the same selected file.
#[derive(Clone, Debug)]
pub struct RecordingIdentity(Arc<()>);
impl PartialEq for RecordingIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for RecordingIdentity {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedOrigin {
    Live {
        session: SessionKey,
        binding: StreamBinding,
        route: String,
    },
    Recording(RecordingIdentity),
}

#[derive(Debug, Clone)]
pub struct Feed {
    origin: FeedOrigin,
    started: std::time::Instant,
    window: Window,
    raw: RawWindow,
    raw_supported: bool,
    paused: bool,
    closed: bool,
    // Source watermark of a read-only projection; its display cursor may
    // deliberately stop at the last accepted record.
    projection_cursor: Option<ProjectionCursor>,
}
impl AppService {
    /// Check that a live exact binding has a concrete RX route understood by
    /// the raw history. Does not construct a Feed or clone any history rows.
    pub fn dashboard_raw_supported(&self, binding: StreamBinding) -> bool {
        let Some(session) = self.session_key(binding.device_id) else {
            return false;
        };
        if !self
            .live_session(session)
            .is_some_and(|s| s.state == TransportState::Open)
            || self.stream_binding(binding.device_id).ok() != Some(binding)
        {
            return false;
        }
        matches!(
            self.connections.get(&binding.device_id),
            Some(super::super::Connection::Hardware { stream, .. })
                if stream.dashboard_raw_route().is_some()
        )
    }

    /// Cheap indication of exact binding RX progress for the dashboard scheduler.
    pub fn dashboard_raw_watermark(&self, binding: StreamBinding) -> Option<(u64, u64)> {
        Some(self.protocol_history(binding).ok()?.dashboard_raw.mark())
    }
}

impl Feed {
    pub fn attach(app: &AppService, binding: StreamBinding) -> Option<Self> {
        let session = app.session_key(binding.device_id)?;
        let route = app.protocol_route(binding).ok()?;
        let super::super::Connection::Hardware { stream, .. } =
            app.connections.get(&binding.device_id)?
        else {
            return None;
        };
        let mut feed = Self {
            origin: FeedOrigin::Live {
                session,
                binding,
                route,
            },
            started: stream.started,
            window: Window::default(),
            raw: RawWindow::default(),
            raw_supported: stream.dashboard_raw_route().is_some(),
            paused: false,
            closed: false,
            projection_cursor: None,
        };
        feed.refresh(app).then_some(feed)
    }
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused
    }
    pub fn lost(&self) -> u64 {
        self.window.lost
    }
    pub fn closed(&self) -> bool {
        self.closed
    }
    pub fn binding(&self) -> Option<StreamBinding> {
        match self.origin {
            FeedOrigin::Live { binding, .. } => Some(binding),
            FeedOrigin::Recording(_) => None,
        }
    }
    pub fn route(&self) -> Option<&str> {
        match &self.origin {
            FeedOrigin::Live { route, .. } => Some(route),
            FeedOrigin::Recording(_) => None,
        }
    }
    pub fn origin(&self) -> &FeedOrigin {
        &self.origin
    }
    pub fn is_recording(&self) -> bool {
        matches!(self.origin, FeedOrigin::Recording(_))
    }
    pub fn same_origin(&self, other: &Self) -> bool {
        self.origin == other.origin && self.started == other.started
    }
    pub fn session(&self) -> Option<SessionKey> {
        match self.origin {
            FeedOrigin::Live { session, .. } => Some(session),
            FeedOrigin::Recording(_) => None,
        }
    }
    /// Host clock shared by independent connections. Preserve duplicate timestamps.
    pub fn host_time(&self, time_ms: u64) -> Option<std::time::Instant> {
        self.started
            .checked_add(std::time::Duration::from_millis(time_ms))
    }
    pub fn raw_supported(&self) -> bool {
        self.raw_supported
    }
    pub fn raw_watermark(&self) -> (u64, u64) {
        self.raw.mark()
    }
    pub fn raw_last_time_ms(&self) -> Option<u64> {
        self.raw.rows().next_back().map(|r| r.time_ms)
    }
    pub fn raw_rows(&self) -> impl DoubleEndedIterator<Item = &RawRx> {
        self.raw.rows()
    }
    pub fn watermark(&self) -> (u64, u64, u64) {
        (self.window.cursor, self.window.errors, self.window.lost)
    }
    /// A frozen display-only selection. Keep unrelated groups untouched and
    /// break lines after each excluded run without copying any row payload.
    pub fn select_rows(
        &self,
        source: Group,
        key: Field<'_>,
        mut keep: impl FnMut(Option<Value<'_>>) -> bool,
    ) -> Self {
        let mut view = self.clone();
        view.paused = true;
        let mut skipped = false;
        view.window.rows.retain(|r| {
            if group(r) != source {
                return true;
            }
            if !keep(read(r, key)) {
                skipped = true;
                return false;
            }
            if skipped {
                view.window.filtered_breaks.insert(r.seq);
                skipped = false
            }
            true
        });
        view
    }
    /// Read-only, exact-group projection. Never advance RX or duplicate raw
    /// bytes. A rejected run creates a gap, including for generic protocols
    /// without their own frame counters. Missing/non-finite selected values are invalid;
    /// complete rows are never patched with values from preceding samples.
    /// Supply a previous projection only for the same fields, rules and mask.
    pub fn project_values(
        &self,
        source: Group,
        keys: &[Field<'_>],
        previous: Option<&Self>,
        mut reject: impl FnMut(Value<'_>) -> bool,
    ) -> (Self, bool) {
        self.project_records(source, previous, |row| {
            keys.iter()
                .any(|&key| read(row, key).is_none_or(&mut reject))
        })
    }

    /// Some displays expand a family dynamically rather than require each
    /// explicitly selected field. Let them inspect the exact complete record
    /// without treating every absent optional channel as an invalid value.
    /// The projection still enforces its exact source group and retains only
    /// original rows; the caller owns predicate/mask identity.
    pub fn project_records(
        &self,
        source: Group,
        previous: Option<&Self>,
        reject: impl FnMut(&ProtocolRecord) -> bool,
    ) -> (Self, bool) {
        let mut view = previous
            .filter(|p| p.projection_cursor.is_some())
            .cloned()
            .unwrap_or_else(|| self.empty_projection(source));
        let held = view.advance_record_projection(self, source, reject);
        (view, held)
    }

    fn empty_projection(&self, source: Group) -> Self {
        Self {
            origin: self.origin.clone(),
            started: self.started,
            window: Window {
                errors: self.window.errors,
                lost: self.window.lost,
                ..Default::default()
            },
            raw: Default::default(),
            raw_supported: false,
            paused: true,
            closed: self.closed,
            projection_cursor: Some(ProjectionCursor {
                group: source,
                seen: 0,
                rejected: None,
            }),
        }
    }

    /// Update this display projection in place. The owner must keep field,
    /// rule and section-mask identity stable between updates.
    pub fn advance_projection(
        &mut self,
        input: &Self,
        source: Group,
        keys: &[Field<'_>],
        mut reject: impl FnMut(Value<'_>) -> bool,
    ) -> bool {
        self.advance_record_projection(input, source, |row| {
            keys.iter()
                .any(|&key| read(row, key).is_none_or(&mut reject))
        })
    }

    /// Incremental record-level counterpart of project_records. Predicates
    /// run only on newly visible rows of the exact group.
    pub fn advance_record_projection(
        &mut self,
        input: &Self,
        source: Group,
        mut reject: impl FnMut(&ProtocolRecord) -> bool,
    ) -> bool {
        let incoming = &input.window;
        if !self.same_origin(input)
            || self.window.errors != incoming.errors
            || self.window.lost != incoming.lost
            || self
                .projection_cursor
                .is_none_or(|p| p.group != source || p.seen > incoming.cursor)
        {
            *self = input.empty_projection(source);
        }
        self.closed = input.closed;
        let state = self.projection_cursor.as_mut().unwrap();
        let window = &mut self.window;
        let first = incoming.rows.front().map(|r| r.seq);
        let mut evicted = None;
        while let Some(row) = window.rows.front()
            && first.is_none_or(|s| row.seq < s)
        {
            window.filtered_breaks.remove(&row.seq);
            evicted = window.rows.pop_front();
        }
        state.rejected = state
            .rejected
            .filter(|seq| first.is_some_and(|s| *seq >= s));

        // Sequence numbers are strictly increasing, even with several
        // groups, omitted section rows, or duplicate receive timestamps.
        let start = incoming.rows.partition_point(|row| row.seq <= state.seen);
        for row in incoming.rows.range(start..).filter(|r| group(r) == source) {
            if reject(row) {
                state.rejected = Some(row.seq);
                continue;
            }
            if state.rejected.take().is_some() || incoming.filtered_breaks.contains(&row.seq) {
                window.filtered_breaks.insert(row.seq);
            }
            window.rows.push_back(row.clone());
        }
        state.seen = incoming.cursor;
        // Retain only the last accepted record for a long rejected tail.
        // Never stitch it back into history when a new sample is accepted.
        let held = state.rejected.is_some();
        if held
            && window.rows.is_empty()
            && let Some(last) = evicted
        {
            window.rows.push_back(last);
        }
        // Spectrum and motion consumers must not advance on an invalid tail.
        window.cursor = window.rows.back().map_or(0, |r| r.seq);
        held
    }
    pub fn refresh(&mut self, app: &AppService) -> bool {
        let FeedOrigin::Live {
            session,
            binding,
            route,
        } = &self.origin
        else {
            // A recording is never refreshed from, or matched to, AppService.
            return false;
        };
        if self.closed {
            return false;
        }
        if app.session_key(binding.device_id) != Some(*session)
            || !app
                .live_session(*session)
                .is_some_and(|s| s.state == TransportState::Open)
            || app.protocol_route(*binding).ok().as_ref() != Some(route)
        {
            self.closed = true;
            return false;
        }
        if !self.paused {
            let Ok(history) = app.protocol_history(*binding) else {
                self.closed = true;
                return false;
            };
            self.window.update(history, route);
            if self.raw.mark() != history.dashboard_raw.mark() {
                self.raw = history.dashboard_raw.clone();
            }
        }
        true
    }
    pub fn points<'a>(
        &'a self,
        source: Group,
        field: Field<'a>,
    ) -> impl Iterator<Item = Point<'a>> + 'a {
        self.window.points(source, field)
    }
    /// Up to 128 recent exact-group records, oldest first, for one to sixteen
    /// fields. Each cell refers to that original record, including missing
    /// cells and exact integer values. No sampling or alignment by time.
    pub fn recent_samples<'a>(
        &'a self,
        source: Group,
        fields: &[Field<'_>],
        limit: usize,
    ) -> Vec<SampleRow<'a>> {
        self.window.recent_samples(source, fields, limit)
    }
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = &ProtocolRecord> {
        self.window.rows.iter().map(Arc::as_ref)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use janus_protocols::{gh_rpc::Sample, session::StructuredEvent};
    #[test]
    fn mixed_functions_retain_integer_precision_and_gaps() {
        let mut h = History::default();
        for (id, n, v) in [
            (Some(1), u32::MAX, Some(-2)),
            (None, 1, Some(3)),
            (Some(2), 5, Some(4)),
            (Some(1), 0, Some(0)),
            (Some(1), 1, None),
            (Some(1), 2, Some(6)),
            (Some(1), 8, Some(10)),
        ] {
            h.event(
                "a",
                5,
                StructuredEvent::RpcSample(Sample {
                    id,
                    frame_cnt: n,
                    algo: v.into_iter().collect(),
                    timestamp: Some(u64::MAX),
                    flags: vec![1 << 31],
                    agc_info: vec![(23, 456)],
                    ..Default::default()
                }),
            );
        }
        let mut w = Window::default();
        w.update(&h, "a");
        w.update(&h, "a");
        assert_eq!(w.rows.len(), 7);
        assert!(Arc::ptr_eq(&w.rows[0], &h.rows[0]));
        let group = Group::Rpc(Some(1));
        let points = w.points(group, Field::Algorithm(0)).collect::<Vec<_>>();
        assert_eq!(
            points.iter().map(|p| p.seq).collect::<Vec<_>>(),
            [1, 4, 5, 6, 7]
        );
        assert_eq!(
            points.iter().map(|p| p.gap_before).collect::<Vec<_>>(),
            [true, false, true, true, true]
        );
        assert_eq!(points[1].value, Some(Value::Signed(0)));
        assert_eq!(points[2].value, None);
        assert_eq!(
            read(&w.rows[0], Field::Flag(0)).unwrap().bit(31),
            Some(true)
        );
        assert_eq!(read(&w.rows[0], Field::Agc(0)), Some(Value::Words(23, 456)));
        assert_eq!(
            read(&w.rows[0], Field::DeviceTime),
            Some(Value::Unsigned(u64::MAX))
        );
        assert_eq!(w.points(Group::Rpc(None), Field::Frame).count(), 1);
    }
    #[test]
    fn recent_samples_keep_exact_rows_and_missing_cells() {
        let mut h = History::default();
        for (id, n, v) in [
            (Some(1), u32::MAX, Some(-2)),
            (Some(2), 1, Some(99)),
            (Some(1), 0, None),
            (Some(1), 2, Some(3)),
        ] {
            h.event(
                "a",
                5,
                StructuredEvent::RpcSample(Sample {
                    id,
                    frame_cnt: n,
                    algo: v.into_iter().collect(),
                    timestamp: Some(u64::MAX),
                    ..Default::default()
                }),
            );
        }
        let mut w = Window::default();
        w.update(&h, "a");
        let fields = [Field::Frame, Field::Algorithm(0), Field::DeviceTime];
        let rows = w.recent_samples(Group::Rpc(Some(1)), &fields, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].seq, 3);
        assert_eq!(
            rows[0].values,
            [
                Some(Value::Unsigned(0)),
                None,
                Some(Value::Unsigned(u64::MAX)),
            ]
        );
        assert!(!rows[0].gap_before);
        assert_eq!(rows[1].seq, 4);
        assert_eq!(rows[1].values[1], Some(Value::Signed(3)));
        assert!(rows[1].gap_before);
        assert!(w.recent_samples(Group::Rpc(Some(1)), &[], 12).is_empty());
        assert!(
            w.recent_samples(Group::Rpc(Some(1)), &[Field::Frame; 17], 12)
                .is_empty()
        );
        assert!(w.recent_samples(Group::Rpc(Some(1)), &fields, 0).is_empty());
        assert_eq!(
            w.recent_samples(Group::Rpc(Some(1)), &[Field::Frame; 16], 1)[0]
                .values
                .len(),
            16
        );
        w.filtered_breaks.insert(3);
        assert!(w.recent_samples(Group::Rpc(Some(1)), &fields, 2)[0].gap_before);
    }
    #[test]
    fn two_live_sources_pause_and_rebind_independently() {
        use std::{
            io::Write,
            net::TcpListener,
            time::{Duration, Instant},
        };
        let mut app = AppService::new();
        let connect = |app: &mut AppService| {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            let (peer, _) = listener.accept().unwrap();
            let b = app
                .bind_protocol(app.stream_binding(id).unwrap(), "wave-text", 1, None)
                .unwrap();
            (b, peer)
        };
        let (a, mut left) = connect(&mut app);
        let (b, mut right) = connect(&mut app);
        let pump = |app: &mut AppService, count| {
            let until = Instant::now() + Duration::from_secs(3);
            while [a, b]
                .iter()
                .any(|&s| app.protocol_summary(s).unwrap().records < count)
            {
                app.pump();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        left.write_all(b"x=1\n").unwrap();
        right.write_all(b"x=2\n").unwrap();
        pump(&mut app, 1);
        let mut x = Feed::attach(&app, a).unwrap();
        let mut y = Feed::attach(&app, b).unwrap();
        let latest = |f: &Feed| {
            f.points(Group::Generic, Field::Signal("x"))
                .last()
                .unwrap()
                .value
                .map(|v| match v {
                    Value::Number(n) => n,
                    _ => panic!(),
                })
        };
        assert_eq!(latest(&x), Some(1.));
        assert_eq!(latest(&y), Some(2.));
        x.set_paused(true);
        left.write_all(b"x=3\n").unwrap();
        right.write_all(b"x=4\n").unwrap();
        pump(&mut app, 2);
        assert!(x.refresh(&app) && y.refresh(&app));
        assert_eq!(latest(&x), Some(1.));
        assert_eq!(latest(&y), Some(4.));
        x.set_paused(false);
        assert!(x.refresh(&app));
        assert_eq!(latest(&x), Some(3.));
        app.bind_protocol(a, "gh-rpc", 1, None).unwrap();
        assert!(!x.refresh(&app) && x.closed());
        assert!(y.refresh(&app));
    }
    #[test]
    fn slow_cursor_reports_eviction_once_and_filters_routes() {
        let mut h = History::default();
        let mut w = Window::default();
        for i in 0..300 {
            h.record(
                if i % 2 == 0 { "a" } else { "b" },
                i,
                vec![("x".into(), i as f64)],
                vec![("device".into(), "A".into())],
            );
            if i == 0 {
                w.update(&h, "a")
            }
        }
        assert_eq!(w.rows.len(), 1);
        w.update(&h, "a");
        w.update(&h, "a");
        assert_eq!(w.lost, 43);
        assert_eq!(w.rows.len(), 128);
        assert_eq!(
            w.points(Group::Generic, Field::Text("device"))
                .last()
                .unwrap()
                .value,
            Some(Value::Text("A"))
        );
        assert_eq!(
            w.points(Group::Generic, Field::Signal("x"))
                .last()
                .unwrap()
                .value,
            Some(Value::Number(298.))
        );
    }
}
