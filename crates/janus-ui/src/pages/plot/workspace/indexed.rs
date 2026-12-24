//! Indexed plot reads are scheduled from immutable render plans. This module
//! never does source I/O on the GPUI event/render thread.
use super::{
    Chart, Cx, Document, PlotWorkspace, Stats, WindowData, chart_readout_cursor,
    notify_plot_failure, zoom_preview_range,
};
use gpui_kit::AppContext as _;
use janus_services::indexed_csv::IndexedCsv;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAIN_BUCKETS: usize = 1024;
const OVERVIEW_BUCKETS: usize = 256;
const MAX_CHARTS: usize = 6;
const MAX_KEYS: usize = MAX_CHARTS * 5;

#[derive(Debug)]
pub(super) enum QueryState<'a, T> {
    Ready(T),
    Pending,
    Error(&'a str),
}

/// Exact source identity and value for a hover label, not a display sample.
/// The original textual X field is read independently by the export worker;
/// keeping it in this cache would permit a single row with huge whitespace to
/// inflate a hover snapshot without adding information to the displayed tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HoverSample {
    pub x: i64,
    pub row: u64,
    pub value: Option<f64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Kind {
    Main,
    Overview,
    Stats,
    Hover(i64),
    Measure,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct QueryKey {
    chart: usize,
    kind: Kind,
    range: (i64, i64),
    traces: Vec<(usize, i64)>,
}
impl QueryKey {
    fn new(chart: &Chart, kind: Kind, range: (i64, i64)) -> Self {
        Self {
            chart: chart.number,
            kind,
            range,
            traces: chart
                .lines
                .iter()
                .filter(|line| line.visible)
                .map(|line| (line.col, line.delta))
                .take(super::MAX_TRACES)
                .collect(),
        }
    }
    fn buckets(&self) -> usize {
        match self.kind {
            Kind::Main => MAIN_BUCKETS,
            Kind::Overview => OVERVIEW_BUCKETS,
            _ => 1,
        }
    }
}

#[derive(Debug)]
enum Payload {
    Windows(Vec<WindowData>),
    Hover(Vec<(usize, Option<HoverSample>)>),
    Measure(Vec<(usize, Option<f64>)>),
}

type ResultValue = Result<Payload, String>;

/// One active worker per source/tab. If the view changes while it is reading,
/// signal cancellation but do not start another worker until it exits.
struct Running {
    id: u64,
    key: QueryKey,
    cancel: Arc<AtomicBool>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct Entry {
    source: Arc<IndexedCsv>,
    desired: Vec<QueryKey>,
    cache: BTreeMap<QueryKey, Payload>,
    running: Option<Running>,
    failed: Option<String>,
}
impl Entry {
    fn new(source: Arc<IndexedCsv>) -> Self {
        Self {
            source,
            desired: Vec::new(),
            cache: BTreeMap::new(),
            running: None,
            failed: None,
        }
    }
    fn set_desired(&mut self, desired: Vec<QueryKey>) {
        debug_assert!(desired.len() <= MAX_KEYS);
        self.desired = desired;
        self.cache.retain(|key, _| self.desired.contains(key));
        if let Some(running) = &self.running
            && !self.desired.contains(&running.key)
        {
            running.cancel.store(true, Ordering::Release);
        }
    }
    fn next_key(&self) -> Option<QueryKey> {
        if self.running.is_some() || self.failed.is_some() {
            return None;
        }
        self.desired
            .iter()
            .find(|key| !self.cache.contains_key(*key))
            .cloned()
    }
    fn state(&self, key: &QueryKey) -> QueryState<'_, &Payload> {
        if let Some(error) = &self.failed {
            return QueryState::Error(error);
        }
        match self.cache.get(key) {
            Some(value) => QueryState::Ready(value),
            None => QueryState::Pending,
        }
    }
    fn complete(&mut self, id: u64, key: QueryKey, value: ResultValue) -> bool {
        let Some(running) = &self.running else {
            return false;
        };
        if running.id != id || running.key != key {
            return false;
        }
        // A canceled operation can finish successfully when it races the
        // cancellation point. Do not publish it, even if its old key becomes
        // desired again meanwhile; start a fresh query instead.
        let accepted = !running.cancel.load(Ordering::Acquire) && self.desired.contains(&key);
        drop(self.running.take());
        if accepted {
            match value {
                Ok(value) => {
                    self.cache.insert(key, value);
                }
                Err(error) => {
                    // File identity/digest/read failures invalidate all snapshots.
                    // Never show a stale cached trace beside a source error.
                    self.cache.clear();
                    self.failed = Some(error);
                }
            }
        }
        accepted
    }
}

#[derive(Default)]
pub(super) struct QueryBook {
    entries: BTreeMap<usize, Entry>,
    next_id: u64,
}

impl QueryBook {
    pub(super) fn cleanup(&mut self, tab: usize) {
        self.entries.remove(&tab);
    }
    pub(super) fn cancel_all(&mut self) {
        self.entries.clear();
    }
    fn needs(&self, tab: usize, source: &Arc<IndexedCsv>, desired: &[QueryKey]) -> bool {
        self.entries.get(&tab).is_none_or(|entry| {
            !Arc::ptr_eq(&entry.source, source)
                || entry.desired != desired
                || entry.next_key().is_some()
        })
    }
    fn apply_plan(&mut self, tab: usize, source: Arc<IndexedCsv>, desired: Vec<QueryKey>) {
        if self
            .entries
            .get(&tab)
            .is_some_and(|entry| !Arc::ptr_eq(&entry.source, &source))
        {
            self.cleanup(tab);
        }
        self.entries
            .entry(tab)
            .or_insert_with(|| Entry::new(source))
            .set_desired(desired);
    }
    fn start(&mut self, tab: usize) -> Option<Work> {
        let entry = self.entries.get_mut(&tab)?;
        let key = entry.next_key()?;
        self.next_id = self.next_id.checked_add(1)?;
        let id = self.next_id;
        let cancel = Arc::new(AtomicBool::new(false));
        entry.running = Some(Running {
            id,
            key: key.clone(),
            cancel: cancel.clone(),
        });
        Some(Work {
            id,
            source: entry.source.clone(),
            key,
            cancel,
        })
    }
    fn complete(
        &mut self,
        tab: usize,
        id: u64,
        source: &Arc<IndexedCsv>,
        key: QueryKey,
        value: ResultValue,
    ) -> bool {
        self.entries.get_mut(&tab).is_some_and(|entry| {
            Arc::ptr_eq(&entry.source, source) && entry.complete(id, key, value)
        })
    }
    fn state<'a>(
        &'a self,
        tab: usize,
        doc: &Document,
        key: &QueryKey,
    ) -> QueryState<'a, &'a Payload> {
        let Some(source) = doc.indexed_source() else {
            return QueryState::Pending;
        };
        let Some(entry) = self
            .entries
            .get(&tab)
            .filter(|entry| Arc::ptr_eq(&entry.source, source))
        else {
            return QueryState::Pending;
        };
        entry.state(key)
    }
}

impl Drop for QueryBook {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

struct Work {
    id: u64,
    source: Arc<IndexedCsv>,
    key: QueryKey,
    cancel: Arc<AtomicBool>,
}

fn desired(w: &PlotWorkspace, doc: &Document) -> Vec<QueryKey> {
    let mut main = Vec::new();
    let mut hover = Vec::new();
    let mut stats = Vec::new();
    let mut overview = Vec::new();
    for (id, chart) in doc.charts.iter().take(MAX_CHARTS).enumerate() {
        if !chart.lines.iter().any(|line| line.visible) {
            continue;
        }
        let view = zoom_preview_range(doc, chart, id, w);
        main.push(QueryKey::new(chart, Kind::Main, view));
        if w.pane.drag.is_none()
            && let Some((x, _)) =
                chart_readout_cursor(doc, id, w.pane.active, w.pane.chart_hover, view)
        {
            hover.push(QueryKey::new(chart, Kind::Hover(x), view));
        }
        if chart.tools || chart.offsets {
            stats.push(QueryKey::new(
                chart,
                Kind::Stats,
                chart.selection.unwrap_or(chart.range),
            ));
        }
        if let Some(range) = chart.selection {
            stats.push(QueryKey::new(chart, Kind::Measure, range));
        }
        if chart.overview_visible {
            overview.push(QueryKey::new(chart, Kind::Overview, doc.extent()));
        }
    }
    // For a pan, get the current chart(s) before secondary overview work. When
    // the view is stable, exact hover receives priority over secondary queries.
    main.extend(hover);
    main.extend(stats);
    main.extend(overview);
    main
}

/// Render computes only the small desired-key vector. Deferral performs the
/// actual mutation after the current immutable model/pane borrow is released.
pub(super) fn ensure_visible(w: &PlotWorkspace, cx: &mut Cx<'_>) {
    let tab = w.pane.active;
    let Some(doc) = w.document(tab) else { return };
    let Some(source) = doc.indexed_source() else {
        return;
    };
    let keys = desired(w, doc);
    if !w.indexed_queries.needs(tab, source, &keys) {
        return;
    }
    let source = source.clone();
    let weak = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = weak.update(cx, |app, cx| {
            let w = &mut app.plot_workspace;
            if !w
                .document(tab)
                .and_then(Document::indexed_source)
                .is_some_and(|current| Arc::ptr_eq(current, &source))
            {
                return;
            }
            w.indexed_queries.apply_plan(tab, source, keys);
            pump(w, tab, cx);
        });
    });
}

/// A single task drains the desired plan for this tab, one cancellable source
/// query at a time. All completion keys and source identity are revalidated.
fn pump(w: &mut PlotWorkspace, tab: usize, cx: &mut Cx<'_>) {
    let Some(work) = w.indexed_queries.start(tab) else {
        return;
    };
    let source = work.source.clone();
    let key = work.key.clone();
    let id = work.id;
    cx.spawn(async move |this, cx| {
        let result = cx.background_spawn(async move { execute(&work) }).await;
        let _ = this.update(cx, |app, cx| {
            let w = &mut app.plot_workspace;
            if !w
                .document(tab)
                .and_then(Document::indexed_source)
                .is_some_and(|current| Arc::ptr_eq(current, &source))
            {
                return;
            }
            let error = result.as_ref().err().cloned();
            let accepted = w.indexed_queries.complete(tab, id, &source, key, result);
            if accepted {
                cx.notify();
            }
            pump(w, tab, cx);
            if accepted && let Some(error) = error {
                // Only a completed active query can invalidate this source;
                // the cache prevents repeated failure notifications at render.
                notify_plot_failure(
                    app,
                    crate::operation_notice::NoticeScope::Tab(crate::Route::Plot, tab as u64),
                    error,
                );
            }
        });
    })
    .detach();
}

/// Restrict inverse offsets in i128 to the source's exact half-open extent.
/// Performing the subtraction in i64 could wrap or discard a valid overlap.
fn unshifted(display: (i64, i64), delta: i64, extent: (i64, i64)) -> Option<(i64, i64)> {
    let left = (i128::from(display.0) - i128::from(delta)).max(i128::from(extent.0));
    let right = (i128::from(display.1) - i128::from(delta)).min(i128::from(extent.1));
    (left < right)
        .then(|| (i64::try_from(left).ok(), i64::try_from(right).ok()))
        .and_then(|(l, r)| Some((l?, r?)))
}

fn inverse_x(x: i64, delta: i64, extent: (i64, i64)) -> Option<i64> {
    let value = i128::from(x) - i128::from(delta);
    (i128::from(extent.0)..i128::from(extent.1))
        .contains(&value)
        .then(|| i64::try_from(value).ok())
        .flatten()
}

fn by_delta(traces: &[(usize, i64)]) -> BTreeMap<i64, Vec<usize>> {
    let mut map = BTreeMap::<_, Vec<_>>::new();
    for &(col, delta) in traces {
        map.entry(delta).or_default().push(col);
    }
    map
}

fn execute(work: &Work) -> ResultValue {
    let source = &work.source;
    let key = &work.key;
    let cancel = &work.cancel;
    // Even a completely out-of-range offset must not attest a changed source.
    source.verify_current(cancel)?;
    let extent = source.metadata().extent;
    let groups = by_delta(&key.traces);
    match key.kind {
        Kind::Main | Kind::Overview | Kind::Stats => {
            let mut result = BTreeMap::<(usize, i64), WindowData>::new();
            for (delta, cols) in groups {
                if let Some(range) = unshifted(key.range, delta, extent) {
                    let windows = source.query(&cols, range, key.buckets(), cancel)?;
                    let expected: BTreeSet<_> = cols.iter().copied().collect();
                    let returned: BTreeSet<_> = windows.iter().map(|w| w.column).collect();
                    if windows.len() != cols.len() || expected != returned {
                        return Err("Indexed CSV returned an invalid trace set.".into());
                    }
                    for window in windows {
                        let stats = Stats {
                            n: usize::try_from(window.stats.n)
                                .map_err(|_| "Indexed CSV statistics count overflow.")?,
                            min: window.stats.min,
                            max: window.stats.max,
                            mean: window.stats.mean,
                        };
                        let points = if key.kind == Kind::Stats {
                            Vec::new()
                        } else {
                            window
                                .points
                                .into_iter()
                                .map(|point| {
                                    let x = point
                                        .x
                                        .checked_add(delta)
                                        .ok_or("Indexed CSV shifted coordinate overflow.")?;
                                    if !(key.range.0..key.range.1).contains(&x) {
                                        return Err(
                                            "Indexed CSV returned a coordinate outside the view.",
                                        );
                                    }
                                    Ok((x, point.y, point.gap))
                                })
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        result.insert((window.column, delta), WindowData { points, stats });
                    }
                } else {
                    for col in cols {
                        result.insert((col, delta), WindowData::default());
                    }
                }
            }
            let windows = key
                .traces
                .iter()
                .map(|trace| {
                    result
                        .remove(trace)
                        .ok_or("Indexed CSV trace result missing.")
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Payload::Windows(windows))
        }
        Kind::Hover(x) => {
            let mut result = Vec::new();
            for (delta, cols) in groups {
                let row = match inverse_x(x, delta, extent) {
                    Some(x) => source.nearest(x, cancel)?,
                    None => None,
                };
                for col in cols {
                    result.push((
                        col,
                        row.as_ref().map(|row| HoverSample {
                            x: row.x,
                            row: row.row,
                            value: row.values.get(col).copied().flatten(),
                        }),
                    ));
                }
            }
            Ok(Payload::Hover(result))
        }
        Kind::Measure => {
            let mut result = Vec::new();
            for (delta, cols) in groups {
                let left = match inverse_x(key.range.0, delta, extent) {
                    Some(x) => source.nearest(x, cancel)?,
                    None => None,
                };
                // The right guide remains inclusive for measurement; it is not
                // the excluded right edge of the separate statistics window.
                let right = match inverse_x(key.range.1, delta, extent) {
                    Some(x) => source.nearest(x, cancel)?,
                    None => None,
                };
                for col in cols {
                    let value = left
                        .as_ref()
                        .and_then(|row| row.values.get(col).copied().flatten())
                        .zip(
                            right
                                .as_ref()
                                .and_then(|row| row.values.get(col).copied().flatten()),
                        )
                        .map(|(left, right)| right - left)
                        .filter(|value| value.is_finite());
                    result.push((col, value));
                }
            }
            Ok(Payload::Measure(result))
        }
    }
}

fn windows<'a>(
    w: &'a PlotWorkspace,
    doc: &Document,
    chart: &Chart,
    kind: Kind,
    range: (i64, i64),
) -> QueryState<'a, &'a [WindowData]> {
    let key = QueryKey::new(chart, kind, range);
    if key.traces.is_empty() {
        return QueryState::Ready(&[]);
    }
    match w.indexed_queries.state(w.pane.active, doc, &key) {
        QueryState::Ready(Payload::Windows(data)) => QueryState::Ready(data),
        QueryState::Error(error) => QueryState::Error(error),
        _ => QueryState::Pending,
    }
}

pub(super) fn window<'a>(
    w: &'a PlotWorkspace,
    doc: &Document,
    chart: &Chart,
    range: (i64, i64),
    overview: bool,
) -> QueryState<'a, &'a [WindowData]> {
    windows(
        w,
        doc,
        chart,
        if overview { Kind::Overview } else { Kind::Main },
        range,
    )
}

pub(super) fn stats<'a>(
    w: &'a PlotWorkspace,
    doc: &Document,
    chart: &Chart,
) -> QueryState<'a, &'a [WindowData]> {
    windows(
        w,
        doc,
        chart,
        Kind::Stats,
        chart.selection.unwrap_or(chart.range),
    )
}

pub(super) fn hover<'a>(
    w: &'a PlotWorkspace,
    doc: &Document,
    chart: &Chart,
    x: i64,
    col: usize,
) -> QueryState<'a, Option<HoverSample>> {
    let Some(id) = doc.charts.iter().position(|c| c.number == chart.number) else {
        return QueryState::Pending;
    };
    let view = zoom_preview_range(doc, chart, id, w);
    let key = QueryKey::new(chart, Kind::Hover(x), view);
    match w.indexed_queries.state(w.pane.active, doc, &key) {
        QueryState::Ready(Payload::Hover(rows)) => QueryState::Ready(
            rows.iter()
                .find(|(column, _)| *column == col)
                .and_then(|(_, row)| *row),
        ),
        QueryState::Error(error) => QueryState::Error(error),
        _ => QueryState::Pending,
    }
}

pub(super) fn measurement<'a>(
    w: &'a PlotWorkspace,
    doc: &Document,
    chart: &Chart,
    col: usize,
) -> QueryState<'a, Option<f64>> {
    let Some(range) = chart.selection else {
        return QueryState::Pending;
    };
    let key = QueryKey::new(chart, Kind::Measure, range);
    match w.indexed_queries.state(w.pane.active, doc, &key) {
        QueryState::Ready(Payload::Measure(values)) => QueryState::Ready(
            values
                .iter()
                .find(|(column, _)| *column == col)
                .and_then(|(_, value)| *value),
        ),
        QueryState::Error(error) => QueryState::Error(error),
        _ => QueryState::Pending,
    }
}

/// One accepted source error makes all cached windows stale until re-selection.
pub(super) fn source_error<'a>(w: &'a PlotWorkspace, doc: &Document) -> Option<&'a str> {
    let source = doc.indexed_source()?;
    let entry = w.indexed_queries.entries.get(&w.pane.active)?;
    Arc::ptr_eq(&entry.source, source)
        .then(|| entry.failed.as_deref())
        .flatten()
}
#[cfg(test)]
mod tests {
    use super::*;

    use janus_services::indexed_csv::CsvOptions;
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::PathBuf,
        sync::atomic::AtomicU64,
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "janus-indexed-query-test-{}-{}.csv",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .unwrap();
            file.write_all(b"x,a,b\n1,0,11\n1,,22\n3,6,33\n3,8,44\n5,10,55\n")
                .unwrap();
            Self(path)
        }
        fn source(&self) -> Arc<IndexedCsv> {
            Arc::new(
                IndexedCsv::open(
                    &self.0,
                    &CsvOptions {
                        numeric_x: true,
                        time_column: Some(0),
                        ..CsvOptions::default()
                    },
                    &AtomicBool::new(false),
                    |_, _| {},
                )
                .unwrap(),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn key(kind: Kind) -> QueryKey {
        QueryKey {
            chart: 1,
            kind,
            range: (1_000_000, 5_000_001),
            traces: vec![(0, 0), (1, -2_000_000)],
        }
    }

    #[test]
    fn stale_running_query_is_canceled_and_never_reinserted() {
        let fixture = Fixture::new();
        let source = fixture.source();
        let mut book = QueryBook::default();
        let old = key(Kind::Main);
        let new = key(Kind::Overview);
        book.apply_plan(2, source.clone(), vec![old.clone()]);
        assert!(matches!(book.entries[&2].state(&old), QueryState::Pending));
        let first = book.start(2).unwrap();
        book.apply_plan(2, source.clone(), vec![new.clone()]);
        assert!(first.cancel.load(Ordering::Acquire));
        assert!(book.start(2).is_none(), "canceled worker must finish first");
        // Even a key that becomes desired again cannot publish the canceled result.
        book.apply_plan(2, source.clone(), vec![old.clone()]);
        assert!(!book.complete(
            2,
            first.id,
            &source,
            old.clone(),
            Ok(Payload::Windows(vec![]))
        ));
        assert!(book.entries[&2].cache.is_empty());
        let second = book.start(2).unwrap();
        assert_ne!(first.id, second.id);
        assert!(book.complete(2, second.id, &source, old.clone(), execute(&second)));
        assert!(matches!(
            book.entries[&2].cache.get(&old),
            Some(Payload::Windows(_))
        ));
        assert!(book.start(2).is_none());
        // A later failure invalidates previously accepted data, not a zero count.
        book.apply_plan(2, source.clone(), vec![old.clone(), new.clone()]);
        let third = book.start(2).unwrap();
        assert!(book.complete(2, third.id, &source, new.clone(), Err("changed".into())));
        assert!(book.entries[&2].cache.is_empty());
        assert_eq!(book.entries[&2].failed.as_deref(), Some("changed"));
        assert!(matches!(
            book.entries[&2].state(&old),
            QueryState::Error("changed")
        ));
        assert!(book.start(2).is_none());
        // Replacing the source under an existing tab clears the error and ignores all
        // completions from the old source/nonce.
        let replacement = fixture.source();
        book.apply_plan(2, replacement.clone(), vec![old.clone()]);
        assert!(book.entries[&2].failed.is_none());
        assert!(!book.complete(2, third.id, &source, new, Ok(Payload::Windows(vec![]))));
        let pending = book.start(2).unwrap();
        book.cleanup(2);
        assert!(pending.cancel.load(Ordering::Acquire));
        assert!(!book.entries.contains_key(&2));
    }

    #[test]
    fn worker_queries_exact_raw_rows_and_stats_with_independent_offsets() {
        let fixture = Fixture::new();
        let source = fixture.source();
        let work = |key| Work {
            id: 1,
            source: source.clone(),
            key,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let Payload::Windows(windows) = execute(&work(key(Kind::Main))).unwrap() else {
            panic!("wrong payload");
        };
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].stats.n, 4);
        assert_eq!(windows[0].stats.min, 0.);
        assert_eq!(windows[0].stats.max, 10.);
        assert_eq!(windows[1].stats.n, 3);
        assert_eq!(windows[1].stats.min, 33.);
        assert_eq!(windows[1].stats.max, 55.);
        assert!(
            windows[1]
                .points
                .iter()
                .all(|(x, _, _)| (1_000_000..5_000_001).contains(x))
        );
        let Payload::Hover(rows) = execute(&work(key(Kind::Hover(1_000_000)))).unwrap() else {
            panic!("wrong payload");
        };
        assert!(rows.contains(&(
            0,
            Some(HoverSample {
                x: 1_000_000,
                row: 0,
                value: Some(0.)
            })
        )));
        assert!(rows.contains(&(
            1,
            Some(HoverSample {
                x: 3_000_000,
                row: 2,
                value: Some(33.)
            })
        )));
        let Payload::Measure(values) = execute(&work(key(Kind::Measure))).unwrap() else {
            panic!("wrong payload");
        };
        // Range's right endpoint is exactly the excluded source endpoint; no
        // inventing a final sample when the cursor is outside the source.
        assert!(values.contains(&(0, None)));
        assert!(values.contains(&(1, None)));
    }

    #[test]
    fn inverse_offset_clamps_half_open_range_without_overflow() {
        assert_eq!(unshifted((0, 10), 3, (0, 20)), Some((0, 7)));
        assert_eq!(unshifted((0, 10), -3, (0, 20)), Some((3, 13)));
        assert_eq!(unshifted((0, 10), -20, (0, 20)), None);
        assert_eq!(
            unshifted((i64::MIN, i64::MIN + 100), i64::MIN, (0, 20)),
            Some((0, 20))
        );
        assert_eq!(
            unshifted((i64::MAX - 10, i64::MAX), i64::MAX, (-20, 10)),
            Some((-10, 0))
        );
        assert_eq!(inverse_x(i64::MAX, i64::MIN, (0, 20)), None);
        assert_eq!(inverse_x(20, 0, (0, 20)), None);
        assert_eq!(inverse_x(20, 1, (0, 20)), Some(19));
    }

    #[test]
    fn query_key_includes_order_offsets_purpose_and_exact_hover() {
        let traces = vec![(2, -1), (0, 8), (4, -1)];
        let main = QueryKey {
            chart: 7,
            kind: Kind::Main,
            range: (1, 12),
            traces: traces.clone(),
        };
        let mut changed = main.clone();
        changed.kind = Kind::Stats;
        assert_ne!(main, changed);
        changed = main.clone();
        changed.traces.swap(0, 1);
        assert_ne!(main, changed);
        changed = main.clone();
        changed.traces[1].1 += 1;
        assert_ne!(main, changed);
        let mut hover = main.clone();
        hover.kind = Kind::Hover(1);
        changed = hover.clone();
        changed.kind = Kind::Hover(2);
        assert_ne!(hover, changed);
        assert_eq!(by_delta(&traces)[&-1], [2, 4]);
        assert_eq!(main.buckets(), MAIN_BUCKETS);
        assert_eq!(changed.buckets(), 1);
    }
}
