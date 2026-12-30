//! GPUI adapter for bounded CSV previews and deterministic decoded mock samples.
use super::export::{
    Snapshot, Y_TICK_COUNT, YProjection, project, project_windows, y_axes, y_axes_from_bounds,
};
use super::{channel_color, memory::*};
use crate::pages::PageContext;
use crate::ui::NeutralOutline as _;
use crate::ui::{
    design::{control, space},
    regular_button, regular_input,
};
use crate::{
    JanusApp,
    components::app_icon::{Icon, IconId},
    ui::Tokens,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, AppContext, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window,
    base::{
        Selectable,
        input::{InputEvent, InputState},
    },
    component::{
        Disableable, Sizable, Size,
        button::{Button, ButtonVariants},
        input::Input,
        switch::Switch,
    },
    div, px, relative, rgb,
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

mod add_chart;
pub(crate) mod board;
mod choices;
mod csv_dialog;
mod csv_open;
#[cfg(target_os = "linux")]
mod csv_picker_linux;
#[cfg(target_os = "macos")]
mod csv_picker_macos;
mod csv_snapshot;
#[cfg(windows)]
use crate::pages::file_picker::{Filter, pick};
mod detached;
mod detached_view;
mod first_frame;
mod fixed;
mod functions;
#[cfg(test)]
mod grid;
mod hardware;
mod indexed;
#[cfg(all(test, feature = "fixture-driver"))]
mod indexed_integration;
mod indexed_messages;
mod pane;
mod parity;
mod protocol_source;
mod source_devices;
mod zoom;
type Cx<'a> = Context<'a, JanusApp>;

fn notify_plot_failure(
    app: &mut JanusApp,
    scope: crate::operation_notice::NoticeScope,
    detail: String,
) {
    use crate::operation_notice::{Notice, NoticeKind};
    let en = app.language == janus_services::Language::English;
    let caption = if en {
        "Plot operation failed"
    } else {
        "绘图操作失败"
    };
    app.enqueue_notice(Notice::new(NoticeKind::Error, caption, status(&detail, en)).scope(scope));
}

fn defer_plot_failure(cx: &mut Cx<'_>, origin: AnyWindowHandle, detail: String) {
    let weak = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = weak.update(cx, |app, cx| {
            notify_plot_failure(
                app,
                crate::operation_notice::NoticeScope::Window(origin),
                detail,
            );
            cx.notify();
        });
    });
}

fn defer_csv_failure(cx: &mut Cx<'_>, origin: AnyWindowHandle, issue: CsvIssue) {
    let weak = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = weak.update(cx, |app, cx| {
            let en = app.language == janus_services::Language::English;
            use crate::operation_notice::{Notice, NoticeKind, NoticeScope};
            let caption = if en {
                "CSV operation failed"
            } else {
                "CSV 操作失败"
            };
            app.enqueue_notice(
                Notice::new(NoticeKind::Error, caption, csv_status(&issue, en))
                    .scope(NoticeScope::Window(origin)),
            );
            cx.notify();
        });
    });
}

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
pub(crate) mod mcp_view {
    use super::*;
    use crate::mcp_live::{Rejected, Summary, Target, Trace, View, ViewTransport};
    use janus_services::{AppService, ServiceMode, TransportState, TransportType};

    pub(crate) struct PlotView<'a> {
        pub(super) waves: &'a BTreeMap<usize, hardware::DeviceWave>,
        pub(super) documents: &'a mut BTreeMap<usize, (String, Document)>,
        pub(super) service: &'a AppService,
    }

    impl PlotView<'_> {
        #[cfg(test)]
        pub(crate) fn target(&self, tab: usize) -> Option<Target> {
            let binding = self.waves.get(&tab)?.binding;
            let key = self.service.session_key(binding.device_id)?;
            let target = Target { tab, binding, key };
            self.observe(target)?;
            Some(target)
        }
    }

    pub(super) fn current_binding(service: &AppService, target: Target) -> bool {
        service.mode() == ServiceMode::Hardware
            && service.session_key(target.binding.device_id) == Some(target.key)
            && service
                .live_session(target.key)
                .is_some_and(|session| session.state == TransportState::Open)
            && service.stream_binding(target.binding.device_id).ok() == Some(target.binding)
    }

    pub(super) fn summary(doc: &Document, target: Target) -> Option<Summary> {
        // Before the first sample, the generic DeviceWave slot can be rebuilt
        // under the same tab id (or promoted to a GH function tab). It is not
        // stable enough to authorize until it has received data.
        if !doc.uart
            || doc.stale
            || doc.is_example
            || doc.data.x.is_empty()
            || doc.mcp_view_revision == u64::MAX
        {
            return None;
        }
        let transport = match target.binding.transport {
            TransportType::Serial => ViewTransport::Uart,
            TransportType::BleNative => ViewTransport::Ble,
            TransportType::Tcp => ViewTransport::Tcp,
            _ => return None,
        };
        Some(Summary {
            transport,
            paused: doc.paused,
            revision: doc.mcp_view_revision,
        })
    }

    #[cfg(windows)]
    pub(super) fn trace_choices(doc: &Document) -> impl Iterator<Item = (Trace, String)> + '_ {
        doc.charts.iter().flat_map(move |chart| {
            chart.lines.iter().filter_map(move |line| {
                let trace = trace_identity(doc, line)?;
                let channel = doc.data.names.get(trace.column)?;
                Some((trace, format!("{} · {}", chart.number, channel)))
            })
        })
    }

    fn trace_identity(doc: &Document, line: &Line) -> Option<Trace> {
        (line.visible).then_some(Trace {
            id: line.mcp_id?,
            generation: doc.generation,
            column: line.col,
            offset: line.delta,
        })
    }

    fn locate_trace(doc: &Document, trace: Trace) -> Option<&Chart> {
        doc.charts.iter().find(|chart| {
            chart.lines.iter().any(|line| {
                trace_identity(doc, line) == Some(trace) && doc.data.names.get(line.col).is_some()
            })
        })
    }

    #[cfg(windows)]
    fn snapshot(doc: &Document, trace: Trace) -> Option<janus_core::mcp_bridge::ChartStatistics> {
        let chart = locate_trace(doc, trace)?;
        let stats = doc
            .data
            .mcp_stats(trace.column, chart.range, trace.offset)?;
        janus_core::mcp_bridge::ChartStatistics::from_aggregates(
            u32::try_from(stats.n).ok()?,
            stats.min,
            stats.max,
            if stats.mean.is_finite() {
                stats.mean.clamp(stats.min, stats.max)
            } else {
                return None;
            },
        )
    }

    fn pause_exact(doc: &mut Document, target: Target, revision: u64) -> Result<Summary, Rejected> {
        let before = summary(doc, target).ok_or(Rejected::StaleTarget)?;
        if before.revision != revision {
            return Err(Rejected::StaleRevision);
        }
        if !before.paused {
            if revision == u64::MAX - 1 {
                return Err(Rejected::Exhausted);
            }
            doc.toggle_live_pause();
        }
        summary(doc, target).ok_or(Rejected::StaleTarget)
    }

    impl View for PlotView<'_> {
        fn observe(&self, target: Target) -> Option<Summary> {
            let wave = self.waves.get(&target.tab)?;
            if wave.binding != target.binding || !current_binding(self.service, target) {
                return None;
            }
            let (_, doc) = self.documents.get(&target.tab)?;
            summary(doc, target)
        }

        fn trace_current(&self, target: Target, trace: Trace) -> bool {
            self.observe(target).is_some()
                && self
                    .documents
                    .get(&target.tab)
                    .is_some_and(|(_, doc)| locate_trace(doc, trace).is_some())
        }

        #[cfg(all(windows, feature = "mcp-local-dev"))]
        fn freeze_statistics(
            &self,
            target: Target,
            trace: Trace,
        ) -> Option<janus_core::mcp_bridge::ChartStatistics> {
            self.observe(target)?;
            snapshot(&self.documents.get(&target.tab)?.1, trace)
        }

        fn pause(&mut self, target: Target, revision: u64) -> Result<Summary, Rejected> {
            self.observe(target).ok_or(Rejected::StaleTarget)?;
            let (_, doc) = self
                .documents
                .get_mut(&target.tab)
                .ok_or(Rejected::StaleTarget)?;
            pause_exact(doc, target, revision)
        }
    }

    #[cfg(all(test, windows))]
    pub(super) fn private_fixture_view(target: Target) -> (impl View, Trace) {
        struct ViewFixture {
            target: Target,
            doc: Document,
        }
        impl View for ViewFixture {
            fn observe(&self, target: Target) -> Option<Summary> {
                (target == self.target)
                    .then(|| summary(&self.doc, target))
                    .flatten()
            }
            fn trace_current(&self, target: Target, trace: Trace) -> bool {
                self.observe(target).is_some() && locate_trace(&self.doc, trace).is_some()
            }
            #[cfg(feature = "mcp-local-dev")]
            fn freeze_statistics(
                &self,
                target: Target,
                trace: Trace,
            ) -> Option<janus_core::mcp_bridge::ChartStatistics> {
                self.observe(target)?;
                snapshot(&self.doc, trace)
            }
            fn pause(&mut self, target: Target, revision: u64) -> Result<Summary, Rejected> {
                if target != self.target {
                    return Err(Rejected::StaleTarget);
                }
                pause_exact(&mut self.doc, target, revision)
            }
        }
        let mut doc = Document::build(Dataset {
            axis: Axis::Regular { hz: 25. },
            x: (0..6).collect(),
            names: vec!["channel".into()],
            values: vec![(0..6).map(|x| Some(f64::from(x) * 2.)).collect()],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        });
        doc.uart = true;
        let trace = trace_choices(&doc).next().expect("fixture trace").0;
        (ViewFixture { target, doc }, trace)
    }

    #[cfg(windows)]
    #[test]
    fn mcp_trace_is_bound_to_its_visible_line_even_when_indices_are_reused() {
        let mut doc = Document::build(Dataset {
            axis: Axis::Regular { hz: 25. },
            x: (0..10).collect(),
            names: vec!["channel".into()],
            values: vec![(0..10).map(|x| Some(f64::from(x))).collect()],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        });
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].range = (0, 4);
        assert!(snapshot(&doc, trace).is_none());
        doc.charts[0].range = (0, 5);
        let frozen = snapshot(&doc, trace).unwrap();
        assert_eq!((frozen.count(), frozen.min(), frozen.max()), (5, 0., 4.));
        doc.charts[0].range = (5, 10);
        assert!(locate_trace(&doc, trace).is_some());
        assert_eq!(
            (frozen.min(), snapshot(&doc, trace).unwrap().min()),
            (0., 5.)
        );
        doc.charts[0].lines[0].set_visible(false);
        doc.charts[0].lines[0].set_visible(true);
        assert!(locate_trace(&doc, trace).is_none());
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].lines[0].set_delta(2);
        doc.charts[0].lines[0].set_delta(0);
        assert!(locate_trace(&doc, trace).is_none());
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].cycle_visibility();
        doc.charts[0].cycle_visibility();
        assert!(locate_trace(&doc, trace).is_none());
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].solo(1);
        doc.charts[0].solo(0);
        assert!(locate_trace(&doc, trace).is_none());
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].edit(&doc.data.axis, 0, "1").unwrap();
        doc.charts[0].lines[0].set_delta(0);
        assert!(locate_trace(&doc, trace).is_none());
        let trace = trace_choices(&doc).next().unwrap().0;
        doc.charts[0].assign(0);
        doc.charts[0].assign(0);
        assert!(locate_trace(&doc, trace).is_none());
        assert!(trace_choices(&doc).next().is_some());
    }

    #[test]
    fn mcp_live_document_compare_and_set_detects_pause_resume_aba_without_changing_data() {
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let mut doc = Document::build(Dataset {
            axis: Axis::Regular { hz: 25. },
            x: vec![0],
            names: vec!["channel".into()],
            values: vec![vec![Some(42.)]],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        });
        assert_eq!(
            summary(&doc, target),
            None,
            "offline CSV is not a grant target"
        );
        doc.uart = true;
        let sample_x = std::mem::take(&mut doc.data.x);
        assert_eq!(
            summary(&doc, target),
            None,
            "first-frame placeholder cannot be granted"
        );
        doc.data.x = sample_x;
        let observed = summary(&doc, target).unwrap();
        assert!(!observed.paused);
        assert_eq!(observed.revision, 0);
        doc.toggle_live_pause();
        doc.latest();
        assert_eq!(
            pause_exact(&mut doc, target, observed.revision),
            Err(Rejected::StaleRevision)
        );
        assert!(!doc.paused);
        let paused = pause_exact(&mut doc, target, 2).unwrap();
        assert!(paused.paused);
        assert_eq!(paused.revision, 3);
        assert_eq!(pause_exact(&mut doc, target, 3), Ok(paused));
        assert_eq!(doc.data.values[0], [Some(42.)]);
        doc.latest();
        doc.mcp_view_revision = u64::MAX - 1;
        assert_eq!(
            pause_exact(&mut doc, target, u64::MAX - 1),
            Err(Rejected::Exhausted)
        );
        assert!(!doc.paused);
        doc.stale = true;
        assert_eq!(pause_exact(&mut doc, target, 3), Err(Rejected::StaleTarget));
    }

    #[test]
    fn mcp_live_device_binding_refuses_mock_and_disconnected_services() {
        let target = crate::mcp_live::tests::target(1, 2, 3);
        let mock = AppService::with_mode(ServiceMode::Mock);
        assert!(!current_binding(&mock, target));
        assert!(!current_binding(
            &AppService::with_mode(ServiceMode::Hardware),
            target
        ));
        let adapter = PlotView {
            waves: &BTreeMap::new(),
            documents: &mut BTreeMap::new(),
            service: &mock,
        };
        assert_eq!(adapter.target(LIVE_TAB), None);
        assert_eq!(adapter.observe(target), None);
    }
}

use std::path::PathBuf;
enum Export {
    Csv(String),
    IndexedCsv(janus_services::indexed_csv_export::PlotCsvExport),
    Png(Snapshot),
}
type Field = Entity<InputState>;
#[derive(Clone, Copy)]
struct Editor {
    chart: usize,
    col: usize,
    original: i64,
}

#[derive(Clone, Copy)]
struct ChartDrag {
    tab: usize,
    chart: usize,
    number: usize,
    overview: bool,
    mode: zoom::Mode,
    bounds: Bounds<Pixels>,
    view: (i64, i64),
    coordinates: (i64, i64),
    start: Pixels,
    origin: i64,
    current: Pixels,
}

impl ChartDrag {
    fn matches(self, tab: usize, chart: usize, number: usize, overview: bool) -> bool {
        (self.tab, self.chart, self.number, self.overview) == (tab, chart, number, overview)
    }

    fn range(self, x: Pixels, doc: &Document, preview: bool) -> Option<(i64, i64)> {
        let end = chart_x(self.bounds, x, self.coordinates)?;
        let moved = f32::from(x - self.start).abs() >= space::XS;
        if preview && !moved {
            return None;
        }
        let quantum = match doc.axis() {
            Axis::Time { quantum, .. } => *quantum,
            _ => 1,
        };
        zoom::target(
            self.mode,
            self.view,
            self.origin,
            end,
            moved,
            doc.extent(),
            quantum,
        )
    }
}

#[derive(Clone, Copy)]
struct ZoomWheel {
    chart: usize,
    number: usize,
    range: (i64, i64),
    linked: bool,
    at: std::time::Instant,
}
fn zoom_target(w: &PlotWorkspace, d: &Document) -> usize {
    w.pane
        .zoom_target
        .filter(|(tab, _)| *tab == w.pane.active)
        .and_then(|(_, number)| d.charts.iter().position(|chart| chart.number == number))
        .unwrap_or(0)
}

fn zoom_preview_range(d: &Document, c: &Chart, id: usize, w: &PlotWorkspace) -> (i64, i64) {
    w.pane
        .drag
        .filter(|gesture| {
            (gesture.tab, gesture.chart, gesture.number) == (w.pane.active, id, c.number)
                && !matches!(gesture.mode, zoom::Mode::ZoomPlot | zoom::Mode::SelectPlot)
        })
        .and_then(|gesture| gesture.range(gesture.current, d, true))
        .unwrap_or(c.range)
}

fn chart_x(bounds: Bounds<Pixels>, position: Pixels, range: (i64, i64)) -> Option<i64> {
    let width = f32::from(bounds.size.width);
    if width <= 0. || range.1 <= range.0 {
        return None;
    }
    let fraction = (f32::from(position - bounds.origin.x) / width).clamp(0., 1.);
    let span = i128::from(range.1) - i128::from(range.0);
    let offset = ((f64::from(fraction) * span as f64).round() as i128).clamp(0, span);
    Some((i128::from(range.0) + offset) as i64)
}

// Both hosts nudge the same overview lens. Shift edits its left edge,
// Alt its right edge, and no modifier translates the entire viewport.
fn nudge_range(
    range: (i64, i64),
    extent: (i64, i64),
    direction: i64,
    shift: bool,
    alt: bool,
    quantum: i64,
) -> Option<(i64, i64)> {
    let (mode, x) = if shift {
        (zoom::Mode::StartOverview, range.0)
    } else if alt {
        (zoom::Mode::EndOverview, range.1)
    } else {
        (zoom::Mode::MoveOverview, range.0)
    };
    let step = (range.1.saturating_sub(range.0) / 20).max(1);
    zoom::target(
        mode,
        range,
        x,
        x.saturating_add(step * direction),
        true,
        extent,
        quantum,
    )
}

const LIVE_TAB: usize = 2;

fn plot_language(en: bool) -> janus_services::Language {
    if en {
        janus_services::Language::English
    } else {
        janus_services::Language::SimplifiedChinese
    }
}

fn stream_tab(doc: &Document, en: bool) -> (u64, String) {
    let name = match (doc.stale, en) {
        (true, true) => "Frozen · Mock",
        (true, false) => "已冻结 · Mock",
        (false, true) => "Live · Mock",
        (false, false) => "实时 · Mock",
    };
    (LIVE_TAB as u64, name.into())
}
const MAX_CSV_TABS: usize = 8;

struct CsvTabs {
    next: usize,
    documents: BTreeMap<usize, (String, Document)>,
}

impl Default for CsvTabs {
    fn default() -> Self {
        Self {
            next: 3,
            documents: BTreeMap::new(),
        }
    }
}

impl CsvTabs {
    fn file_count(&self) -> usize {
        self.documents
            .values()
            .filter(|(_, doc)| !doc.uart && doc.dashboard_snapshot.is_none())
            .count()
    }
    fn example(&mut self, defaults: Defaults) -> Result<usize, &'static str> {
        if let Some((&id, _)) = self.documents.iter().find(|(_, (_, doc))| doc.is_example) {
            return Ok(id);
        }
        let file = Import::sample();
        let data = file.parse().expect("valid built-in example");
        let id = self.insert("Optical · Demo.csv".into(), data)?;
        let (_, doc) = self.documents.get_mut(&id).expect("just inserted");
        defaults.apply(doc);
        doc.is_example = true;
        doc.import = Some((2, true));
        doc.original_file = Some(file);
        Ok(id)
    }

    fn insert(&mut self, label: String, data: Dataset) -> Result<usize, &'static str> {
        self.insert_document(label, Document::build(data))
    }
    fn insert_document(&mut self, label: String, doc: Document) -> Result<usize, &'static str> {
        if self.file_count() >= MAX_CSV_TABS {
            return Err("已达 8 个 CSV 标签上限，请先关闭一个标签");
        }
        let key = self.next;
        self.next = self.next.checked_add(1).ok_or("CSV 标签编号已耗尽")?;
        self.documents.insert(key, (label, doc));
        Ok(key)
    }

    fn close(&mut self, key: usize) -> Option<usize> {
        self.documents.remove(&key);
        self.documents
            .range(key..)
            .next()
            .or_else(|| self.documents.iter().next_back())
            .map(|(id, _)| *id)
    }
}

#[derive(Clone, Copy)]
struct Defaults {
    skip: u32,
    header: bool,
    stats: bool,
    linked: bool,
    window: u32,
}
impl Defaults {
    fn apply(self, doc: &mut Document) {
        doc.show_stats = self.stats;
        doc.linked = self.linked;
        doc.seconds = self.window.clamp(1, 3600);
    }
}
#[derive(Default, PartialEq, Eq, Copy, Clone)]
enum SourcePage {
    #[default]
    Choose,
    Csv,
    Protocol,
}
pub struct PlotWorkspace {
    dock: detached::Dock,
    csv: CsvTabs,
    indexed_queries: indexed::QueryBook,
    live: Option<Document>,
    uart: Option<hardware::Binding>,
    functions: BTreeMap<usize, functions::FunctionTab>,
    device_waves: BTreeMap<usize, hardware::DeviceWave>,
    defaults: Defaults,
    // The demo clock never calls a device or legacy parse_key_value path.
    origins: BTreeMap<usize, PathBuf>,
    accepted_csv: BTreeMap<PathBuf, csv_open::Accepted>,
    recent: Vec<PathBuf>,
    first_frame: Option<first_frame::Pending>,
    sources: Vec<Source>,
    parity_sources: Option<Vec<Source>>,
    clock: u64,
    playback: u64,
    pane: Pane,
}

#[derive(Default)]
struct IndexProgress {
    read: AtomicU64,
    total: AtomicU64,
}
impl IndexProgress {
    fn set(&self, read: u64, total: u64) {
        self.total.store(total, Ordering::Release);
        self.read.store(read, Ordering::Release);
    }
    fn percent(&self) -> Option<u64> {
        let total = self.total.load(Ordering::Acquire);
        (total > 0).then(|| {
            self.read
                .load(Ordering::Acquire)
                .saturating_mul(100)
                .min(total.saturating_mul(100))
                / total
        })
    }
}
struct Pane {
    detached: bool,
    navigate: Option<usize>,
    entry: SourcePage,
    last_document: Option<usize>,
    active: usize,
    file: Import,
    title: String,
    preview: Preview,
    preview_operation_failed: bool,
    suggested_skip: Option<usize>,
    pending: bool,
    segment: Option<CsvSegmentSelection>,
    segment_required: bool,
    indexed_required: bool,
    indexed_preview: Option<Arc<janus_services::indexed_csv::IndexedCsv>>,
    index_progress: Option<Arc<IndexProgress>>,
    csv_cancel: Option<Arc<AtomicBool>>,
    skip: Field,
    rate: Field,
    columns: Field,
    time: Field,
    offset: Field,
    editor: Option<Editor>,
    fixed_editor: Option<fixed::Draft>,
    drag: Option<ChartDrag>,
    chart_hover: Option<(usize, usize, usize, f32)>,
    zoom_wheel: Option<ZoomWheel>,
    zoom_target: Option<(usize, usize)>,
    error: Option<String>,
    draft_path: Option<PathBuf>,
    confirming_csv: bool,
    import_owner: Option<usize>,
    import_focus: gpui_kit::FocusHandle,
    snapshot_focus: gpui_kit::FocusHandle,
    source_target: usize,
    form_width: Rc<Cell<f32>>,
    sources_width: Rc<Cell<f32>>,
    handles: [gpui_kit::FocusHandle; 6],
}
impl Drop for Pane {
    fn drop(&mut self) {
        if let Some(cancel) = self.csv_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}
#[derive(PartialEq, Eq)]
pub(crate) struct FrozenDeviceProjection {
    tab: usize,
    binding: janus_services::StreamBinding,
    source_order: Vec<String>,
}

impl PlotWorkspace {
    /// Exact, unchanged frozen projections alone may skip a sample-triggered redraw.
    pub(crate) fn frozen_device_windows(
        &self,
    ) -> BTreeMap<gpui_kit::WindowId, FrozenDeviceProjection> {
        self.device_waves
            .iter()
            .filter_map(|(&tab, wave)| {
                let id = self.dock.handle(tab)?.window_id();
                let pane = &self.dock.panes.get(&id)?.pane;
                let (_, doc) = self.csv.documents.get(&tab)?;
                (pane.active == tab
                    && pane.entry != SourcePage::Csv
                    && pane.import_owner.is_none()
                    && pane.editor.is_none()
                    && pane.fixed_editor.is_none()
                    && doc.paused
                    && !doc.stale
                    && !doc.running
                    && !doc.data.x.is_empty())
                .then(|| {
                    (
                        id,
                        FrozenDeviceProjection {
                            tab,
                            binding: wave.binding,
                            source_order: doc.source_order.clone(),
                        },
                    )
                })
            })
            .collect()
    }

    fn options_fields(file: &Import, window: &mut Window, cx: &mut Cx<'_>) -> [Field; 4] {
        let field = |value: String, w: &mut Window, c: &mut Cx<'_>| {
            c.new(|cx| InputState::new(w, cx).default_value(value))
        };
        let skip = field(file.skip.clone(), window, cx);
        let rate = field(file.rate.clone(), window, cx);
        let time = field(
            file.time_column
                .map(|n| (n + 1).to_string())
                .unwrap_or_default(),
            window,
            cx,
        );

        let columns = field(file.columns.clone(), window, cx);
        let id = window.window_handle().window_id();
        for input in [&skip, &rate, &time, &columns] {
            cx.subscribe(input, move |app, input, evt: &InputEvent, cx| {
                pane::scope(app, id, cx, |app, cx| {
                    let w = &mut app.plot_workspace;
                    if matches!(evt, InputEvent::Change)
                        && [&w.pane.skip, &w.pane.rate, &w.pane.time, &w.pane.columns]
                            .into_iter()
                            .any(|field| field == &input)
                    {
                        w.invalidate();
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        [skip, rate, time, columns]
    }
    fn new_pane(window: &mut Window, cx: &mut Cx<'_>, mock: bool) -> Pane {
        let file = if mock {
            Import::sample()
        } else {
            Import::picked(String::new())
        };
        let field = |value: String, w: &mut Window, c: &mut Cx<'_>| {
            c.new(|cx| InputState::new(w, cx).default_value(value))
        };
        let [skip, rate, time, columns] = Self::options_fields(&file, window, cx);
        let id = window.window_handle().window_id();
        let offset = field("0".into(), window, cx);
        cx.subscribe(&offset, move |app, field, evt: &InputEvent, cx| {
            pane::scope(app, id, cx, |app, cx| {
                let w = &mut app.plot_workspace;
                if field == w.pane.offset
                    && let Some(edit) = w.pane.editor
                {
                    if matches!(evt, InputEvent::Change) {
                        let value = field.read(cx).value().to_string();
                        let Some(doc) = w.current_mut() else { return };
                        w.pane.error = Self::apply_offset(doc, edit.chart, edit.col, &value).err();
                        cx.notify();
                    }
                    if matches!(evt, InputEvent::PressEnter { .. }) && w.pane.error.is_none() {
                        w.pane.editor = None;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.observe_window_activation(window, |app, window, cx| {
            if !window.is_window_active() {
                pane::apply(app, window, cx, |app, _, cx| {
                    let p = &mut app.plot_workspace.pane;
                    let had_drag = p.drag.take().is_some();
                    let had_hover = p.chart_hover.take().is_some();
                    p.zoom_wheel = None;
                    if had_drag || had_hover {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Pane {
            detached: false,
            navigate: None,
            entry: SourcePage::Choose,
            last_document: None,
            active: 0,
            file,
            title: if mock {
                "Demo · Optical.csv".into()
            } else {
                String::new()
            },
            preview: Preview::default(),
            preview_operation_failed: false,
            suggested_skip: None,
            pending: false,
            segment: None,
            segment_required: false,
            indexed_required: false,
            indexed_preview: None,
            index_progress: None,
            csv_cancel: None,
            skip,
            rate,
            columns,
            time,
            offset,
            editor: None,
            fixed_editor: None,
            drag: None,
            chart_hover: None,
            zoom_wheel: None,
            zoom_target: None,
            error: None,
            draft_path: None,
            confirming_csv: false,
            import_owner: None,
            import_focus: cx.focus_handle(),
            snapshot_focus: cx.focus_handle(),
            source_target: 0,
            form_width: Rc::new(Cell::new(0.)),
            sources_width: Rc::new(Cell::new(0.)),
            handles: std::array::from_fn(|_| cx.focus_handle()),
        }
    }
    pub fn new(window: &mut Window, cx: &mut Cx<'_>, mock: bool) -> Self {
        Self {
            dock: detached::Dock::new(window),
            csv: CsvTabs::default(),
            indexed_queries: indexed::QueryBook::default(),
            live: None,
            uart: None,
            functions: BTreeMap::new(),
            device_waves: BTreeMap::new(),
            defaults: Defaults {
                skip: 0,
                header: true,
                stats: true,
                linked: true,
                window: 10,
            },
            origins: BTreeMap::new(),
            accepted_csv: BTreeMap::new(),
            recent: vec![],
            first_frame: None,
            sources: vec![],
            parity_sources: None,
            clock: 0,
            playback: 0,
            pane: Self::new_pane(window, cx, mock),
        }
    }
    pub(crate) fn smoke_documents(&mut self) -> Vec<usize> {
        if self.csv.documents.is_empty() {
            for name in ["optical-demo.csv", "repeat-demo.csv"] {
                let dataset = Import::sample().parse().expect("valid built-in smoke CSV");
                let key = self
                    .csv
                    .insert(name.into(), dataset)
                    .expect("room for two smoke tabs");
                if let Some((_, doc)) = self.csv.documents.get_mut(&key) {
                    doc.is_example = true;
                    doc.import = Some((2, true));
                    doc.original_file = Some(Import::sample());
                    self.defaults.apply(doc);
                }
            }
        }
        if self.live.is_none() {
            // Protocol smoke changes published binding revisions between layout passes.
            // Keep this independent plotting fixture on its stable synthetic source.
            let source = Source::demo();
            if let Some(field) = source.projection()
                && let Some(mut live) = Document::live_for(source.clone())
            {
                self.defaults.apply(&mut live);
                for i in 0..24 {
                    live.receive_frame(&source, live.generation, &field.sample(i))
                }
                self.live = Some(live);
            }
        }
        let mut ids: Vec<_> = self.csv.documents.keys().copied().collect();
        if self.live.is_some() {
            ids.push(LIVE_TAB);
        }
        ids
    }

    pub(crate) fn open_example(&mut self) {
        match self.csv.example(self.defaults) {
            Ok(id) => self.select_tab(id),
            Err(e) => {
                self.select_tab(0);
                self.pane.entry = SourcePage::Csv;
                self.pane.preview.error = Some(e.into());
            }
        }
    }

    fn toolbar_identity(&self, doc: &Document, en: bool) -> Option<String> {
        if doc.dashboard_snapshot.is_some() {
            return Some(self.tab_title(self.pane.active, en));
        }
        if let Some(tab) = self.functions.get(&self.pane.active) {
            return Some(tab.title(en));
        }
        if let Some(wave) = self.device_waves.get(&self.pane.active) {
            return Some(wave.caption.render(en));
        }
        if let Some((name, _)) = self.csv.documents.get(&self.pane.active) {
            return csv_display_name(name).map(str::to_owned);
        }
        if let Some(binding) = &self.uart {
            return Some(format!("{} · {}", binding.name, binding.port_label(en)));
        }
        doc.source.as_ref().map(|_| live_source_name(doc, en))
    }

    pub(crate) fn tab_status(&self, en: bool) -> String {
        let Some(doc) = self.current() else {
            if let Some(indexed) = self.pane.indexed_preview.as_ref() {
                let m = indexed.metadata();
                return if en {
                    format!(
                        "{} / {} rows / {} channels",
                        self.pane.title,
                        m.rows,
                        m.names.len()
                    )
                } else {
                    format!(
                        "{} / {} \u{884C} / {} \u{901A}\u{9053}",
                        self.pane.title,
                        m.rows,
                        m.names.len()
                    )
                };
            }
            if self.pane.entry == SourcePage::Csv
                && let Some((_, data)) = &self.pane.preview.ready
            {
                let mut summary = if en {
                    format!(
                        "{} · {} rows · {} columns",
                        self.pane.title,
                        data.x.len(),
                        data.names.len()
                    )
                } else {
                    format!(
                        "{} · {} 行 · {} 列",
                        self.pane.title,
                        data.x.len(),
                        data.names.len()
                    )
                };
                let missing = data.blank_cells + data.na_cells;
                if missing > 0 {
                    summary.push_str(&if en {
                        format!(" · {missing} missing cells")
                    } else {
                        format!(" · 缺失 {missing} 项")
                    });
                }
                return summary;
            }
            return source_title(self.pane.entry, en).into();
        };
        let title = if let Some(f) = self.functions.get(&self.pane.active) {
            f.description(en)
        } else if let Some(wave) = self.device_waves.get(&self.pane.active) {
            wave.caption.render(en)
        } else if doc.dashboard_snapshot.is_some() {
            self.tab_title(self.pane.active, en)
        } else if let Some((name, _)) = self.csv.documents.get(&self.pane.active) {
            name.clone()
        } else if let Some(u) = &self.uart {
            let latest = doc
                .data
                .values
                .first()
                .and_then(|values| values.last().copied().flatten())
                .map(concise);
            let mut title = format!(
                "{} · {} · {}",
                u.port_label(en),
                u.protocol_label(en),
                u.name
            );
            title.push_str(&u.sample_counts(doc, en));
            if let Some(value) = latest {
                title.push_str(&format!(
                    " · {} {value}",
                    if en { "Latest" } else { "最新" }
                ));
            }
            title
        } else {
            live_source_name(doc, en)
        };
        document_status(&title, doc, en)
    }
    pub fn active_tab(&self) -> usize {
        self.pane.active
    }
    pub fn tabs(&self, en: bool) -> Vec<(u64, String)> {
        let mut items = self.all_tabs(en);
        items.retain(|(id, _)| !self.dock.away(*id as usize));
        items
    }
    // Only the implicit live slot can be recycled without allocating a new tab ID.
    pub(crate) fn search_live_stamp(&self, tab: u64) -> Option<(u64, u64, u64, u64, String)> {
        if tab != LIVE_TAB as u64 {
            return None;
        }
        let doc = self.live.as_ref()?;
        if let Some(source) = &doc.source {
            return Some((
                source.session,
                source.epoch,
                source.revision,
                source.binding,
                source.channel.clone(),
            ));
        }
        let uart = self.uart.as_ref()?;
        Some(uart.search_identity())
    }

    pub(crate) fn search_path(&self, tab: u64) -> Option<&std::path::Path> {
        self.origins.get(&(tab as usize)).map(PathBuf::as_path)
    }
    pub(crate) fn all_tabs(&self, en: bool) -> Vec<(u64, String)> {
        let mut items: Vec<_> = self
            .csv
            .documents
            .keys()
            .map(|&id| (id as u64, self.tab_title(id, en)))
            .collect();
        if self.live.is_some() {
            items.push((LIVE_TAB as u64, self.tab_title(LIVE_TAB, en)));
        }
        items.extend(
            self.functions
                .iter()
                .map(|(&id, f)| (id as u64, f.title(en))),
        );
        items
    }
    fn tab_title(&self, tab: usize, en: bool) -> String {
        if tab == 0 {
            return if en {
                "Plot sources"
            } else {
                "绘图数据源"
            }
            .into();
        }
        if let Some(wave) = self.device_waves.get(&tab) {
            return wave.caption.render(en);
        }
        if let Some((title, doc)) = self.csv.documents.get(&tab) {
            if doc.dashboard_snapshot.is_some() {
                let kind = if en {
                    "Dashboard snapshot"
                } else {
                    "仪表盘快照"
                };
                return format!("{kind} · {tab} · {title}");
            }
            return title.clone();
        }
        if let Some(f) = self.functions.get(&tab) {
            return f.title(en);
        }
        if tab == LIVE_TAB {
            if let Some(uart) = &self.uart {
                return format!("{} · {}", uart.port_label(en), uart.name);
            }
            if let Some(doc) = &self.live {
                return stream_tab(doc, en).1;
            }
        }
        if en { "Plot" } else { "绘图" }.into()
    }
    pub fn select_tab(&mut self, index: usize) {
        self.pane.drag = None;
        self.pane.chart_hover = None;
        self.pane.zoom_wheel = None;
        self.pane.zoom_target = None;
        if self.pane.detached {
            if index == self.pane.active {
                self.dismiss_import();
                self.pane.entry = SourcePage::Choose;
            } else if index != 0 || self.pane.active != 0 {
                self.pane.navigate = Some(index);
            }
            return;
        }
        if self.dock.away(index) {
            return;
        }
        if index == 0
            || index == LIVE_TAB && self.live.is_some()
            || self.functions.contains_key(&index)
            || self.csv.documents.contains_key(&index)
        {
            self.dismiss_import();
            if index != 0 {
                if self.pane.pending {
                    self.invalidate();
                }
                self.pane.last_document = Some(index);
            }
            if let Some(doc) = self.current_mut() {
                for chart in doc.charts.iter_mut().chain(doc.draft.iter_mut()) {
                    chart.channel_draft = None;
                }
            }
            self.pane.fixed_editor = None;
            self.pane.active = index;
            self.pane.drag = None;
            self.pane.editor = None;
            self.pane.error = None;
        }
    }
    pub fn close_tab(&mut self, index: usize) {
        if self.dock.away(index) {
            return;
        }
        self.dock.cancel_pending(index);
        if let Some(f) = self.functions.get(&index) {
            if f.doc.saving {
                return;
            }
            self.functions.remove(&index);
            let next = self
                .functions
                .keys()
                .next_back()
                .copied()
                .or(self.live.as_ref().map(|_| LIVE_TAB))
                .or_else(|| self.csv.documents.keys().next_back().copied());
            if self.pane.last_document == Some(index) {
                self.pane.last_document = next;
            }
            if self.pane.active == index {
                self.select_tab(next.unwrap_or_default());
            }
            return;
        }
        let saving = if index == LIVE_TAB {
            self.live.as_ref().is_some_and(|d| d.saving)
        } else {
            self.csv
                .documents
                .get(&index)
                .is_some_and(|(_, d)| d.saving)
        };
        if saving {
            return;
        }
        let same = self.pane.active == index;
        let next = if index == LIVE_TAB {
            self.dock.pin_live_source = false;
            if let Some(u) = &mut self.uart {
                u.closed = true;
            }
            self.live = None;
            self.csv.documents.keys().next_back().copied()
        } else if self.csv.documents.contains_key(&index) {
            self.indexed_queries.cleanup(index);
            self.origins.remove(&index);
            self.device_waves.remove(&index);
            self.csv.close(index)
        } else {
            return;
        };
        if self.pane.last_document == Some(index) {
            self.pane.last_document = next.or(self.live.as_ref().map(|_| LIVE_TAB));
        }
        if same {
            self.select_tab(next.or(self.live.as_ref().map(|_| LIVE_TAB)).unwrap_or(0));
        }
    }
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn mcp_candidates(
        &self,
        service: &janus_services::AppService,
    ) -> Vec<(crate::mcp_live::Target, String)> {
        self.device_waves
            .iter()
            .filter_map(|(&tab, wave)| {
                let binding = wave.binding;
                let target = crate::mcp_live::Target {
                    tab,
                    binding,
                    key: service.session_key(binding.device_id)?,
                };
                let (_, doc) = self.csv.documents.get(&tab)?;
                if mcp_view::current_binding(service, target)
                    && mcp_view::summary(doc, target).is_some()
                {
                    let en = service.settings().language() == janus_services::Language::English;
                    Some((target, wave.caption.render(en)))
                } else {
                    None
                }
            })
            .collect()
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn mcp_traces(
        &self,
        selected: Option<crate::mcp_live::Target>,
    ) -> Vec<(crate::mcp_live::Trace, String)> {
        selected
            .and_then(|target| self.csv.documents.get(&target.tab))
            .map(|(_, doc)| mcp_view::trace_choices(doc).collect())
            .unwrap_or_default()
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn mcp_view<'a>(
        &'a mut self,
        service: &'a janus_services::AppService,
    ) -> impl crate::mcp_live::View + 'a {
        mcp_view::PlotView {
            waves: &self.device_waves,
            documents: &mut self.csv.documents,
            service,
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn private_mcp_fixture_view(
        target: crate::mcp_live::Target,
    ) -> impl crate::mcp_live::View {
        mcp_view::private_fixture_view(target).0
    }

    #[cfg(all(test, windows, feature = "mcp-local-dev"))]
    pub(crate) fn private_mcp_fixture_with_trace(
        target: crate::mcp_live::Target,
    ) -> (impl crate::mcp_live::View, crate::mcp_live::Trace) {
        mcp_view::private_fixture_view(target)
    }

    pub(crate) fn smoke_plot_state(&self, tab: usize) -> (bool, bool, bool) {
        let doc = self.document(tab).expect("smoke document");
        (
            doc.charts.iter().any(|chart| chart.lines.is_empty()),
            doc.linked,
            doc.paused,
        )
    }
    pub(crate) fn smoke_zoom_state(&self, tab: usize) -> ((i64, i64), (i64, i64), usize) {
        let doc = self.document(tab).expect("smoke document");
        (
            doc.extent(),
            doc.charts[0].range,
            doc.charts[0].history.len(),
        )
    }
    pub(crate) fn smoke_set_analysis(&mut self, tab: usize, enabled: bool) {
        let (_, doc) = self.csv.documents.get_mut(&tab).expect("smoke CSV");
        doc.charts[0].tools = enabled;
    }
    pub(crate) fn smoke_offset_value(&self, tab: usize) -> i64 {
        let doc = self.document(tab).expect("smoke document");
        doc.ordered_lines(&doc.charts[0])[0].delta
    }
    fn current(&self) -> Option<&Document> {
        self.document(self.pane.active)
    }
    fn document(&self, tab: usize) -> Option<&Document> {
        if tab == LIVE_TAB {
            self.live.as_ref()
        } else if let Some(function) = self.functions.get(&tab) {
            Some(&function.doc)
        } else {
            self.csv.documents.get(&tab).map(|(_, doc)| doc)
        }
    }
    fn current_mut(&mut self) -> Option<&mut Document> {
        if self.pane.active == LIVE_TAB {
            self.live.as_mut()
        } else if let Some(tab) = self.functions.get_mut(&self.pane.active) {
            Some(&mut tab.doc)
        } else {
            self.csv
                .documents
                .get_mut(&self.pane.active)
                .map(|(_, doc)| doc)
        }
    }
    fn invalidate(&mut self) {
        if let Some(cancel) = self.pane.csv_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.pane.preview.invalidate();
        self.pane.preview_operation_failed = false;
        self.pane.indexed_preview = None;
        self.pane.index_progress = None;
        self.pane.suggested_skip = None;
        self.pane.pending = false;
    }
    fn options(&self, cx: &Cx<'_>) -> Result<Import, String> {
        let mut file = self.pane.file.clone();
        file.columns = self.pane.columns.read(cx).value().to_string();
        file.skip = self.pane.skip.read(cx).value().to_string();
        file.rate = self.pane.rate.read(cx).value().to_string();
        let text = self.pane.time.read(cx).value().to_string();
        file.time_column = if text.trim().is_empty() {
            None
        } else {
            Some(
                text.trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .ok_or(if file.numeric_x {
                        "数字 X 列从 1 开始"
                    } else {
                        "时间列从 1 开始，留空自动识别"
                    })?,
            )
        };
        Ok(file)
    }
    pub fn set_new_document_defaults(
        &mut self,
        skip: u32,
        header: bool,
        stats: bool,
        linked: bool,
        window: u32,
    ) {
        self.defaults = Defaults {
            skip,
            header,
            stats,
            linked,
            window,
        };
    }
    pub fn recent_paths(&self) -> Vec<PathBuf> {
        self.recent.clone()
    }
    // Re-open a fresh draft using the bytes and parser settings captured at commit.
    // A file changed or deleted since import must not silently change the old document.
    fn edit_draft(&mut self, control: usize, window: &mut Window, cx: &mut Cx<'_>) {
        let Some((title, doc)) = self.csv.documents.get(&self.pane.active) else {
            return;
        };
        let Some(file) = doc.original_file.clone() else {
            return;
        };
        self.pane.title = title.clone();
        self.pane.segment = doc.segment.clone();
        self.pane.segment_required = doc.segment.is_some();
        self.pane.indexed_required = doc.is_indexed();
        self.pane.draft_path = self.origins.get(&self.pane.active).cloned();
        self.pane.file = file;
        self.invalidate();
        self.pane.import_owner = Some(self.pane.active);
        window.focus(&self.pane.import_focus, cx);
        [
            self.pane.skip,
            self.pane.rate,
            self.pane.time,
            self.pane.columns,
        ] = Self::options_fields(&self.pane.file, window, cx);

        if control < 2 {
            let target = if control == 1 {
                &self.pane.skip
            } else if self.pane.file.time_column.is_some() {
                &self.pane.time
            } else {
                &self.pane.rate
            };
            target.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        }
    }
    pub fn reopen(&mut self, path: PathBuf, window: &Window, cx: &mut Cx<'_>) {
        self.dismiss_import();
        if let Some(id) = self.open_csv_tab(&path) {
            self.pane.entry = SourcePage::Choose;
            self.navigate_to(id);
            return;
        }
        self.pane.confirming_csv = true;
        self.pane.file = csv_open::picked_for_workspace();
        self.pane.title.clear();
        self.pane.draft_path = None;
        self.pane.segment = None;
        self.pane.segment_required = false;
        self.pane.indexed_required = false;
        self.pane.entry = SourcePage::Csv;
        self.load(Some(path), true, window, cx)
    }
    pub(crate) fn show_sources(&mut self) {
        if self.pane.pending {
            self.invalidate();
        }
        self.first_frame = None;
        self.pane.entry = SourcePage::Choose;
        self.navigate_to(0);
    }

    fn navigate_to(&mut self, id: usize) {
        if !self.pane.detached && self.dock.away(id) {
            self.pane.navigate = Some(id);
        } else {
            self.select_tab(id);
        }
    }

    pub(crate) fn choose_csv(&mut self, en: bool, window: &Window, cx: &mut Cx<'_>) {
        if self.pane.pending {
            return;
        }
        let token = self.pane.preview.revision;
        let anchor = (self.pane.active, self.pane.entry);
        #[cfg(windows)]
        let picker = {
            let receiver = pick(window, Filter::Csv { en });
            async move {
                receiver
                    .await
                    .map_err(|_| ())?
                    .map(|paths| paths.and_then(|paths| paths.into_iter().next()))
                    .map_err(|_| ())
            }
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let all = if en { "All files" } else { "所有文件" };
        #[cfg(target_os = "linux")]
        let picker = async move { csv_picker_linux::pick(all).await.map_err(|_| ()) };
        #[cfg(target_os = "macos")]
        let picker = csv_picker_macos::pick(window, all);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let picker = {
            let _ = en;
            let receiver = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            });
            async move {
                receiver
                    .await
                    .map_err(|_| ())?
                    .map(|paths| paths.and_then(|paths| paths.into_iter().next()))
                    .map_err(|_| ())
            }
        };
        self.pane.pending = true;
        cx.spawn_in(window, async move |this, cx| {
            let selection = picker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                pane::apply(app, window, cx, |app, window, cx| {
                    let w = &mut app.plot_workspace;
                    if w.pane.preview.revision != token {
                        return;
                    }
                    w.pane.pending = false;
                    if (!w.pane.detached && app.route != crate::Route::Plot)
                        || (w.pane.active, w.pane.entry) != anchor
                    {
                        return;
                    }
                    match selection {
                        Ok(Some(path)) => w.reopen(path, window, cx),
                        Ok(None) => {}
                        Err(()) => {
                            if !w.pane.detached {
                                w.select_tab(0);
                            }
                            w.pane.entry = SourcePage::Csv;
                            w.invalidate();
                            let issue: CsvIssue = "无法打开文件选择器".into();
                            defer_csv_failure(cx, window.window_handle(), issue.clone());
                            w.pane.preview.error = Some(issue);
                            w.pane.preview_operation_failed = true;
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn open_csv_tab(&self, path: &std::path::Path) -> Option<usize> {
        self.origins.iter().find_map(|(&id, present)| {
            (present == path && self.csv.documents.contains_key(&id)).then_some(id)
        })
    }
    fn confirm_csv_preview(&mut self, window: &Window, cx: &mut Cx<'_>) {
        let Some(source) = self.pane.indexed_preview.clone() else {
            if let Err(error) = self.commit_csv_preview() {
                defer_csv_failure(cx, window.window_handle(), error.clone());
                self.pane.preview_operation_failed = matches!(&error, CsvIssue::Message(_));
                self.pane.preview.error = Some(error)
            };
            return;
        };
        if self.pane.pending {
            return;
        }
        let token = self.pane.preview.revision;
        let cancel = Arc::new(AtomicBool::new(false));
        self.pane.csv_cancel = Some(cancel.clone());
        self.pane.pending = true;
        let check = cancel.clone();
        let verify = source.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { verify.verify_current(&check) })
                .await;
            let _ = this.update_in(cx, move |app, window, cx| {
                pane::apply(app, window, cx, |app, window, cx| {
                    let w = &mut app.plot_workspace;
                    if cancel.load(Ordering::Acquire)
                        || w.pane.preview.revision != token
                        || !w
                            .pane
                            .indexed_preview
                            .as_ref()
                            .is_some_and(|a| Arc::ptr_eq(a, &source))
                    {
                        return;
                    }
                    w.pane.pending = false;
                    w.pane.csv_cancel = None;
                    match result {
                        Ok(()) => {
                            if let Err(e) = w.commit_csv_preview() {
                                defer_csv_failure(cx, window.window_handle(), e.clone());
                                w.pane.preview_operation_failed =
                                    matches!(&e, CsvIssue::Message(_));
                                w.pane.preview.error = Some(e)
                            }
                        }
                        Err(error) => {
                            w.pane.indexed_preview = None;
                            let issue = CsvIssue::Message(error);
                            defer_csv_failure(cx, window.window_handle(), issue.clone());
                            w.pane.preview.error = Some(issue);
                            w.pane.preview_operation_failed = true;
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }
    fn commit_csv_preview(&mut self) -> Result<usize, CsvIssue> {
        if self.pane.segment_required && self.pane.segment.is_none() {
            return Err("选择有效分段后才能打开 CSV".into());
        }
        let existing = self.pane.import_owner.or_else(|| {
            self.pane
                .draft_path
                .as_deref()
                .and_then(|path| self.open_csv_tab(path))
        });
        if existing.is_none() && self.csv.file_count() >= MAX_CSV_TABS {
            return Err("已达 8 个 CSV 标签上限，请先关闭一个标签".into());
        }
        if existing
            .and_then(|id| self.csv.documents.get(&id))
            .is_some_and(|(_, doc)| doc.saving)
        {
            return Err("原图正在导出，请稍后再应用".into());
        }
        let linked = existing
            .and_then(|id| self.csv.documents.get(&id))
            .map(|(_, doc)| doc.linked)
            .unwrap_or(self.defaults.linked);
        let indexed = self.pane.indexed_preview.take();
        let data = if indexed.is_none() {
            Some(self.pane.preview.take().ok_or("请先预览 CSV")?)
        } else {
            None
        };
        let preserve_data = data.as_ref();
        let preserved_charts = preserve_data.and_then(|data| existing
            .and_then(|id| self.csv.documents.get(&id))
            .filter(|(_, doc)| {
                self.pane.segment.is_some()
                    && doc.segment.is_some()
                    && doc.names() == data.names
                    && (doc.axis() == &data.axis || matches!((doc.axis(), &data.axis), (Axis::Time { unix: a, .. }, Axis::Time { unix: b, .. }) if a == b))
                    && !doc.charts.is_empty()
            })
            .map(|(_, doc)| {
                doc.charts
                    .iter()
                    .cloned()
                    .map(|mut chart| {
                        chart.range = data.extent();
                        let span = data.x.first().zip(data.x.last()).map_or(0, |(&a, &b)| i128::from(b) - i128::from(a));
                        let quantum = match data.axis { Axis::Time { quantum, .. } => quantum.max(1), _ => 1 };
                        for line in &mut chart.lines {
                            line.set_delta(stepped_offset(line.delta / quantum * quantum, data.axis.step(), quantum, span, 0));
                        }
                        chart.history.clear();
                        chart.redo.clear();
                        chart.selection = None;
                        chart.cursor = None;
                        chart.channel_draft = None;
                        chart.replacement = None;
                        chart.error = None;
                        chart
                    })
                    .collect::<Vec<_>>()
            }));
        let prepared = match (indexed, data) {
            (Some(source), None) => Document::build_indexed(source),
            (None, Some(data)) => Document::build(data),
            _ => return Err("CSV preview is unavailable".into()),
        };
        let id = match existing {
            Some(id) => {
                self.indexed_queries.cleanup(id);
                self.csv
                    .documents
                    .insert(id, (self.pane.title.clone(), prepared));
                id
            }
            None => self
                .csv
                .insert_document(self.pane.title.clone(), prepared)?,
        };
        if let Some((_, doc)) = self.csv.documents.get_mut(&id) {
            self.defaults.apply(doc);
            doc.linked = linked;
            if self.pane.draft_path.is_some() {
                doc.charts = preserved_charts.unwrap_or_else(|| csv_open::charts(doc.metadata()));
            }
            doc.is_example = self.pane.draft_path.is_none()
                && self.pane.file.header
                && self.pane.file.skip == "2"
                && self.pane.file.time_column.is_none();
            doc.original_file = Some(self.pane.file.clone());
            doc.segment = self.pane.segment.clone();
            doc.import = Some((
                self.pane.file.skip.trim().parse().unwrap_or(0),
                self.pane.file.header,
            ));
        }
        if let Some(path) = self.pane.draft_path.clone() {
            self.origins.insert(id, path.clone());
            self.recent.retain(|p| p != &path);
            self.recent.insert(0, path.clone());
            self.recent.truncate(MAX_CSV_TABS);
            if self.pane.segment.is_some() || self.pane.indexed_required {
                self.accepted_csv.remove(&path);
            } else if let Some(path) = self.origins.get(&id) {
                self.accepted_csv
                    .insert(path.clone(), csv_open::Accepted::new(&mut self.pane.file));
                self.accepted_csv
                    .retain(|path, _| self.recent.contains(path));
            }
        }
        self.pane.confirming_csv = false;
        self.pane.entry = SourcePage::Choose;
        self.select_tab(id);
        Ok(id)
    }
    pub(crate) fn smoke_csv_result(&mut self) -> Result<Option<[usize; 4]>, String> {
        if self.pane.pending {
            return Ok(None);
        }
        if let Some(issue) = &self.pane.preview.error {
            return Err(csv_status(issue, true));
        }
        if self.pane.confirming_csv
            && (self.pane.preview.ready.is_some() || self.pane.indexed_preview.is_some())
        {
            self.commit_csv_preview()
                .map_err(|issue| csv_status(&issue, true))?;
        }
        let (_, doc) = self
            .csv
            .documents
            .get(&self.pane.active)
            .ok_or("CSV tab did not open")?;
        if self.csv.documents.len() == 1
            && let Ok(expected) = std::env::var("JANUS_SMOKE_CSV_LINES")
        {
            let actual = doc
                .charts
                .iter()
                .map(|chart| {
                    chart
                        .lines
                        .iter()
                        .map(|line| doc.names()[line.col].as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .collect::<Vec<_>>()
                .join(";");
            if actual != expected {
                return Err("CSV chart grouping mismatch".into());
            }
        }
        Ok(Some([
            self.pane.active,
            self.csv.documents.len(),
            doc.sample_count(),
            doc.names().len(),
        ]))
    }
    fn preview(&mut self, window: &Window, cx: &mut Cx<'_>) {
        self.load(None, false, window, cx)
    }
    fn load(&mut self, recent: Option<PathBuf>, apply: bool, window: &Window, cx: &mut Cx<'_>) {
        self.invalidate();
        let token = self.pane.preview.revision;
        let owner = self.pane.import_owner;
        let mut request = match if recent.is_some() {
            let mut picked = csv_open::picked_for_workspace();
            picked.header = self.defaults.header;
            picked.skip = self.defaults.skip.to_string();
            Ok(picked)
        } else {
            self.options(cx)
        } {
            Ok(value) => value,
            Err(e) => {
                self.pane.preview.error = Some(CsvIssue::Message(e));
                return;
            }
        };
        let previous = self.pane.segment.clone();
        let segment_required = self.pane.segment_required;
        let indexed_required = self.pane.indexed_required;
        let reload_path = if (apply || segment_required || indexed_required || previous.is_some())
            && recent.is_none()
        {
            self.pane.draft_path.clone()
        } else {
            None
        };
        self.pane.pending = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.pane.csv_cancel = Some(cancel.clone());
        let progress = Arc::new(IndexProgress::default());
        self.pane.index_progress = Some(progress.clone());
        let progress_updates = progress.clone();
        let progress_cancel = cancel.clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if progress_cancel.load(Ordering::Acquire) {
                    break;
                }
                let result = this.update_in(cx, |app, window, cx| {
                    pane::apply(app, window, cx, |app, _, cx| {
                        let p = &app.plot_workspace.pane;
                        if p.pending && p.preview.revision == token {
                            if progress_updates.percent().is_some() {
                                cx.notify();
                            }
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false)
                });
                if !matches!(result, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        let accepted_files = recent.as_ref().map(|_| self.accepted_csv.clone());
        cx.spawn_in(window, async move |this, cx| {
            let task = cx.background_spawn(async move {
                use csv_open::PlotInput;
                let report = |read, total| progress.set(read, total);
                let (loaded, result, accepted, segment, segmented, indexed) = if let Some(path) =
                    recent
                {
                    janus_services::indexed_csv::IndexedCsv::validate_local_path(&path)?;
                    let loaded = janus_services::read_plot_csv_content(&path);
                    let (path, loaded) = csv_open::resolve_initial_path(path, loaded, |path| {
                        std::fs::canonicalize(path).ok()
                    })?;
                    match loaded {
                        Ok(raw) => {
                            request.raw = raw;
                            let accepted = accepted_files
                                .as_ref()
                                .and_then(|files| files.get(&path))
                                .is_some_and(|entry| entry.restore(&mut request));
                            let result = csv_open::parse_small_or_index(
                                &mut request,
                                &path,
                                !accepted,
                                &cancel,
                                report,
                            );
                            let large = result
                                .as_ref()
                                .is_ok_and(|input| matches!(input, PlotInput::Indexed(_)))
                                || progress.percent().is_some();
                            (
                                Some(path),
                                (result, None),
                                accepted && !large,
                                None,
                                false,
                                large,
                            )
                        }
                        Err(error) if csv_open::is_large_read_error(&error) => {
                            let result =
                                csv_open::load_indexed(&mut request, &path, true, &cancel, report)
                                    .map(PlotInput::Indexed);
                            (Some(path), (result, None), false, None, false, true)
                        }
                        Err(error) => return Err(error),
                    }
                } else if let Some(path) = reload_path {
                    janus_services::indexed_csv::IndexedCsv::validate_local_path(&path)?;
                    if segment_required || previous.is_some() {
                        let (result, segment) =
                            csv_open::load_segment(&mut request, &path, previous, &cancel);
                        (
                            None,
                            (result.map(PlotInput::Memory), None),
                            false,
                            segment,
                            true,
                            false,
                        )
                    } else if indexed_required {
                        let result =
                            csv_open::load_indexed(&mut request, &path, false, &cancel, report)
                                .map(PlotInput::Indexed);
                        (None, (result, None), false, None, false, true)
                    } else {
                        match janus_services::read_plot_csv_content(&path) {
                            Ok(raw) => {
                                request.raw = raw;
                                let result = csv_open::parse_small_or_index(
                                    &mut request,
                                    &path,
                                    false,
                                    &cancel,
                                    report,
                                );
                                let large = result
                                    .as_ref()
                                    .is_ok_and(|input| matches!(input, PlotInput::Indexed(_)))
                                    || progress.percent().is_some();
                                (None, (result, None), false, None, false, large)
                            }
                            Err(error) if csv_open::is_large_read_error(&error) => {
                                let result = csv_open::load_indexed(
                                    &mut request,
                                    &path,
                                    false,
                                    &cancel,
                                    report,
                                )
                                .map(PlotInput::Indexed);
                                (None, (result, None), false, None, false, true)
                            }
                            Err(error) => return Err(error),
                        }
                    }
                } else {
                    let (parsed, suggested) = parse_preview(&request);
                    (
                        None,
                        (parsed.map(PlotInput::Memory), suggested),
                        false,
                        previous,
                        segment_required,
                        false,
                    )
                };
                Ok::<_, String>((
                    request, loaded, result, accepted, segment, segmented, indexed,
                ))
            });
            let result = task.await;
            let _ = this.update_in(cx, move |app, window, cx| {
                pane::apply(app, window, cx, |app, window, cx| {
                    let w = &mut app.plot_workspace;
                    if w.pane.preview.revision != token {
                        return;
                    }
                    let current = match owner {
                        Some(id) => {
                            w.pane.import_owner == Some(id)
                                && w.pane.active == id
                                && w.csv.documents.contains_key(&id)
                                && w.origins.get(&id) == w.pane.draft_path.as_ref()
                        }
                        None => w.pane.import_owner.is_none() && w.pane.entry == SourcePage::Csv,
                    };
                    if (!w.pane.detached && app.route != crate::Route::Plot) || !current {
                        w.invalidate();
                        return;
                    }
                    w.pane.pending = false;
                    w.pane.csv_cancel = None;
                    match result {
                        Ok((
                            file,
                            title,
                            (parsed, suggested_skip),
                            accepted,
                            segment,
                            segmented,
                            indexed,
                        )) => {
                            let initial_read = title.is_some();
                            if let Some(id) = title.as_deref().and_then(|path| w.open_csv_tab(path))
                            {
                                w.dismiss_import();
                                w.pane.entry = SourcePage::Choose;
                                w.navigate_to(id);
                                cx.notify();
                                return;
                            }
                            w.pane.suggested_skip = suggested_skip;
                            w.pane.file = file;
                            w.pane.segment_required = segmented || segment.is_some();
                            w.pane.indexed_required = indexed;
                            w.pane.index_progress = None;
                            w.pane.segment = segment;
                            if let Some(title) = title {
                                // Replace the draft fields together without emitting Change events that
                                // would invalidate the newly calculated preview.
                                [w.pane.skip, w.pane.rate, w.pane.time, w.pane.columns] =
                                    Self::options_fields(&w.pane.file, window, cx);
                                w.pane.title = title
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned();
                                w.pane.draft_path = Some(title);
                            }
                            match parsed {
                                Ok(csv_open::PlotInput::Indexed(source)) => {
                                    w.pane.preview.error = None;
                                    w.pane.indexed_preview = Some(source);
                                }
                                Ok(csv_open::PlotInput::Memory(data)) => {
                                    w.pane.preview.resolve(token, Ok(data))
                                }
                                Err(error) => {
                                    if matches!(&error, CsvIssue::Message(_)) {
                                        w.pane.preview_operation_failed = true;
                                        defer_csv_failure(
                                            cx,
                                            window.window_handle(),
                                            error.clone(),
                                        );
                                    }
                                    w.pane.preview.resolve(token, Err(error));
                                }
                            }
                            if apply
                                && (!w.pane.confirming_csv || accepted)
                                && (w.pane.preview.ready.is_some()
                                    || w.pane.indexed_preview.is_some())
                                && let Err(error) = w.commit_csv_preview()
                            {
                                defer_csv_failure(cx, window.window_handle(), error.clone());
                                w.pane.preview_operation_failed =
                                    matches!(&error, CsvIssue::Message(_));
                                w.pane.preview.error = Some(error);
                            }
                            if initial_read && w.pane.confirming_csv {
                                window.focus(&w.pane.import_focus, cx);
                            }
                        }
                        Err(err) => {
                            let issue = CsvIssue::Message(err);
                            defer_csv_failure(cx, window.window_handle(), issue.clone());
                            w.pane.preview_operation_failed = true;
                            w.pane.preview.resolve(token, Err(issue));
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn save(&mut self, task: Export, origin: AnyWindowHandle, cx: &mut Cx<'_>) {
        let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
            return;
        };
        let tab = self.pane.active;
        let (name, ext) = match &task {
            Export::Csv(_) | Export::IndexedCsv(_) => ("selection.csv", "csv"),
            Export::Png(_) => ("plot.png", "png"),
        };
        let Some(doc) = self.current_mut() else {
            return;
        };
        if doc.saving {
            return;
        }
        doc.saving = true;
        let source = doc.indexed_source().cloned();
        let worker_source = source.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        doc.indexed_save_cancel = matches!(&task, Export::IndexedCsv(_)).then(|| cancel.clone());
        doc.notice = Some("等待选择保存位置…".into());
        let picker = cx.prompt_for_new_path(&dir, Some(name));
        cx.spawn(async move |this, cx| {
            let outcome = match picker.await {
                Ok(Ok(Some(path))) => {
                    cx.background_spawn(async move {
                        let len = match task {
                            Export::IndexedCsv(request) => request.write(&path, &cancel)?.bytes,
                            task => {
                                let bytes = match task {
                                    Export::Csv(text) => text.into_bytes(),
                                    Export::Png(frame) => {
                                        let bytes = frame.encode()?;
                                        if let Some(source) = &worker_source {
                                            source.verify_current(&cancel)?;
                                        }
                                        bytes
                                    }
                                    Export::IndexedCsv(_) => unreachable!(),
                                };
                                janus_services::write_plot_export(&path, &bytes, ext)?;
                                bytes.len() as u64
                            }
                        };
                        Ok::<_, String>(format!(
                            "已保存 {} · {} 字节",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            len
                        ))
                    })
                    .await
                }
                Ok(Ok(None)) => Err("已取消导出".into()),
                _ => Err("无法打开保存对话框".into()),
            };
            let _ = this.update(cx, |app, cx| {
                let w = &mut app.plot_workspace;
                let doc = if tab == LIVE_TAB {
                    w.live.as_mut()
                } else if let Some(f) = w.functions.get_mut(&tab) {
                    Some(&mut f.doc)
                } else {
                    w.csv.documents.get_mut(&tab).map(|(_, doc)| doc)
                };
                if let Some(doc) = doc.filter(|d| {
                    d.saving
                        && match (&source, d.indexed_source()) {
                            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                            (None, None) => true,
                            _ => false,
                        }
                }) {
                    doc.saving = false;
                    doc.indexed_save_cancel = None;
                    match outcome {
                        Ok(message) => doc.notice = Some(message),
                        Err(message)
                            if matches!(
                                message.as_str(),
                                "已取消保存" | "CSV operation canceled."
                            ) =>
                        {
                            doc.notice = Some(message)
                        }
                        Err(message) => {
                            doc.notice = None;
                            notify_plot_failure(
                                app,
                                crate::operation_notice::NoticeScope::Window(origin),
                                message,
                            );
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn play(&mut self, cx: &mut Cx<'_>) {
        let id = self.pane.active;
        let Some((_, doc)) = self.csv.documents.get_mut(&id) else {
            return;
        };
        self.playback = self.playback.wrapping_add(1);
        let generation = self.playback;
        doc.playback_generation = generation;
        if doc.running {
            doc.running = false;
            return;
        }
        let Some(rate) = doc.time_base() else { return };
        let (a, b) = doc.extent();
        if doc.elapsed >= (b - a) as f64 / rate {
            doc.elapsed = 0.;
        }
        doc.running = true;
        doc.tick(0.);
        cx.spawn(async move |this, cx| {
            let mut last = std::time::Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let now = std::time::Instant::now();
                let keep = this.update(cx, |app, cx| {
                    let w = &mut app.plot_workspace;
                    let Some((_, doc)) = w.csv.documents.get_mut(&id) else {
                        return false;
                    };
                    if !doc.running || doc.playback_generation != generation {
                        return false;
                    }
                    doc.tick((now - last).as_secs_f64());
                    if w.pane.active == id || w.dock.away(id) {
                        cx.notify();
                    }
                    doc.running
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
                last = now;
            }
        })
        .detach();
    }
    pub fn sync_sources(&mut self, sources: Vec<janus_services::LiveSource>) {
        if let Some(overrides) = &self.parity_sources {
            self.sources.clone_from(overrides);
            return;
        }
        self.sources = sources
            .into_iter()
            .map(|src| Source {
                endpoint: src.endpoint,
                route: src.route,
                channel: src.channel,
                session: src.session.session_id,
                epoch: src.session.epoch,
                binding: src.binding_id,
                revision: src.revision,
            })
            .collect();
        if self
            .first_frame
            .as_ref()
            .is_some_and(|p| !p.source.uniquely_published_by(&self.sources))
        {
            self.first_frame = None;
        }
        if self
            .live
            .as_mut()
            .is_some_and(|live| live.retire_if_changed(&self.sources))
        {
            self.clock += 1;
        }
    }
    fn start_live(&mut self, source: Source, cx: &mut Cx<'_>) {
        if !source.uniquely_published_by(&self.sources) {
            return;
        }
        if self.live.is_none() {
            let Some(field) = source.projection() else {
                return;
            };
            let Some(mut live) = Document::live_for(source.clone()) else {
                return;
            };
            self.defaults.apply(&mut live);
            self.live = Some(live);
            self.clock += 1;
            let session = self.clock;
            cx.spawn(async move |this, cx| {
                let mut tick = 0_u64;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let active = this.update(cx, |app, cx| {
                        let w = &mut app.plot_workspace;
                        if w.clock != session {
                            return false;
                        }
                        let Some(live) = &mut w.live else {
                            return false;
                        };
                        tick += 1;
                        live.receive_frame(&source, 0, &field.sample(tick));
                        if (w.pane.active == LIVE_TAB || w.dock.away(LIVE_TAB)) && !live.paused {
                            cx.notify();
                        }
                        true
                    });
                    if !matches!(active, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        self.select_tab(2);
    }
    fn apply_offset(
        doc: &mut Document,
        chart: usize,
        col: usize,
        text: &str,
    ) -> Result<(), String> {
        let delta = doc.axis().offset(text)?;
        let span = match doc.coordinate_bounds() {
            Some((a, b)) => i128::from(b) - i128::from(a),
            _ => 0,
        };
        if i128::from(delta).abs() > span {
            return Err("偏移量超出范围".into());
        }
        let axis = doc.axis().clone();
        doc.charts
            .get_mut(chart)
            .ok_or("分图已移除")?
            .edit(&axis, col, text)?;
        doc.output = None;
        Ok(())
    }
    fn begin_edit(&mut self, chart: usize, col: usize, window: &mut Window, cx: &mut Cx<'_>) {
        let Some(doc) = self.current() else { return };
        let Some(line) = doc.charts[chart].lines.iter().find(|line| line.col == col) else {
            return;
        };
        let original = line.delta;
        let s = doc.axis().amount(original);
        self.pane.editor = Some(Editor {
            chart,
            col,
            original,
        });
        self.pane.error = None;
        self.pane.offset.update(cx, |input, cx| {
            input.set_value(s, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }
    fn bump(&mut self, id: usize, col: usize, n: i64, win: &mut Window, cx: &mut Cx<'_>) {
        let Some(doc) = self.current_mut() else {
            return;
        };
        let span = doc
            .coordinate_bounds()
            .map_or(0, |(a, b)| i128::from(b) - i128::from(a));
        let quantum = match doc.axis() {
            Axis::Time { quantum, .. } => *quantum,
            _ => 1,
        };
        let axis = doc.axis().clone();
        let Some(line) = doc
            .charts
            .get_mut(id)
            .and_then(|chart| chart.lines.iter_mut().find(|line| line.col == col))
        else {
            return;
        };
        let delta = stepped_offset(line.delta, axis.step(), quantum, span, n);
        if delta == line.delta {
            return;
        }
        line.set_delta(delta);
        doc.output = None;
        let value = axis.amount(delta);
        self.pane.error = None;
        if self
            .pane
            .editor
            .is_some_and(|e| e.chart == id && e.col == col)
        {
            self.pane
                .offset
                .update(cx, |input, cx| input.set_value(value, win, cx));
        }
    }
}
fn stepped_offset(current: i64, step: i64, quantum: i64, span: i128, n: i64) -> i64 {
    let quantum = i128::from(quantum.max(1));
    let span = span.clamp(0, i128::from(i64::MAX)) / quantum * quantum;
    let step = (i128::from(step.max(1)) / quantum).max(1) * quantum;
    (i128::from(current) + step * i128::from(n)).clamp(-span, span) as i64
}

fn offset_wheel(
    id: usize,
    col: usize,
    cx: &mut Cx<'_>,
) -> impl Fn(&gpui_kit::ScrollEvent, &mut Window, &mut gpui_kit::App) + 'static {
    pane::listen(cx, move |app, e: &gpui_kit::ScrollEvent, win, cx| {
        let d = e.delta.pixel_delta(px(space::MD));
        let y = f32::from(d.y);
        if y == 0. || f32::from(d.x).abs() > y.abs() {
            return;
        }
        let n = if y > 0. { 1 } else { -1 };
        app.plot_workspace
            .bump(id, col, n * if e.modifiers.shift { 10 } else { 1 }, win, cx);
        // The offset field still owns vertical input at its min/max. Never pan
        // the enclosing view or fall through to chart zoom for this event.
        cx.stop_propagation();
        cx.notify();
    })
}

fn label(text: impl Into<SharedString>) -> SharedString {
    text.into()
}
fn row() -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(space::SM))
}
// Let the actual content box (after sidebar, card and scrollbar) break rows
// between action groups. A group never shrinks or splits its controls.
fn toolbar() -> gpui_kit::Div {
    row().w_full().flex_none().gap(px(space::MD))
}
fn action_group() -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .gap(px(space::SM))
}
fn card(t: Tokens) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(space::SM))
        .w_full()
        .p(px(space::MD))
        .rounded(crate::ui::design::corner::MD)
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .when(true, |el| {
            crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Panel)
        })
}

const CSV_PREVIEW_KEY_WIDTH: f32 = 113.;
const CSV_ROW_NUMBER_WIDTH: f32 = 48.;
const CSV_ROW_ROLE_WIDTH: f32 = 65.;
const Y_TICK_WIDTH: f32 = space::XS + space::XXS;
const Y_LABEL_INSET: f32 = space::XXS;
const Y_LANE_WIDTH: f32 = control::FORM + space::XXL;
const OVERVIEW_TRACE_STROKE: f32 = space::HAIRLINE;
const CHART_TRACE_STROKE: f32 = 1.7;
const OVERVIEW_SAMPLE_RADIUS: f32 = space::XXS;
const CHART_SAMPLE_RADIUS: f32 = 3.5;
const OVERVIEW_SAMPLE_STROKE: f32 = 1.5;
const CHART_SAMPLE_STROKE: f32 = space::XXS;
const GRID_STROKE: f32 = space::HAIRLINE;
const GUIDE_STROKE: f32 = space::HAIRLINE;
const RANGE_STROKE: f32 = space::XXS;
#[cfg(test)]
const LEGEND_NAME_ALLOWANCE: f32 = space::MD;
#[cfg(test)]
const LEGEND_STAT_ALLOWANCE: f32 = 26.;

const TOOLBAR_HEIGHT: f32 = control::PLOT;
const PLOT_ACTION_WIDTH: f32 = space::XXL * 3.;
const PLOT_TITLE_MIN_WIDTH: f32 = PLOT_ACTION_WIDTH + TOOLBAR_HEIGHT + space::XL * 2.;

// The title and its primary action form one flex item. No wrap can strand
// the first row without an action; remaining items wrap at their own edges.
fn pinned_plot_heading(title: impl IntoElement) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(PLOT_TITLE_MIN_WIDTH))
        .gap(px(space::SM))
        .child(div().flex_1().min_w_0().child(title))
}

fn plot_toolbar() -> gpui_kit::Div {
    toolbar().justify_end().gap(px(space::SM))
}
const OVERVIEW_HEIGHT: f32 = 16.;
const CSV_ROW_HEIGHT: f32 = 26.;
const METRIC_TEXT_SIZE: f32 = 11.;
const AXIS_TEXT_SIZE: f32 = 10.;
const AXIS_LINE_HEIGHT: f32 = 16.;
const COMPACT_GLYPH: f32 = 13.;

fn toolbar_control(id: &str) -> bool {
    matches!(
        id,
        "open-file"
            | "picker"
            | "switch-source"
            | "playback-toggle"
            | "workspace-zoom"
            | "workspace-reset"
            | "workspace-undo"
            | "workspace-overview"
            | "add-chart"
            | "pause"
            | "follow"
            | "gh-rate"
            | "play"
            | "stop"
            | "seek-back"
            | "seek-forward"
            | "loop"
    ) || id.starts_with("edit-csv-")
}

fn chart_header_control(id: &str) -> bool {
    id.starts_with("chart-")
        && ["-channels", "-more", "-remove", "-box", "-undo", "-fit"]
            .iter()
            .any(|suffix| id.ends_with(suffix))
}

fn plot_icon_button(id: &str, glyph: IconId, name: &'static str) -> Button {
    tinted_plot_icon_button(id, glyph, name, None)
}

fn tinted_plot_icon_button(
    id: &str,
    glyph: IconId,
    name: &'static str,
    tint: Option<u32>,
) -> Button {
    let icon = Icon::new(glyph).size(px(control::INLINE_ICON));
    let icon = if let Some(tint) = tint {
        icon.text_color(rgb(tint))
    } else {
        icon
    };
    Button::new(SharedString::from(format!("analysis-{id}")))
        .with_size(Size::Medium)
        .ghost()
        .w(px(TOOLBAR_HEIGHT))
        .h(px(TOOLBAR_HEIGHT))
        .p_0()
        .tooltip(name)
        .accessibility_label(name)
        .child(icon)
}

fn plot_icon(
    id: &str,
    glyph: IconId,
    name: &'static str,
    state: Option<bool>,
    accent: u32,
    cx: &mut Cx<'_>,
    f: impl Fn(&mut PlotWorkspace, &mut Window, &mut Cx<'_>) + 'static,
) -> Button {
    let btn = tinted_plot_icon_button(id, glyph, name, (state == Some(true)).then_some(accent))
        .on_click(pane::listen(cx, move |app, _, win, cx| {
            f(&mut app.plot_workspace, win, cx);
            cx.notify();
        }));
    match state {
        Some(value) => btn.selected(value).toggled(value),
        None => btn,
    }
}

fn button(
    id: &str,
    title: impl Into<SharedString>,
    cx: &mut Cx<'_>,
    f: impl Fn(&mut PlotWorkspace, &mut Window, &mut Cx<'_>) + 'static,
) -> Button {
    let button = Button::new(SharedString::from(format!("analysis-{id}")))
        .with_size(Size::Small)
        .ghost()
        .label(title.into())
        .on_click(pane::listen(cx, move |app, _, w, cx| {
            f(&mut app.plot_workspace, w, cx);
            cx.notify();
        }));
    let is_toolbar = toolbar_control(id);
    let button = if matches!(
        id,
        "head"
            | "csv-time-mode"
            | "preview"
            | "cancel-edit"
            | "cancel"
            | "skip-metadata"
            | "commit"
            | "discard"
            | "sample"
            | "protocol-source"
            | "active-live"
            | "source-back"
            | "return-chart"
            | "draft-cancel"
            | "draft-commit"
    ) {
        regular_button(button)
    } else if is_toolbar {
        button
            .with_size(Size::Medium)
            .h(px(TOOLBAR_HEIGHT))
            .w(px(PLOT_ACTION_WIDTH))
            .px(px(space::XS))
    } else if chart_header_control(id) {
        button.h(px(control::PLOT)).w(px(PLOT_ACTION_WIDTH))
    } else {
        button
    };
    let glyph = match id {
        "open-file" | "picker" => IconId::OpenFolder,
        "add-chart" => IconId::Add,
        "workspace-reset" => IconId::Retry,
        "workspace-zoom" => IconId::Zoom,
        "save-csv" => IconId::Save,
        "switch-source" => IconId::Right,
        _ if id.ends_with("-remove") => IconId::Clear,
        _ if id.ends_with("-channels") => IconId::Channels,
        _ if id.ends_with("-png") => IconId::Export,
        _ if id.ends_with("-zoom") => IconId::Zoom,
        _ if id.starts_with("edit-csv-") => IconId::Settings,
        _ => return button,
    };
    button.child(Icon::new(glyph).size(px(if is_toolbar {
        control::INLINE_ICON
    } else {
        COMPACT_GLYPH
    })))
}
fn unit(axis: &Axis, en: bool) -> &'static str {
    if !en {
        return axis.unit();
    }
    match axis {
        Axis::Time { .. } => "ms",
        Axis::Index => "rows",
        Axis::Numeric { .. } => "units",
        Axis::Regular { .. } => "samples",
        Axis::Frames { .. } => "frames",
    }
}
fn csv_status(issue: &CsvIssue, en: bool) -> String {
    use CsvIssue::*;
    match (issue, en) {
        (Message(m), _) => status(m, en),
        (Header(r, c), true) => format!("Row {r}, column {c}: empty or duplicate name"),
        (Header(r, c), false) => format!("第 {r} 行第 {c} 列：列名为空或重复"),
        (ReusedColumn(c), true) => format!("Column {c} is repeated or used for time"),
        (ReusedColumn(c), false) => format!("第 {c} 列重复或已用作时间列"),
        (NumericReusedColumn(c), true) => format!("Column {c} is repeated or used as X"),
        (NumericReusedColumn(c), false) => format!("第 {c} 列重复或已用作 X 列"),
        (
            Width {
                line,
                expected,
                actual,
            },
            true,
        ) => format!("Row {line}: expected {expected} columns, found {actual}"),
        (
            Width {
                line,
                expected,
                actual,
            },
            false,
        ) => format!("第 {line} 行：需要 {expected} 列，实际 {actual} 列"),
        (InvalidNumber(r, c), true) => format!("Row {r}, column {c}: invalid number"),
        (InvalidNumber(r, c), false) => format!("第 {r} 行第 {c} 列：无效数值"),
        (TimeOrder(r, c), true) => format!("Row {r}, column {c}: time went backwards"),
        (TimeOrder(r, c), false) => format!("第 {r} 行第 {c} 列：时间倒序"),
        (NumericOrder(r, c), true) => {
            format!("Row {r}, column {c}: X values must be nondecreasing")
        }
        (NumericOrder(r, c), false) => format!("第 {r} 行第 {c} 列：X 值倒序"),
        (NumericValue(r, c), true) => {
            format!("Row {r}, column {c}: X requires a finite value with up to six decimal places")
        }
        (NumericValue(r, c), false) => {
            format!("第 {r} 行第 {c} 列：X 必须是最多六位小数的有限数值")
        }
        (InvalidQuote(r), true) => format!("Row {r}: misplaced quote"),
        (InvalidQuote(r), false) => format!("第 {r} 行：引号位置无效"),
        (OpenQuote(r), true) => format!("Row {r}: unclosed quote"),
        (OpenQuote(r), false) => format!("第 {r} 行：引号未闭合"),
    }
}
fn status(message: &str, en: bool) -> String {
    if en
        && matches!(
            message,
            "CSV file changed while indexing; select it again."
                | "CSV file changed since indexing; select it again."
        )
    {
        return "CSV file changed. Reindex the source.".into();
    }
    if !en {
        if let Some(text) = indexed_messages::zh(message) {
            return text;
        }
        let localized = match message {
            "CSV operation canceled." => {
                Some("\u{5DF2}\u{53D6}\u{6D88} CSV \u{64CD}\u{4F5C}\u{3002}")
            }
            "CSV exceeds the indexed source byte limit." => {
                Some("CSV \u{8D85}\u{8FC7} 1 GiB \u{7D22}\u{5F15}\u{9650}\u{5236}\u{3002}")
            }
            "CSV exceeds the indexed row limit." => {
                Some("CSV \u{8D85}\u{8FC7} 1000 \u{4E07}\u{884C}\u{9650}\u{5236}\u{3002}")
            }
            "CSV exceeds the indexed cell limit." => Some(
                "CSV \u{8D85}\u{8FC7} 1 \u{4EBF}\u{5355}\u{5143}\u{683C}\u{9650}\u{5236}\u{3002}",
            ),
            "CSV sparse index exceeds its memory budget." => {
                Some("CSV \u{7D22}\u{5F15}\u{8D85}\u{8FC7} 32 MiB \u{9884}\u{7B97}\u{3002}")
            }
            "CSV view is still loading" => Some("CSV \u{6B63}\u{5728}\u{52A0}\u{8F7D}\u{3002}"),
            "CSV segment loading canceled." => Some("已取消 CSV 分段加载。"),
            "CSV segment indexing supports files up to 64 MiB." => {
                Some("当前分段索引支持最大 64 MiB 文件。")
            }
            "CSV file changed while indexing; select it again."
            | "CSV file changed since indexing; select it again." => {
                Some("CSV 文件已变更，请重新建立索引。")
            }
            "CSV header preview exceeds 256 KiB." => Some("CSV 文件头预览超过 256 KiB。"),
            "CSV contains an unclosed quote." => Some("CSV 存在未闭合的引号。"),
            "CSV metadata exceeds the segment budget."
            | "CSV metadata and header exceed the segment budget." => {
                Some("CSV 元数据或表头超过分段预算。")
            }
            "CSV contains no data records." => Some("CSV 不包含数据记录。"),
            "CSV skip rows exceed the file." => Some("跳过行数超出文件范围。"),
            "CSV segment count exceeds the index limit." => Some("CSV 分段索引数量超过上限。"),
            "CSV segment is out of range." => Some("CSV 分段编号超出范围。"),
            "CSV segment exceeds the plot budget." => Some("CSV 分段超过绘图预算。"),
            _ => None,
        };
        if let Some(localized) = localized {
            return localized.into();
        }
        return message.to_owned();
    }
    match message {
        "\u{6B63}\u{5728}\u{751F}\u{6210} CSV \u{9884}\u{89C8}\u{2026}" => {
            "Preparing CSV preview..."
        }
        "最多六张分图" => "Maximum six charts",
        "已取消导出" => "Export canceled",
        "等待选择保存位置…" => "Choose a destination…",
        "无法打开保存对话框" => "Save dialog unavailable",
        "文件已存在，请另选新名称" => "File already exists. Choose a new name.",
        "无法新建文件，检查目录权限" => {
            "Cannot create file. Check folder permissions."
        }
        "已取消，原图未更改" => "Canceled. Existing plots unchanged.",
        "当前视窗没有可见样本" | "选区没有有效原始样本" => {
            "No valid samples in this range"
        }
        "共轴要求所有列名以相同 [单位] 结尾" => {
            "All columns must end with the same [unit]."
        }
        "请输入有限数字，且 Y 下限小于上限" => {
            "Use finite numbers with Y min below Y max."
        }
        "每图限 5 条。请先移除一条，或新建分图。" => {
            "Five traces maximum. Remove one or add a chart."
        }
        "每图限 4 条。请先移除一条，或新建分图。" => {
            "Four traces maximum. Remove one or add a chart."
        }
        "请输入有效毫秒数" => "Enter a valid offset in ms.",
        "超出源时间精度" => "Offset exceeds the source precision.",
        "偏移量超出范围" => "Offset out of range",
        "采样率必须为正数；未知请留空" => {
            "Enter a positive sample rate or leave it blank."
        }
        "预览仅接受 8 MiB 以内的 CSV 文本" => "CSV preview is limited to 8 MiB",
        "跳过行数必须是非负整数" => "Skip rows must be a non-negative integer",
        "预览最多 100000 个样本" => "Preview is limited to 100,000 samples",
        "预览最多 512 列" => "Preview is limited to 512 columns",
        "选择有效分段后才能打开 CSV" => "Select a valid CSV segment before opening",
        "预览最多 2000000 个单元格" => "Preview is limited to 2,000,000 cells",
        "时间列超出范围" => "Time column out of range",
        "数字 X 列超出范围" => "Numeric X column out of range",
        "请选择数字 X 列" => "Choose a numeric X column",
        "数字 X 列从 1 开始" => "Numeric X columns start at 1",
        "数字 X 跨度超出范围" => "Numeric X span out of range",
        "请输入有效的数字 X 偏移" => "Enter a valid numeric X offset",
        "时间列从 1 开始，留空自动识别" => {
            "Time columns start at 1. Leave blank for auto-detection."
        }
        "数据列请填从 1 开始的列号，用逗号分隔" => {
            "Enter comma-separated column numbers starting at 1"
        }
        "至少选择一列数值" => "Select at least one numeric column",
        "缺少数据行" => "No data rows",
        "时间跨度超出范围" => "Time span out of range",
        "未选择 CSV" => "No CSV selected",
        "无法打开文件选择器" => "File picker unavailable",
        "已达 8 个 CSV 标签上限，请先关闭一个标签" => {
            "Eight CSV tabs open. Close one first."
        }
        "CSV 标签编号已耗尽" => "No CSV tab IDs available",
        "跳过行数过多" => "Too many skipped rows",
        "缺少 CSV 数据" => "Missing CSV data",
        m if m.starts_with("请输入 −1000") => "Enter an integer from −1000 to 1000.",
        m if m.starts_with("已保存 ") => {
            return format!(
                "Saved {}",
                m.trim_start_matches("已保存 ")
                    .trim_end_matches(" 字节")
                    .to_owned()
                    + " bytes"
            );
        }
        _ => message,
    }
    .to_owned()
}
fn document_status(title: &str, doc: &Document, en: bool) -> String {
    let n = doc.sample_count();
    let charts = doc.charts.len();
    let state = match (doc.stale, doc.paused, doc.running, en) {
        (true, _, _, true) => " · Frozen",
        (true, _, _, false) => " · 已冻结",
        (_, true, _, true) => " · Paused",
        (_, true, _, false) => " · 已暂停",
        (_, _, true, true) => " · Running",
        (_, _, true, false) => " · 运行中",
        (_, _, _, true) if doc.source.is_some() || matches!(doc.axis(), Axis::Frames { .. }) => {
            " · Live"
        }
        (_, _, _, false) if doc.source.is_some() || matches!(doc.axis(), Axis::Frames { .. }) => {
            " · 实时"
        }
        _ => "",
    };
    let samples = if doc.uart || matches!(doc.axis(), Axis::Frames { .. }) {
        String::new()
    } else if en {
        format!(" · {n} samples")
    } else {
        format!(" · {n} 个采样点")
    };
    if en {
        format!("{title}{samples} · {charts} charts{state}")
    } else {
        format!("{title}{samples} · {charts} 张图{state}")
    }
}
fn csv_display_name(name: &str) -> Option<&str> {
    name.rsplit(['/', '\\']).next().filter(|s| !s.is_empty())
}

fn live_source_name(doc: &Document, en: bool) -> String {
    if let Some(source) = &doc.source {
        return format!(
            "{} · {}",
            protocol_source::endpoint_label(source),
            protocol_source::output(source),
        );
    }
    if en { "Data source" } else { "数据源" }.into()
}
fn source_title(entry: SourcePage, en: bool) -> &'static str {
    match (entry, en) {
        (SourcePage::Choose, false) => "绘图数据源",
        (SourcePage::Choose, true) => "Plot sources",
        (SourcePage::Csv, false) => "CSV 文件",
        (SourcePage::Csv, true) => "CSV file",
        (SourcePage::Protocol, false) => "已绑定的协议",
        (SourcePage::Protocol, true) => "Bound protocols",
    }
}
fn source_header(w: &PlotWorkspace, t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    let title = source_title(w.pane.entry, en);
    let mut bar = row()
        .w_full()
        .pb(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line));
    if w.pane.entry != SourcePage::Choose {
        bar = bar.child(
            button(
                "source-back",
                if en { "← Sources" } else { "← 数据源" },
                cx,
                |w, _, _| w.show_sources(),
            )
            .ghost(),
        );
    }
    bar = bar
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().flex_1());
    if let Some(id) = w.pane.last_document {
        bar = bar.child(
            button(
                "return-chart",
                if en { "Back to plot" } else { "返回图表" },
                cx,
                move |w, _, _| w.navigate_to(id),
            )
            .ghost(),
        );
    }
    bar
}
fn choose_sources(w: &PlotWorkspace, t: Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let measured = w.pane.sources_width.clone();
    let grid = crate::ui::grid::Grid::new(measured.get(), crate::ui::grid::Columns::Twelve);
    let side_by_side = grid.fits(&[(6, 230.), (6, 230.)]);
    let place = |card: gpui_kit::Div| {
        if side_by_side {
            card.w(px(grid.span(6))).flex_none()
        } else {
            card.w_full()
        }
    };
    let pane = div()
        .flex()
        .w_full()
        .min_w_0()
        .when(!side_by_side, |d| d.flex_col())
        .gap(px(if side_by_side {
            grid.gutter()
        } else {
            space::SM
        }))
        .child(place(csv_source_card(t, en, cx)))
        .child(place(
            card(t).child(
                row().child(
                    button(
                        "protocol-source",
                        if en {
                            "Select protocol source"
                        } else {
                            "选择协议数据源"
                        },
                        cx,
                        |w, _, _| {
                            w.pane.source_target = protocol_source::initial_target(&w.sources);
                            w.pane.entry = SourcePage::Protocol;
                        },
                    )
                    .neutral_outline(),
                ),
            ),
        ));
    div()
        .w_full()
        .min_w_0()
        .child(pane)
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first() {
                let next = f32::from(bounds.size.width).floor();
                if measured.replace(next) != next {
                    window.refresh();
                }
            }
        })
        .into_any_element()
}
fn preview_axis(axis: &Axis, en: bool) -> &'static str {
    match (axis, en) {
        (Axis::Frames { .. }, true) => "Decoded frame",
        (Axis::Frames { .. }, false) => "解析帧序号",
        (Axis::Index, true) => "Row index",
        (Axis::Index, false) => "行号",
        (Axis::Numeric { .. }, true) => "Numeric column",
        (Axis::Numeric { .. }, false) => "数字列",
        (Axis::Regular { .. }, true) => "Seconds (sample rate)",
        (Axis::Regular { .. }, false) => "秒（采样率）",
        (Axis::Time { unix: true, .. }, true) => "Timestamp",
        (Axis::Time { unix: true, .. }, false) => "时间戳",
        (Axis::Time { .. }, true) => "Seconds (time column)",
        (Axis::Time { .. }, false) => "秒（时间列）",
    }
}

fn parse_preview(file: &Import) -> (Result<Dataset, CsvIssue>, Option<usize>) {
    let result = file.parse();
    let suggestion = if result.is_err()
        && file.header
        && file.skip.trim() == "0"
        && file.raw.len() <= janus_services::MAX_PLOT_CSV_BYTES
    {
        metadata_skip(file)
    } else {
        None
    };
    (result, suggestion)
}

// Only the first comma-separated line can qualify. Never hunt past a malformed
// record for a later header, or cross a quoted multiline record.
fn metadata_skip(file: &Import) -> Option<usize> {
    let rows = raw_preview(file);
    let skip = rows.iter().position(|(_, line)| line.contains(','))?;
    if skip == 0
        || rows[..skip].iter().any(|(_, line)| {
            line.contains(['"', ';', '\t'])
                || !line.chars().any(char::is_alphabetic)
                || line.trim().parse::<f64>().is_ok()
        })
    {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    for name in rows[skip].1.split(',').map(str::trim) {
        if name.contains('"')
            || !name.starts_with(char::is_alphabetic)
            || name.parse::<f64>().is_ok()
            || !names.insert(name.to_lowercase())
        {
            return None;
        }
    }
    for (_, line) in rows.get(skip + 1..skip + 3)? {
        if line.split(',').count() != names.len()
            || !line
                .split(',')
                .all(|v| v.trim().parse::<f64>().is_ok_and(f64::is_finite))
        {
            return None;
        }
    }
    let mut candidate = file.clone();
    candidate.skip = skip.to_string();
    candidate.parse().ok().map(|_| skip)
}

// Keep physical line numbers even when the metadata exceeds the preview height.
fn raw_preview(file: &Import) -> Vec<(usize, &str)> {
    let skip = file.skip.trim().parse::<usize>().unwrap_or_default();
    file.raw
        .lines()
        .enumerate()
        .filter(|(i, _)| *i < 2 || *i >= skip.saturating_sub(1))
        .take(8)
        .map(|(i, s)| (i + 1, s))
        .collect()
}
fn source_fields(file: &Import) -> Option<Vec<String>> {
    let skip = file.skip.trim().parse::<usize>().ok()?;
    let line = file.raw.trim_start_matches('\u{feff}').lines().nth(skip)?;
    if line.contains('\r') {
        return None;
    }
    records(line, 1).ok()?.pop().map(|(_, fields)| fields)
}
fn csv_location(issue: &CsvIssue) -> Option<(usize, usize)> {
    match *issue {
        CsvIssue::Header(row, col)
        | CsvIssue::InvalidNumber(row, col)
        | CsvIssue::TimeOrder(row, col)
        | CsvIssue::NumericOrder(row, col)
        | CsvIssue::NumericValue(row, col) => Some((row, col)),
        _ => None,
    }
}
fn raw_table(
    file: &Import,
    t: Tokens,
    en: bool,
    location: Option<(usize, usize)>,
    width: usize,
) -> gpui_kit::Div {
    let skip = file.skip.trim().parse::<usize>().unwrap_or_default();
    let mut table = div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(rgb(t.line))
        .rounded(crate::ui::design::corner::MD)
        .overflow_hidden();
    for (i, line) in csv_open::first_five_physical_lines(&file.raw) {
        if !file.header && i == skip.saturating_add(1) && width > 0 {
            let mut mapping = div()
                .flex()
                .items_center()
                .w_full()
                .h(px(CSV_ROW_HEIGHT))
                .px(px(space::SM))
                .text_sm()
                .text_color(rgb(t.ink))
                .bg(crate::theme::glass::fill(
                    t,
                    t.accent_soft,
                    crate::theme::glass::Layer::Dialog,
                ))
                .child(div().w(px(CSV_PREVIEW_KEY_WIDTH)).child(if en {
                    "Auto names"
                } else {
                    "自动列名"
                }));
            for col in 1..=width.min(8) {
                mapping =
                    mapping.child(div().flex_1().min_w_0().truncate().child(format!("C{col}")));
            }
            table = table.child(mapping);
        }
        let header = file.header && i == skip.saturating_add(1);
        let kind = match (i <= skip, header, en) {
            (true, _, false) => "跳过",
            (true, _, true) => "Skipped",
            (_, true, false) => "表头",
            (_, true, true) => "Header",
            _ => "",
        };
        let color = if i <= skip {
            t.ink_muted
        } else if header {
            t.accent
        } else {
            t.ink
        };
        let mut cells = div()
            .flex()
            .items_center()
            .w_full()
            .h(px(CSV_ROW_HEIGHT))
            .px(px(space::SM))
            .text_sm()
            .text_color(rgb(color))
            .bg(rgb(if header {
                t.accent_soft
            } else if i % 2 == 0 {
                t.surface_hover
            } else {
                t.surface
            }))
            .child(div().w(px(CSV_ROW_NUMBER_WIDTH)).child(i.to_string()))
            .child(div().w(px(CSV_ROW_ROLE_WIDTH)).child(kind));
        if i <= skip || line.contains('"') {
            cells = cells.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(line.chars().take(120).collect::<String>()),
            );
        } else {
            for (col, val) in line.split(',').take(8).enumerate() {
                cells = cells.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(if location == Some((i, col + 1)) {
                            t.danger
                        } else {
                            color
                        }))
                        .child(val.chars().take(48).collect::<String>()),
                );
            }
        }
        table = table.child(cells);
    }
    table
}
fn csv_file_button(en: bool, reselect: bool, cx: &mut Cx<'_>) -> Button {
    let (id, title) = match (reselect, en) {
        (false, true) => ("open-file", "Open CSV"),
        (false, false) => ("open-file", "打开 CSV"),
        (true, true) => ("picker", "Choose CSV…"),
        (true, false) => ("picker", "选择 CSV…"),
    };
    let button = button(id, title, cx, move |w, window, cx| {
        w.choose_csv(en, window, cx)
    });
    if reselect {
        button
    } else {
        button.neutral_outline()
    }
}

fn csv_source_label(en: bool) -> &'static str {
    if en {
        "Select a local CSV file"
    } else {
        "选择本地CSV文件"
    }
}

fn csv_source_card(t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    card(t).child(
        row()
            .w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(csv_source_label(en)),
            )
            .child(csv_file_button(en, false, cx).primary()),
    )
}

fn csv_field_spans(width: f32) -> [usize; 4] {
    let grid = crate::ui::grid::Grid::new(width, crate::ui::grid::Columns::Twelve);
    if grid.fits(&[(3, 80.), (3, 80.), (2, 72.), (4, 100.)]) {
        [3, 3, 2, 4]
    } else if grid.fits(&[(6, 100.), (6, 100.)]) {
        [6; 4]
    } else {
        [12; 4]
    }
}

fn csv_options(
    w: &PlotWorkspace,
    t: Tokens,
    en: bool,
    mock: bool,
    cx: &mut Cx<'_>,
) -> gpui_kit::Div {
    let editing_tab = w.pane.import_owner.is_some();
    let width = w.pane.form_width.clone();
    let layout = crate::ui::grid::Grid::new(width.get(), crate::ui::grid::Columns::Twelve);
    let spans = csv_field_spans(width.get());
    let mut fields = row().w_full().gap(px(layout.gutter()));
    for ((name, input), span) in [
        (if en { "Skip rows" } else { "跳过行数" }, &w.pane.skip),
        (if en { "Rate Hz" } else { "采样率 Hz" }, &w.pane.rate),
        (
            match (w.pane.file.numeric_x, en) {
                (true, true) => "X column #",
                (true, false) => "X 列 #",
                (false, true) => "Time #",
                (false, false) => "时间列 #",
            },
            &w.pane.time,
        ),
        (if en { "Columns" } else { "数据列" }, &w.pane.columns),
    ]
    .into_iter()
    .zip(spans)
    {
        let item = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(space::XS))
            .child(label(name))
            .child(regular_input(input).aria_label(name));
        fields = fields.child(if width.get() > 0. {
            item.w(px(layout.span(span))).flex_none()
        } else {
            item.w_full()
        });
    }
    let fields = div()
        .w_full()
        .min_w_0()
        .child(fields)
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first() {
                let next = f32::from(bounds.size.width).floor();
                if width.replace(next) != next {
                    window.refresh();
                }
            }
        });
    let mut panel = card(t);
    if !editing_tab {
        panel = panel.child(
            row()
                .children(
                    (!w.pane.title.is_empty())
                        .then(|| div().truncate().min_w_0().child(w.pane.title.clone())),
                )
                .child(div().flex_1())
                .children(mock.then(|| {
                    button(
                        "sample",
                        if en { "Load example" } else { "载入样例" },
                        cx,
                        |w, win, cx| {
                            w.invalidate();
                            w.pane.file = Import::sample();
                            w.pane.draft_path = None;
                            w.pane.segment = None;
                            w.pane.segment_required = false;
                            w.pane.indexed_required = false;
                            w.pane.title = "Demo · Optical.csv".into();
                            for (field, value) in [
                                (&w.pane.skip, "2"),
                                (&w.pane.rate, "100"),
                                (&w.pane.time, ""),
                                (&w.pane.columns, ""),
                            ] {
                                field.update(cx, |input, cx| input.set_value(value, win, cx));
                            }
                        },
                    )
                }))
                .child(csv_file_button(en, true, cx).primary()),
        );
    }
    if w.pane.segment_required && !w.pane.pending {
        panel = panel.child(row().justify_end().child(button(
            "csv-segment-reindex",
            if en {
                "Reindex source"
            } else {
                "重新建立索引"
            },
            cx,
            |w, win, cx| {
                // This explicitly accepts the file's new version only for
                // preview; a failed read still leaves the document untouched.
                w.pane.segment = None;
                w.pane.segment_required = true;
                w.pane.indexed_required = false;
                w.load(None, true, win, cx);
            },
        )));
    }
    if let Some(selection) = &w.pane.segment {
        let count = selection.source.segments.len();
        let part = selection.part;
        if let Some(info) = selection.source.segments.get(part) {
            let last = info.first_record + info.records - 1;
            let heading = if en {
                format!(
                    "Segment {}/{} · records {}–{}",
                    part + 1,
                    count,
                    info.first_record,
                    last
                )
            } else {
                format!(
                    "分段 {}/{} · 数据记录 {}–{}",
                    part + 1,
                    count,
                    info.first_record,
                    last
                )
            };
            panel = panel.child(
                row()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(label(heading)))
                    .children((!w.pane.pending && count > 1).then(|| {
                        let options = selection
                            .source
                            .segments
                            .iter()
                            .enumerate()
                            .map(|(i, info)| {
                                let last = info.first_record + info.records - 1;
                                (
                                    format!("{} · {}–{}", i + 1, info.first_record, last),
                                    i == part,
                                    false,
                                )
                            })
                            .collect();
                        choices::single_in(
                            regular_button(
                                Button::new("csv-segment-picker")
                                    .neutral_outline()
                                    .label(if en { "Select segment" } else { "选择分段" }),
                            ),
                            options,
                            cx,
                            |app, i, win, cx| {
                                let w = &mut app.plot_workspace;
                                if let Some(s) = &mut w.pane.segment {
                                    if i < s.source.segments.len() && s.part != i {
                                        s.part = i;
                                        w.load(None, true, win, cx);
                                    }
                                }
                            },
                        )
                    }))
                    .children((part > 0 && !w.pane.pending).then(|| {
                        button(
                            "csv-segment-prev",
                            if en { "Previous" } else { "上一段" },
                            cx,
                            |w, win, cx| {
                                if let Some(s) = &mut w.pane.segment {
                                    s.part = s.part.saturating_sub(1);
                                }
                                w.load(None, true, win, cx);
                            },
                        )
                    }))
                    .children((part + 1 < count && !w.pane.pending).then(|| {
                        button(
                            "csv-segment-next",
                            if en { "Next" } else { "下一段" },
                            cx,
                            |w, win, cx| {
                                if let Some(s) = &mut w.pane.segment {
                                    if s.part + 1 < s.source.segments.len() {
                                        s.part += 1;
                                    }
                                }
                                w.load(None, true, win, cx);
                            },
                        )
                    })),
            );
        }
    }
    panel = panel.child(fields).child(
        row()
            .child(button(
                "head",
                if w.pane.file.header {
                    if en { "Header on" } else { "表头 · 开" }
                } else {
                    if en { "Header off" } else { "表头 · 关" }
                },
                cx,
                |w, _, _| {
                    w.pane.file.header = !w.pane.file.header;
                    w.invalidate();
                },
            ))
            .child(
                gpui_kit::component::checkbox::Checkbox::new("csv-numeric-x")
                    .with_size(gpui_kit::component::Size::Large)
                    .min_h(px(crate::ui::design::control::FORM))
                    .items_center()
                    .label(if en { "Numeric X" } else { "数字 X" })
                    .checked(w.pane.file.numeric_x)
                    .on_change(pane::listen(cx, |app, _, _, cx| {
                        let w = &mut app.plot_workspace;
                        w.pane.file.numeric_x = !w.pane.file.numeric_x;
                        w.invalidate();
                        cx.notify();
                    })),
            )
            .child(button(
                "csv-time-mode",
                match (en, w.pane.file.auto_time) {
                    (true, true) => "Auto time column",
                    (true, false) => "Auto time column · Off",
                    (false, true) => "自动识别时间列",
                    (false, false) => "自动识别时间列 · 关",
                },
                cx,
                |w, _, _| {
                    w.pane.file.auto_time = !w.pane.file.auto_time;
                    w.invalidate();
                },
            ))
            .child(button(
                "preview",
                match (editing_tab || w.pane.draft_path.is_some(), en) {
                    (true, true) => "Reload",
                    (true, false) => "重载",
                    (false, true) => "Validate & preview",
                    (false, false) => "校验并预览",
                },
                cx,
                |w, win, cx| {
                    w.load(
                        None,
                        w.pane.import_owner.is_some() || w.pane.draft_path.is_some(),
                        win,
                        cx,
                    )
                },
            )),
    );
    if editing_tab || w.pane.confirming_csv {
        panel = panel.child(row().justify_end().child(button(
            "cancel-edit",
            if en { "Cancel" } else { "取消" },
            cx,
            |w, _, _| w.dismiss_import(),
        )));
    } else if w.pane.pending {
        panel = panel.child(row().child(button(
            "cancel",
            if en { "Cancel" } else { "取消" },
            cx,
            |w, _, _| w.invalidate(),
        )));
    }
    let fields = source_fields(&w.pane.file).unwrap_or_default();
    let location = w.pane.preview.error.as_ref().and_then(csv_location);
    if let Some(error) = &w.pane.preview.error {
        let mut status = if w.pane.preview_operation_failed {
            if en {
                "CSV unavailable"
            } else {
                "CSV 不可用"
            }
            .to_owned()
        } else {
            csv_status(error, en)
        };
        if w.pane.segment.is_some() && location.is_some() {
            status = if en {
                format!("Within this segment: {status}")
            } else {
                format!("当前分段内行号：{status}")
            };
        }
        if w.pane.file.header
            && let Some(name) = location
                .and_then(|(_, c)| fields.get(c - 1))
                .filter(|name| !name.trim().is_empty())
        {
            status.push_str(&format!(
                " · {}",
                name.trim().chars().take(32).collect::<String>()
            ));
        }
        panel = panel.child(
            row()
                .child(div().text_color(rgb(t.danger)).child(label(status)))
                .children(w.pane.suggested_skip.map(|skip| {
                    button(
                        "skip-metadata",
                        if en {
                            format!("Skip {skip} rows and preview")
                        } else {
                            format!("跳过前 {skip} 行并预览")
                        },
                        cx,
                        move |w, win, cx| {
                            if w.pane.suggested_skip != Some(skip) {
                                return;
                            }
                            w.pane.file.skip = skip.to_string();
                            [w.pane.skip, w.pane.rate, w.pane.time, w.pane.columns] =
                                PlotWorkspace::options_fields(&w.pane.file, win, cx);
                            w.preview(win, cx);
                        },
                    )
                })),
        );
    }
    if !w.pane.pending && (w.pane.file.allow_na || w.pane.preview.error.is_some()) {
        panel = panel.child(
            gpui_kit::component::checkbox::Checkbox::new("csv-allow-na")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .label(if en { "Allow N/A" } else { "允许 N/A" })
                .checked(w.pane.file.allow_na)
                .on_change(pane::listen(cx, |app, _, window, cx| {
                    let w = &mut app.plot_workspace;
                    w.pane.file.allow_na = !w.pane.file.allow_na;
                    if w.pane.import_owner.is_some() {
                        w.invalidate();
                    } else {
                        w.preview(window, cx);
                    }
                    cx.notify();
                })),
        );
    }
    if !editing_tab && (w.pane.preview.ready.is_some() || w.pane.indexed_preview.is_some()) {
        let editing = w
            .pane
            .draft_path
            .as_deref()
            .and_then(|p| w.open_csv_tab(p))
            .is_some();
        panel = panel.child(
            row()
                .child(label(if let Some((_, data)) = &w.pane.preview.ready {
                    format!("X: {}", preview_axis(&data.axis, en))
                } else {
                    let meta = w
                        .pane
                        .indexed_preview
                        .as_ref()
                        .expect("validated index")
                        .metadata();
                    if en {
                        format!(
                            "Indexed CSV: {} rows, {} channels",
                            meta.rows,
                            meta.names.len()
                        )
                    } else {
                        format!(
                            "\u{7D22}\u{5F15} CSV: {} \u{884C}\u{3001}{} \u{901A}\u{9053}",
                            meta.rows,
                            meta.names.len()
                        )
                    }
                }))
                .child(button(
                    "commit",
                    match (editing, en) {
                        (true, true) => "Apply",
                        (true, false) => "应用",
                        (false, true) => "Open in new tab",
                        (false, false) => "打开为新 CSV 标签",
                    },
                    cx,
                    |w, window, cx| w.confirm_csv_preview(window, cx),
                ))
                .child(button(
                    "discard",
                    if en {
                        "Discard preview"
                    } else {
                        "取消预览"
                    },
                    cx,
                    |w, _, _| w.invalidate(),
                )),
        );
    }
    if w.pane.pending
        && let Some(progress) = &w.pane.index_progress
    {
        panel = panel.child(label(progress.percent().map_or_else(
            || {
                if en {
                    "Indexing or validating CSV...".to_owned()
                } else {
                    "\u{6B63}\u{5728}\u{6821}\u{9A8C} CSV...".to_owned()
                }
            },
            |percent| {
                if en {
                    format!("Indexing CSV: {percent}%")
                } else {
                    format!("CSV \u{7D22}\u{5F15}: {percent}%")
                }
            },
        )));
    }
    if !w.pane.pending && w.pane.segment_required && w.pane.draft_path.is_some() {
        panel = panel.child(button(
            "csv-use-indexed",
            if en {
                "Use indexed full file"
            } else {
                "\u{7D22}\u{5F15}\u{5B8C}\u{6574}\u{6587}\u{4EF6}"
            },
            cx,
            |w, win, cx| {
                w.pane.segment = None;
                w.pane.segment_required = false;
                w.pane.indexed_required = true;
                w.load(None, false, win, cx);
            },
        ));
    }
    if !w.pane.pending && w.pane.indexed_required && w.pane.draft_path.is_some() {
        panel = panel.child(button(
            "csv-use-segments",
            if en {
                "Use legacy segmented mode"
            } else {
                "\u{4F7F}\u{7528}\u{517C}\u{5BB9}\u{5206}\u{6BB5}\u{6A21}\u{5F0F}"
            },
            cx,
            |w, win, cx| {
                w.pane.indexed_required = false;
                w.pane.segment_required = true;
                w.pane.segment = None;
                w.load(None, false, win, cx);
            },
        ));
    }
    if !w.pane.pending && !w.pane.file.raw.is_empty() {
        panel = panel.child(raw_table(&w.pane.file, t, en, location, fields.len()));
    }
    panel
}

fn source_page(w: &PlotWorkspace, t: Tokens, en: bool, mock: bool, cx: &mut Cx<'_>) -> AnyElement {
    let entry = div()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .w_full()
        .child(source_header(w, t, en, cx));
    if w.pane.entry == SourcePage::Choose {
        return entry.child(choose_sources(w, t, en, cx)).into_any_element();
    }
    if w.pane.entry == SourcePage::Csv && !w.pane.confirming_csv {
        return entry
            .child(csv_options(w, t, en, mock, cx))
            .into_any_element();
    }
    if let Some(wait) = &w.first_frame {
        return entry
            .child(first_frame::panel(wait, t, en, cx))
            .into_any_element();
    }
    let mut entry = entry.children(
        w.live
            .is_none()
            .then(|| protocol_source::panel(w, t, en, cx)),
    );
    if w.live.is_some() {
        entry = entry.child(row().child(button(
            "active-live",
            if en {
                "Show current plot"
            } else {
                "查看当前图"
            },
            cx,
            |w, _, _| w.navigate_to(LIVE_TAB),
        )));
    }
    entry.into_any_element()
}

use gpui_kit::{
    Bounds, MouseButton, MouseDownEvent, MouseUpEvent, PathBuilder, Pixels, canvas, point,
};
fn chart_art(
    doc: &Document,
    c: &Chart,
    t: Tokens,
    overview: bool,
    w: &PlotWorkspace,
    prepaint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl gpui_kit::Element {
    let (a, b) = if overview { doc.extent() } else { c.range };
    let traces = if doc.is_indexed() {
        match indexed::window(w, doc, c, (a, b), overview) {
            indexed::QueryState::Ready(windows) => project_windows(
                c,
                t,
                overview,
                (a, b),
                c.lines
                    .iter()
                    .filter(|line| line.visible)
                    .zip(windows.iter()),
            ),
            _ => Vec::new(),
        }
    } else if let Some(snapshot) = doc.dashboard_snapshot.as_ref() {
        board::project_snapshot(&doc.data, snapshot, c, t, overview)
    } else {
        project(&doc.data, c, t, overview)
    };
    let ticks = x_ticks(doc.axis(), (a, b));
    let range = c.range;
    let selected = c.selection;
    projected_art(
        traces,
        ticks,
        (a, b),
        range,
        selected,
        t,
        overview,
        prepaint,
    )
}

#[allow(clippy::too_many_arguments)]
fn projected_art(
    traces: Vec<super::export::Trace>,
    ticks: Vec<(i64, f32)>,
    (a, b): (i64, i64),
    range: (i64, i64),
    selected: Option<(i64, i64)>,
    t: Tokens,
    overview: bool,
    prepaint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl gpui_kit::Element {
    canvas(prepaint, move |bounds, _, win, _| {
        let pos = |x: f32, y: f32| {
            point(
                bounds.origin.x + bounds.size.width * x,
                bounds.origin.y + bounds.size.height * y,
            )
        };
        let project = |x: i64| ((x - a) as f64 / (b - a) as f64) as f32;
        let mut grid = PathBuilder::stroke(px(GRID_STROKE));
        for (_, f) in ticks {
            grid.move_to(pos(f, 0.));
            grid.line_to(pos(f, 1.));
        }
        for i in 0..Y_TICK_COUNT {
            let f = i as f32 / (Y_TICK_COUNT - 1) as f32;
            grid.move_to(pos(0., f));
            grid.line_to(pos(1., f));
        }
        if let Ok(p) = grid.build() {
            win.paint_path(p, rgb(t.line));
        }
        for trace in &traces {
            let mut path = PathBuilder::stroke(px(if overview {
                OVERVIEW_TRACE_STROKE
            } else {
                CHART_TRACE_STROKE
            }));
            for run in trace.runs().filter(|r| r.len() > 1) {
                path.move_to(pos(run[0].0, run[0].1));
                for &(x, y, _) in &run[1..] {
                    path.line_to(pos(x, y));
                }
            }
            if let Ok(p) = path.build() {
                win.paint_path(p, rgb(trace.color));
            }
        }
        // A move-only path paints nothing. Batch all isolated marks per trace,
        // clipping at the edges without moving the actual sample coordinate.
        let radius = px(if overview {
            OVERVIEW_SAMPLE_RADIUS
        } else {
            CHART_SAMPLE_RADIUS
        });
        for trace in &traces {
            let mut singles = trace.runs().filter(|r| r.len() == 1).peekable();
            if singles.peek().is_none() {
                continue;
            }
            let mut marks = PathBuilder::stroke(px(if overview {
                OVERVIEW_SAMPLE_STROKE
            } else {
                CHART_SAMPLE_STROKE
            }));
            for run in singles {
                let p = pos(run[0].0, run[0].1);
                marks.move_to(point((p.x - radius).max(bounds.origin.x), p.y));
                marks.line_to(point(
                    (p.x + radius).min(bounds.origin.x + bounds.size.width),
                    p.y,
                ));
                marks.move_to(point(p.x, (p.y - radius).max(bounds.origin.y)));
                marks.line_to(point(
                    p.x,
                    (p.y + radius).min(bounds.origin.y + bounds.size.height),
                ));
            }
            if let Ok(p) = marks.build() {
                win.paint_path(p, rgb(trace.color));
            }
        }
        if let Some((l, r)) = if overview { Some(range) } else { selected } {
            let mut boxline = PathBuilder::stroke(px(RANGE_STROKE));
            for x in [l, r] {
                boxline.move_to(pos(project(x), 0.));
                boxline.line_to(pos(project(x), 1.));
            }
            if let Ok(p) = boxline.build() {
                win.paint_path(p, rgb(t.accent));
            }
        }
    })
    .size_full()
}

#[derive(Clone, Copy)]
struct ChartStyle<'a> {
    tokens: Tokens,
    zone: &'a jiff::tz::TimeZone,
}

fn zoom_overlay(
    overview: bool,
    domain: (i64, i64),
    range: (i64, i64),
    brush: Option<(i64, i64)>,
    cursor: Option<(i64, Option<f32>)>,
    t: Tokens,
) -> impl gpui_kit::Element {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let position = |x, y| {
                point(
                    bounds.origin.x + bounds.size.width * x,
                    bounds.origin.y + bounds.size.height * y,
                )
            };
            let ratio = |v| {
                let span = (i128::from(domain.1) - i128::from(domain.0)).max(1);
                (((i128::from(v) - i128::from(domain.0)) as f64 / span as f64) as f32).clamp(0., 1.)
            };
            let rect = |x, width, y, height| Bounds {
                origin: position(x, y),
                size: gpui_kit::size(bounds.size.width * width, bounds.size.height * height),
            };
            if let Some((a, b)) = if overview { Some(range) } else { brush } {
                let (a, b) = (ratio(a), ratio(b));
                if b > a {
                    win.paint_quad(gpui_kit::fill(
                        rect(a, b - a, 0., 1.),
                        gpui_kit::rgba((t.accent << 8) | 0x34),
                    ));
                    if overview {
                        let width = f32::from(bounds.size.width).max(1.);
                        // Keep both handles discernible while the selected interval is tiny.
                        let grip = (space::XS / width).min(0.5);
                        for f in [a, b] {
                            win.paint_quad(gpui_kit::fill(
                                rect((f - grip / 2.).clamp(0., 1. - grip), grip, 0.2, 0.6),
                                rgb(t.accent),
                            ));
                        }
                    } else {
                        let mut border = PathBuilder::stroke(px(RANGE_STROKE));
                        for f in [a, b] {
                            border.move_to(position(f, 0.));
                            border.line_to(position(f, 1.));
                        }
                        if let Ok(border) = border.build() {
                            win.paint_path(border, rgb(t.accent));
                        }
                    }
                }
            }
            if let Some((x, y)) = cursor {
                let mut guide = PathBuilder::stroke(px(GUIDE_STROKE));
                let x = ratio(x);
                let dash =
                    |length: Pixels| (space::XS / f32::from(length).max(1.)).clamp(0.002, 1.);
                let mut append = |step: f32, f: &dyn Fn(f32) -> gpui_kit::Point<Pixels>| {
                    let mut at = 0.;
                    while at < 1. {
                        guide.move_to(f(at));
                        guide.line_to(f((at + step).min(1.)));
                        at += 2. * step;
                    }
                };
                append(dash(bounds.size.height), &|f| position(x, f));
                if let Some(y) = y {
                    append(dash(bounds.size.width), &|f| position(f, y));
                }
                if let Ok(guide) = guide.build() {
                    win.paint_path(guide, rgb(t.ink_muted));
                }
            }
        },
    )
    .size_full()
}

fn is_gh_algorithm_chart(data: &Dataset, chart: &Chart) -> bool {
    let Axis::Frames { function_id, .. } = data.axis else {
        return false;
    };
    let prefix = format!("f{function_id}.algo[");
    !chart.lines.is_empty()
        && chart
            .lines
            .iter()
            .all(|line| data.names[line.col].starts_with(&prefix))
}

// Only an actual hovered curve has a Y pointer. Linked algorithm siblings
// use its exact ordinal without inventing a Y coordinate on another scale.
fn chart_readout_cursor(
    doc: &Document,
    id: usize,
    tab: usize,
    hover: Option<(usize, usize, usize, f32)>,
    range: (i64, i64),
) -> Option<(i64, Option<f32>)> {
    let (hover_tab, source, number, y) = hover?;
    let source_chart = doc.charts.get(source)?;
    if hover_tab != tab || source_chart.number != number {
        return None;
    }
    let related = id == source
        || (doc.linked
            && is_gh_algorithm_chart(&doc.data, source_chart)
            && doc
                .charts
                .get(id)
                .is_some_and(|chart| is_gh_algorithm_chart(&doc.data, chart)));
    let x = source_chart.cursor?;
    (related && (range.0..range.1).contains(&x)).then_some((x, (id == source).then_some(y)))
}

fn chart_readout_background(t: Tokens) -> gpui_kit::Rgba {
    // Use one translucent theme surface so lines remain visible without overpowering text.
    gpui_kit::rgba((t.surface << 8) | 160)
}

#[test]
fn chart_readout_uses_a_translucent_theme_surface() {
    for tokens in [Tokens::LIGHT, Tokens::DARK] {
        assert_eq!(chart_readout_background(tokens).a, 160. / 255.);
    }
}

fn chart_canvas(
    doc: &Document,
    id: usize,
    style: ChartStyle<'_>,
    overview: bool,
    w: &PlotWorkspace,
    reading_axis: Option<YProjection>,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let c = &doc.charts[id];
    let handle = &w.pane.handles[id];
    let t = style.tokens;
    let view = zoom_preview_range(doc, c, id, w);
    let (a, b) = if overview { doc.extent() } else { view };
    let tab = w.pane.active;
    let number = c.number;
    let anchor = c.range;
    let cursor = (!overview && w.pane.drag.is_none())
        .then(|| chart_readout_cursor(doc, id, tab, w.pane.chart_hover, (a, b)))
        .flatten();
    let brush = w
        .pane
        .drag
        .filter(|g| {
            g.matches(tab, id, number, overview)
                && matches!(
                    g.mode,
                    zoom::Mode::ZoomPlot | zoom::Mode::SelectPlot | zoom::Mode::SelectOverview
                )
        })
        .and_then(|g| g.range(g.current, doc, true));
    // ChartArt projects the temporary viewport directly, without mutating the
    // document's linked ranges, undo stack, playback, or exports.
    let preview = (view != c.range).then(|| {
        let mut draft = c.clone();
        draft.range = view;
        draft.selection = None;
        draft.cursor = None;
        draft
    });
    let bounds_ref = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let prepaint_bounds = Rc::clone(&bounds_ref);
    let down_bounds = Rc::clone(&bounds_ref);
    let draw = chart_art(
        doc,
        preview.as_ref().unwrap_or(c),
        t,
        overview,
        w,
        move |bounds, _, _| {
            prepaint_bounds.set(Some(bounds));
            crate::plot_smoke::zoom_probe(id, overview, bounds);
        },
    );
    let move_bounds = Rc::clone(&bounds_ref);
    let wheel_bounds = Rc::clone(&bounds_ref);
    let handle = handle.clone();
    let pane = div().id(format!("plot-drag-{id}-{overview}"));
    let pane = if overview {
        pane
    } else {
        pane.track_focus(&handle)
            .focus(move |s| s.border_1().border_color(rgb(t.accent)))
            .on_key_down(pane::listen(cx, move |app, e: &KeyDownEvent, _, cx| {
                let w = &mut app.plot_workspace;
                if w.pane.active != tab {
                    return;
                }
                let mods = e.keystroke.modifiers;
                if e.keystroke.key == "escape"
                    && w.pane.drag.is_some_and(|drag| {
                        (drag.tab, drag.chart, drag.number) == (tab, id, number)
                    })
                {
                    w.pane.drag = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if (mods.control || mods.platform)
                    && e.keystroke.key == "z"
                    && let Some(doc) = w.current_mut()
                    && doc.charts.get(id).is_some_and(|c| c.number == number)
                {
                    if mods.shift {
                        doc.redo(id);
                    } else {
                        doc.undo(id);
                    }
                    w.pane.drag = None;
                    w.pane.zoom_wheel = None;
                    w.pane.zoom_target = Some((tab, number));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if matches!(e.keystroke.key.as_str(), "home" | "up" | "down")
                    && let Some(doc) = w.current_mut()
                    && doc
                        .charts
                        .get(id)
                        .is_some_and(|chart| chart.number == number)
                {
                    match e.keystroke.key.as_str() {
                        "home" => {
                            let (lo, hi) = doc.extent();
                            doc.running = false;
                            doc.navigate(id, lo, hi);
                            doc.charts[id].scale = 1.;
                            doc.charts[id].selection = None;
                            doc.charts[id].cursor = None;
                        }
                        "up" => doc.wheel(id, 0, true, true),
                        "down" => doc.wheel(id, 0, false, true),
                        _ => unreachable!(),
                    }
                    w.pane.drag = None;
                    w.pane.zoom_wheel = None;
                    w.pane.zoom_target = Some((tab, number));
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let direction = match e.keystroke.key.as_str() {
                    "left" => -1,
                    "right" => 1,
                    _ => return,
                };
                if let Some(doc) = w.current_mut()
                    && let Some(c) = doc.charts.get(id).filter(|c| c.number == number)
                {
                    let quantum = match doc.axis() {
                        Axis::Time { quantum, .. } => *quantum,
                        _ => 1,
                    };
                    if let Some((lo, hi)) = nudge_range(
                        c.range,
                        doc.extent(),
                        direction,
                        mods.shift,
                        mods.alt,
                        quantum,
                    ) {
                        doc.running = false;
                        doc.navigate(id, lo, hi);
                        w.pane.drag = None;
                        w.pane.zoom_wheel = None;
                        w.pane.zoom_target = Some((tab, number));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
            .on_scroll(pane::listen(
                cx,
                move |app, e: &gpui_kit::ScrollEvent, window, cx| {
                    // Wheel by itself still reaches the scrollable workspace.
                    if !(e.modifiers.control || e.modifiers.platform) {
                        return;
                    }
                    let dy = f32::from(e.delta.pixel_delta(px(space::MD)).y);
                    let Some(x) = wheel_bounds
                        .get()
                        .and_then(|bounds| chart_x(bounds, e.position.x, anchor))
                    else {
                        return;
                    };
                    let w = &mut app.plot_workspace;
                    if dy == 0. || w.pane.active != tab || w.pane.drag.is_some() {
                        return;
                    }
                    let last = w.pane.zoom_wheel.take();
                    let Some(doc) = w.current_mut() else { return };
                    let Some(c) = doc.charts.get(id).filter(|c| c.number == number) else {
                        return;
                    };
                    let before = c.range;
                    let linked = doc.linked;
                    let now = std::time::Instant::now();
                    // Ctrl/Command + Shift retains the optional Y zoom gesture.
                    let y = e.modifiers.shift;
                    let merge = !y
                        && last.is_some_and(|w| {
                            w.chart == id
                                && w.number == number
                                && w.range == before
                                && w.linked == linked
                                && now.duration_since(w.at) < Duration::from_millis(250)
                        });
                    // Keep the first viewport of a wheel burst, including when
                    // the bounded undo stack was at capacity before that burst.
                    let old_history = merge.then(|| {
                        doc.charts
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| *i == id || linked)
                            .map(|(i, c)| (i, c.history.clone()))
                            .collect::<Vec<_>>()
                    });
                    doc.wheel(id, x, dy > 0., y);
                    let range = doc.charts[id].range;
                    if let Some(history) = old_history {
                        for (i, entries) in history {
                            doc.charts[i].history = entries;
                        }
                    }
                    if !y && (range != before || merge) {
                        w.pane.zoom_wheel = Some(ZoomWheel {
                            chart: id,
                            number,
                            range,
                            linked,
                            at: now,
                        });
                    }
                    w.pane.zoom_target = Some((tab, number));
                    if let Some(handle) = w.pane.handles.get(id) {
                        window.focus(handle, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            ))
    };
    let pane = pane
        .relative()
        .w_full()
        .h(px(if overview { OVERVIEW_HEIGHT } else { c.height }))
        .bg(crate::theme::glass::fill(
            t,
            if overview { t.background } else { t.surface },
            crate::theme::glass::Layer::Chart,
        ))
        .on_mouse_move(pane::listen(
            cx,
            move |app, event: &gpui_kit::MouseMoveEvent, _, cx| {
                let w = &mut app.plot_workspace;
                if w.pane.active != tab {
                    return;
                }
                if let Some(g) = w.pane.drag.as_mut() {
                    if g.matches(tab, id, number, overview) {
                        if event.pressed_button != Some(MouseButton::Left) {
                            w.pane.drag = None;
                        } else if g.current != event.position.x {
                            g.current = event.position.x;
                        } else {
                            return;
                        }
                        cx.notify();
                    }
                    return;
                }
                if overview {
                    return;
                }
                let Some(bounds) = move_bounds.get() else {
                    return;
                };
                let Some(x) = chart_x(bounds, event.position.x, (a, b)) else {
                    return;
                };
                let y = (f32::from(event.position.y - bounds.origin.y)
                    / f32::from(bounds.size.height).max(1.))
                .clamp(0., 1.);
                let hover = Some((tab, id, number, y));
                if w.pane.chart_hover != hover {
                    w.pane.chart_hover = hover;
                    if let Some(doc) = w.current_mut()
                        && let Some(c) = doc.charts.get_mut(id).filter(|c| c.number == number)
                    {
                        c.cursor = Some(x.min(b - 1));
                    }
                    cx.notify();
                } else if let Some(doc) = w.current_mut()
                    && let Some(c) = doc.charts.get_mut(id).filter(|c| c.number == number)
                    && c.cursor != Some(x.min(b - 1))
                {
                    c.cursor = Some(x.min(b - 1));
                    cx.notify();
                }
            },
        ))
        .on_hover(pane::listen(cx, move |app, hovered: &bool, _, cx| {
            let w = &mut app.plot_workspace;
            if !overview
                && !*hovered
                && w.pane.active == tab
                && w.pane
                    .chart_hover
                    .is_some_and(|(t, i, n, _)| (t, i, n) == (tab, id, number))
            {
                w.pane.chart_hover = None;
                if let Some(doc) = w.current_mut()
                    && let Some(c) = doc.charts.get_mut(id).filter(|c| c.number == number)
                {
                    c.cursor = None;
                }
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            pane::listen(cx, move |app, e: &MouseDownEvent, window, cx| {
                let w = &mut app.plot_workspace;
                let Some(bounds) = down_bounds.get() else {
                    return;
                };
                if w.pane.active != tab
                    || w.current().is_none_or(|doc| {
                        doc.charts
                            .get(id)
                            .is_none_or(|chart| chart.number != number)
                    })
                {
                    return;
                }
                w.pane.zoom_wheel = None;
                w.pane.zoom_target = Some((tab, number));
                window.focus(&handle, cx);
                if e.click_count >= 2 && !overview {
                    w.pane.drag = None;
                    if let Some(doc) = w.current_mut() {
                        let (lo, hi) = doc.extent();
                        doc.running = false;
                        doc.navigate(id, lo, hi);
                        // A full-range click also dismisses an existing brush.
                        doc.charts[id].selection = None;
                        doc.charts[id].cursor = None;
                        doc.output = None;
                    }
                    cx.notify();
                    return;
                }
                let Some(doc) = w.current() else { return };
                let Some(chart) = doc.charts.get(id).filter(|c| c.number == number) else {
                    return;
                };
                let view = chart.range;
                let coordinates = if overview { doc.extent() } else { view };
                let Some(origin) = chart_x(bounds, e.position.x, coordinates) else {
                    return;
                };
                let mode = if overview {
                    let width = f32::from(bounds.size.width);
                    let span = (i128::from(coordinates.1) - i128::from(coordinates.0)).max(1);
                    let project = |value| {
                        (width
                            * ((i128::from(value) - i128::from(coordinates.0)) as f64 / span as f64)
                                as f32)
                            .clamp(0., width)
                    };
                    zoom::hit_overview(
                        f32::from(e.position.x - bounds.origin.x),
                        project(view.0),
                        project(view.1),
                        space::SM,
                    )
                } else {
                    zoom::plot_mode(chart.box_zoom, e.modifiers.shift, e.modifiers.alt)
                };
                w.pane.drag = Some(ChartDrag {
                    tab,
                    chart: id,
                    number,
                    overview,
                    mode,
                    bounds,
                    view,
                    coordinates,
                    start: e.position.x,
                    origin,
                    current: e.position.x,
                });
                cx.notify();
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            pane::listen(cx, move |app, e: &MouseUpEvent, _, cx| {
                let w = &mut app.plot_workspace;
                if w.pane.active != tab
                    || !w
                        .pane
                        .drag
                        .is_some_and(|g| g.matches(tab, id, number, overview))
                {
                    return;
                }
                let drag = w.pane.drag.take().expect("matched drag");
                if let Some(doc) = w.current_mut()
                    && doc.charts.get(id).is_some_and(|c| c.number == number)
                    && let Some((lo, hi)) = drag.range(e.position.x, doc, false)
                {
                    if drag.mode == zoom::Mode::SelectPlot {
                        doc.charts[id].selection = Some((lo, hi));
                        doc.output = None;
                    } else if doc.charts[id].range != (lo, hi) {
                        doc.running = false;
                        doc.navigate(id, lo, hi);
                    }
                }
                cx.notify();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            pane::listen(cx, move |app, _: &MouseUpEvent, _, cx| {
                let p = &mut app.plot_workspace.pane;
                if p.drag.is_some_and(|g| g.matches(tab, id, number, overview)) {
                    p.drag = None;
                    cx.notify();
                }
            }),
        )
        .child(draw)
        .child(div().absolute().inset_0().child(zoom_overlay(
            overview,
            (a, b),
            if overview {
                brush.unwrap_or(view)
            } else {
                view
            },
            brush,
            cursor,
            t,
        )));
    let pane = if doc.is_indexed() {
        match indexed::window(w, doc, c, (a, b), overview) {
            indexed::QueryState::Pending => pane.child(
                div()
                    .absolute()
                    .top_1()
                    .left_1()
                    .text_color(rgb(t.ink_muted))
                    .child(if en {
                        "Loading CSV range..."
                    } else {
                        "\u{6B63}\u{5728}\u{52A0}\u{8F7D} CSV \u{8303}\u{56F4}..."
                    }),
            ),
            indexed::QueryState::Error(error) => pane.child(
                div()
                    .absolute()
                    .top_1()
                    .left_1()
                    .text_color(rgb(t.danger))
                    .child(status(error, en)),
            ),
            indexed::QueryState::Ready(_) => pane,
        }
    } else {
        pane
    };
    if let Some((x, y)) = cursor {
        let time = doc.axis().display_at(x, style.zone);
        let readout = reading_axis
            .zip(y)
            .map(|(axis, y)| format!("{time}   Y {}", y_tick_label(axis.value_at(f64::from(y)))))
            .unwrap_or_else(|| time.clone());
        let mut tip = div()
            .absolute()
            .top_1()
            .max_w_full()
            .rounded(crate::ui::design::corner::MD)
            .px(px(space::SM))
            .py(px(space::XS))
            .text_size(px(METRIC_TEXT_SIZE))
            .bg(chart_readout_background(t))
            .border_1()
            .border_color(rgb(t.line))
            .flex()
            .flex_col()
            .child(readout);
        tip = if x - a < (b - a) / 2 {
            tip.right_1()
        } else {
            tip.left_1()
        };
        for l in doc.ordered_lines(c).into_iter().filter(|l| l.visible) {
            let sample = if doc.is_indexed() {
                match indexed::hover(w, doc, c, x, l.col) {
                    indexed::QueryState::Ready(Some(sample)) => format!(
                        "{}   \u{00b7}   {}",
                        sample
                            .value
                            .filter(|v| v.is_finite())
                            .map(|v| format!("{v:?}"))
                            .unwrap_or_else(|| "\u{2014}".into()),
                        doc.axis().display_at(sample.x, style.zone)
                    ),
                    indexed::QueryState::Ready(None) => "\u{2014}".into(),
                    indexed::QueryState::Pending => "...".into(),
                    indexed::QueryState::Error(_) => "!".into(),
                }
            } else if let Some(snapshot) = doc.dashboard_snapshot.as_ref() {
                board::sample(&doc.data, &snapshot.breaks[l.col], l.col, x, l.delta).map_or_else(
                    || "—".into(),
                    |(stamp, value)| {
                        let value = value.map_or_else(|| "—".into(), |v| format!("{v:?}"));
                        format!("{value}   ·   {}", doc.axis().display_at(stamp, style.zone))
                    },
                )
            } else {
                hover_sample(&doc.data, l, x, style.zone)
            };
            let name = trace_label(doc, l.col, usize::MAX);
            let (value, stamp) = sample.split_once("   ·   ").unwrap_or((&sample, ""));
            let stamp = if stamp == time { "" } else { stamp };
            tip = tip.child(
                div()
                    .flex()
                    .min_w_0()
                    .gap(px(space::XS))
                    .text_color(rgb(channel_color(&t, l.color)))
                    .child(div().min_w_0().flex_1().truncate().child(name))
                    .child(div().flex_none().child(value.to_owned()))
                    .when(!stamp.is_empty(), |row| {
                        row.child(div().min_w_0().truncate().child(stamp.to_owned()))
                    }),
            );
        }
        return pane.child(tip).into_any_element();
    }
    pane.into_any_element()
}
// Unlike axis labels, a hovered value must round-trip to the original sample.
// Debug uses shortest decimal notation and switches to exponents for extreme values.
fn hover_sample(data: &Dataset, line: &Line, x: i64, zone: &jiff::tz::TimeZone) -> String {
    let Some(i) = data.nearest(x, line.delta) else {
        return "\u{2014}".into();
    };
    let value = data.values[line.col][i]
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:?}"))
        .unwrap_or_else(|| "\u{2014}".into());
    format!(
        "{value}   \u{00b7}   {}",
        data.axis.display_at(data.x[i], zone)
    )
}
// Cursors sample the two guides like hover, including the right guide.
// The separate statistics row intentionally keeps its half-open [left, right) window.
fn cursor_delta(data: &Dataset, line: &Line, (left, right): (i64, i64)) -> Option<f64> {
    let at = |x| {
        let row = data.nearest(x, line.delta)?;
        data.values[line.col][row].filter(|y| y.is_finite())
    };
    let dy = at(right)? - at(left)?;
    dy.is_finite().then_some(dy)
}

fn selection_caption(axis: &Axis, range: (i64, i64), en: bool) -> String {
    let dx = axis.display(range.1.saturating_sub(range.0));
    format!("{} · ΔX {}", if en { "Selection" } else { "选区" }, dx)
}

#[cfg(test)]
fn legend_stats(d: &Document, c: &Chart, line: &Line) -> Option<Stats> {
    (line.visible && d.show_stats).then(|| {
        d.data
            .window(line.col, c.selection.unwrap_or(c.range), line.delta)
            .stats
    })
}

fn measurement(d: &Document, c: &Chart, line: &Line, range: (i64, i64)) -> String {
    let dy = if let Some(snapshot) = d.dashboard_snapshot.as_ref() {
        let at = |x| board::sample(&d.data, &snapshot.breaks[line.col], line.col, x, line.delta)?.1;
        at(range.0)
            .zip(at(range.1.min(c.range.1 - 1)))
            .map(|(left, right)| right - left)
            .filter(|dy| dy.is_finite())
    } else {
        cursor_delta(&d.data, line, range)
    }
    .map(concise)
    .unwrap_or_else(|| "—".into());
    measurement_label(d, c, line, dy)
}
fn measurement_label(d: &Document, c: &Chart, line: &Line, dy: String) -> String {
    if matches!(d.axis(), Axis::Frames { .. }) {
        return format!("ΔY {dy}");
    }
    let name = &d.names()[line.col];
    let (_, unit) = name
        .strip_suffix(']')
        .and_then(|n| n.rsplit_once('['))
        .filter(|(n, u)| !n.trim().is_empty() && !u.trim().is_empty())
        .map(|(n, u)| (n.trim(), Some(u.trim())))
        .unwrap_or_else(|| (name.as_str(), axis_unit(d, c)));
    let suffix = unit.map(|unit| format!(" {unit}")).unwrap_or_default();
    format!("ΔY {dy}{suffix}")
}

fn concise(v: f64) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    if v == 0. {
        return "0".into();
    }
    if v.abs() >= 10000. || v.abs() < 0.001 {
        return format!("{v:.1e}");
    }
    let precision = if v.abs() >= 100. { 1 } else { 3 };
    format!("{v:.precision$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
fn metric_cells(stats: Stats, en: bool) -> MetricCells {
    let number = |v| {
        if stats.n == 0 {
            "—".to_owned()
        } else {
            concise(v)
        }
    };
    [
        ("n", stats.n.to_string()),
        (if en { "Min" } else { "最小" }, number(stats.min)),
        (if en { "Max" } else { "最大" }, number(stats.max)),
        (if en { "Avg" } else { "均值" }, number(stats.mean)),
        ("Diff", number(stats.max - stats.min)),
    ]
}
// The figure shares one geometry. Reserve the full concise range
// (-1.0e-324) and maximum sample count even in a small zoom window.
#[cfg(test)]
#[derive(Clone, Copy)]
struct MetricGrid([usize; 5]);
type MetricCells = [(&'static str, String); 5];
#[cfg(test)]
impl MetricGrid {
    fn new(samples: usize) -> Self {
        Self([samples.to_string().len().max(6), 9, 9, 9, 9])
    }
    fn detail(&mut self, stats: Stats, en: bool) -> MetricCells {
        let mut cells = metric_cells(stats, en);
        if stats.n != 0 {
            for (cell, value) in
                cells[1..]
                    .iter_mut()
                    .zip([stats.min, stats.max, stats.mean, stats.max - stats.min])
            {
                cell.1 = format!("{value:.3}");
            }
        }
        for (width, (_, value)) in self.0.iter_mut().zip(&cells) {
            *width = (*width).max(value.chars().count());
        }
        cells
    }
    fn width(self, i: usize) -> f32 {
        // Inherit the 11 px UI font for both captions and values. The caption
        // reservation also covers the fractional advance of nine digits.
        (if i == 0 {
            LEGEND_NAME_ALLOWANCE
        } else {
            LEGEND_STAT_ALLOWANCE
        }) + self.0[i].min(9) as f32 * 6.5
            + self.0[i].saturating_sub(9) as f32 * 6.6
    }
}
// Project the actual integral tick, not the nominal subdivision: 133 samples
// on [100, 300) is at 16.5%, not 1/6. Offsets apply to traces only.
fn x_ticks(axis: &Axis, (lo, hi): (i64, i64)) -> Vec<(i64, f32)> {
    let span = i128::from(hi) - i128::from(lo);
    if span <= 0 {
        return vec![];
    }
    let limit = if matches!(axis, Axis::Time { unix: true, .. }) {
        2
    } else {
        6
    };
    let count = span.min(limit);
    (0..=count)
        .map(|k| {
            let offset = span * k / count;
            (
                (i128::from(lo) + offset) as i64,
                (offset as f64 / span as f64) as f32,
            )
        })
        .collect()
}

// Non-overlapping slots. Endpoints face inward, interior labels are centered
// on their grid lines and never shifted by the widths of adjacent labels.
fn tick_slot(ticks: &[(i64, f32)], k: usize) -> (f32, f32) {
    let x = ticks[k].1;
    let left = if k == 0 { 1. } else { x - ticks[k - 1].1 };
    let right = ticks.get(k + 1).map_or(1., |t| t.1 - x);
    let half = left.min(right) * 0.5;
    let start = (x - half).max(0.);
    (start, (x + half).min(1.) - start)
}

fn zoned_tick_label(axis: &Axis, x: i64, zone: &jiff::tz::TimeZone) -> String {
    if matches!(axis, Axis::Time { unix: true, .. })
        && let Some(at) = janus_core::time::zoned_unix_ns(x, zone)
    {
        return at.strftime("%T%.f").to_string();
    }
    tick_label(axis, x)
}

fn tick_label(axis: &Axis, x: i64) -> String {
    match axis {
        Axis::Time { .. } => format!("{}s", concise(x as f64 / 1e9)),
        Axis::Index | Axis::Frames { .. } => x.to_string(),
        Axis::Numeric { .. } => axis.display(x),
        Axis::Regular { hz } => format!("{}s", concise(x as f64 / hz)),
    }
}
// Units belong to the captured binding, never to a CSV column with the same
// spelling.
fn live_unit(d: &Document, col: usize) -> Option<&'static str> {
    let source = d.source.as_ref()?;
    if d.names().get(col)? != *source.projection()?.columns().get(col)? {
        return None;
    }
    protocol_source::field_unit(source)
}

fn document_column_label(d: &Document, col: usize) -> String {
    if d.is_indexed() {
        d.names()
            .get(col)
            .map(|n| compact_trace_name(n, 512))
            .unwrap_or_default()
    } else {
        functions::column_label(&d.data, col)
    }
}
fn document_column_hint(d: &Document, col: usize, en: bool) -> String {
    if d.is_indexed() {
        document_column_label(d, col)
    } else {
        functions::column_hint(&d.data, col, en)
    }
}
fn trace_label(d: &Document, col: usize, limit: usize) -> String {
    let name = compact_trace_name(&document_column_label(d, col), limit);
    match live_unit(d, col) {
        Some(unit) => format!("{name} [{unit}]"),
        None => name,
    }
}

fn compact_trace_name(name: &str, limit: usize) -> String {
    if name.chars().take(limit.saturating_add(1)).count() <= limit {
        return name.to_owned();
    }
    if limit == 0 {
        return String::new();
    }
    name.chars()
        .take(limit - 1)
        .chain(std::iter::once('…'))
        .collect()
}

fn title_for_chart(d: &Document, id: usize, en: bool) -> String {
    let labels: Vec<_> = d
        .ordered_lines(&d.charts[id])
        .into_iter()
        .map(|l| d.names()[l.col].as_str())
        .collect();
    if d.source.is_some()
        && let [line] = d.charts[id].lines.as_slice()
    {
        return format!(
            "{} {}  {}",
            if en { "Chart" } else { "图" },
            d.charts[id].number,
            trace_label(d, line.col, usize::MAX),
        );
    }
    let gh_group = match d.axis() {
        Axis::Frames { function_id, .. } => ["raw", "gs", "algo"].into_iter().find(|kind| {
            let prefix = format!("f{function_id}.{kind}[");
            !labels.is_empty() && labels.iter().all(|v| v.starts_with(&prefix))
        }),
        _ => None,
    };
    let hrv_rri = matches!(d.axis(), Axis::Frames { function_id: 2, .. })
        && !labels.is_empty()
        && labels
            .iter()
            .all(|name| ["f2.algo[0]", "f2.algo[1]", "f2.algo[2]", "f2.algo[3]"].contains(name));
    let hrv_quality = matches!(d.axis(), Axis::Frames { function_id: 2, .. })
        && !labels.is_empty()
        && labels
            .iter()
            .all(|name| ["f2.algo[4]", "f2.algo[5]"].contains(name));
    let tag = if hrv_rri {
        "RRI"
    } else if hrv_quality {
        if en {
            "HRV confidence / count"
        } else {
            "HRV 置信度 / 数量"
        }
    } else if gh_group == Some("raw") {
        if en { "Raw data" } else { "原始数据" }
    } else if gh_group == Some("gs") {
        if en {
            "Acceleration"
        } else {
            "三轴加速度"
        }
    } else if gh_group == Some("algo") {
        if en {
            "Algorithm results"
        } else {
            "算法结果"
        }
    } else if !labels.is_empty()
        && labels
            .iter()
            .all(|v| matches!(*v, "IR" | "Green" | "Red" | "Blue"))
    {
        if en { "Optical" } else { "光学信号" }
    } else if !labels.is_empty() && labels.iter().all(|v| v.starts_with("Acc")) {
        if en {
            "Acceleration"
        } else {
            "三轴加速度"
        }
    } else if labels.len() == 1 {
        labels[0]
    } else if en {
        "Comparison"
    } else {
        "通道对比"
    };
    format!(
        "{} {}  {}",
        if en { "Chart" } else { "图" },
        d.charts[id].number,
        if d.is_indexed() {
            compact_trace_name(tag, 512)
        } else {
            tag.to_owned()
        }
    )
}
fn y_tick_label(value: f64) -> String {
    if !value.is_finite() {
        return "—".into();
    }
    if value == 0. {
        return "0".into();
    }
    // Rust's scientific formatter rounds the significand without multiplying
    // the original float (which would overflow at either end of the f64 range).
    let scientific = format!("{value:.4e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("exponential formatting");
    let power = exponent.parse::<i32>().expect("formatted exponent");
    if (-2..=4).contains(&power) {
        // Round in scientific notation first; carry can change the exponent.
        let digits: String = mantissa
            .trim_start_matches('-')
            .chars()
            .filter(|&c| c != '.')
            .collect();
        let point = 1 + power;
        let decimal = if point <= 0 {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}", "0".repeat(point as usize - digits.len()))
        } else {
            let point = point as usize;
            format!("{}.{}", &digits[..point], &digits[point..])
        };
        let decimal = if decimal.contains('.') {
            decimal.trim_end_matches('0').trim_end_matches('.')
        } else {
            &decimal
        };
        format!(
            "{}{decimal}",
            if value.is_sign_negative() { "-" } else { "" }
        )
    } else {
        format!(
            "{}e{power}",
            mantissa.trim_end_matches('0').trim_end_matches('.')
        )
    }
}

fn y_scale_exponent(ticks: &[f64; Y_TICK_COUNT]) -> Option<i32> {
    let peak = ticks
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(f64::abs)
        .fold(0., f64::max);
    if peak == 0. {
        return None;
    }
    let rounded = format!("{peak:.4e}");
    let power: i32 = rounded.split_once('e')?.1.parse().ok()?;
    (!(-2..=4).contains(&power)).then_some(power)
}

fn y_exponent_label(power: i32) -> String {
    format!("e{power:+}")
}

fn y_scale_coefficient(value: f64, power: Option<i32>) -> String {
    if !value.is_finite() || value == 0. {
        return y_tick_label(value);
    }
    let coefficient = match power {
        None => value,
        Some(power) => {
            // Only scale the significand: never evaluate 10^324 or divide by 10^-324.
            let scientific = format!("{value:.4e}");
            let (mantissa, exponent) = scientific.split_once('e').expect("exponential formatting");
            let shift = exponent.parse::<i32>().expect("formatted exponent") - power;
            if shift < -5 {
                return "0".into();
            }
            mantissa.parse::<f64>().expect("formatted mantissa") * 10_f64.powi(shift)
        }
    };
    // The leading zero is a visible digit too. Reserve five digit positions
    // plus the decimal point and sign in every chart, regardless of the data.
    let integer_digits = if coefficient.abs() < 1. {
        1
    } else {
        coefficient.abs().trunc().to_string().len()
    };
    let places = 5_usize.saturating_sub(integer_digits);
    let mut label = format!("{coefficient:.places$}");
    if label.contains('.') {
        label.truncate(label.trim_end_matches('0').trim_end_matches('.').len());
    }
    if label == "-0" { "0".into() } else { label }
}

const Y_MULTIPLIER_TOP: f32 = space::XXL;
const Y_MULTIPLIER_INSET: f32 = Y_MULTIPLIER_TOP + space::XS;

fn scale_labels(
    axis: Option<YProjection>,
    c: &Chart,
    color: u32,
    left: bool,
    active: bool,
) -> gpui_kit::Div {
    let axis_color = rgb(color);
    let mut side = div()
        .relative()
        .w(px(Y_LANE_WIDTH))
        .flex_none()
        .h(px(c.height))
        .text_size(px(AXIS_TEXT_SIZE))
        .line_height(px(AXIS_LINE_HEIGHT))
        .text_color(axis_color)
        .when(active, |side| side.font_weight(FontWeight::SEMIBOLD));
    let spine = div()
        .absolute()
        .top_0()
        .h(px(c.height))
        .w(px(space::HAIRLINE))
        .bg(axis_color);
    side = side.child(if left {
        spine.right_0()
    } else {
        spine.left_0()
    });
    let ticks = axis.map(YProjection::ticks);
    let power = ticks.as_ref().and_then(y_scale_exponent);
    if let Some(power) = power {
        let caption = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-Y_MULTIPLIER_TOP))
            .h(px(AXIS_LINE_HEIGHT))
            .px(px(Y_LABEL_INSET))
            .truncate()
            .child(y_exponent_label(power));
        side = side.child(if left { caption.text_right() } else { caption });
    }
    for i in 0..Y_TICK_COUNT {
        let f = i as f32 / (Y_TICK_COUNT - 1) as f32;
        let mark = div()
            .flex_none()
            .w(px(Y_TICK_WIDTH))
            .h(px(space::HAIRLINE * 2.))
            .bg(axis_color);
        let text = div()
            .flex_1()
            .min_w_0()
            .px(px(space::XS))
            .truncate()
            .child(ticks.map_or_else(
                || "—".into(),
                |values| y_scale_coefficient(values[i], power),
            ));
        let slot = div()
            .absolute()
            .left_0()
            .right_0()
            .top(relative(f))
            .mt(px(-AXIS_LINE_HEIGHT / 2.))
            .h(px(AXIS_LINE_HEIGHT))
            .flex()
            .items_center();
        side = side.child(if left {
            slot.child(text.text_right()).child(mark)
        } else {
            slot.child(mark).child(text)
        });
    }
    side
}

#[test]
fn y_ticks_are_compact_signed_and_fit_four_lanes() {
    for (value, label) in [
        (-0., "0"),
        (0.012345678, "0.012346"),
        (-12.345678, "-12.346"),
        (99999.6, "1e5"),
        (-123456789., "-1.2346e8"),
        (f64::MAX, "1.7977e308"),
        (-f64::MAX, "-1.7977e308"),
        (-f64::from_bits(1), "-4.9407e-324"),
    ] {
        assert_eq!(y_tick_label(value), label);
    }
    for label in [
        y_scale_coefficient(-0.012346, None),
        y_scale_coefficient(-99.123456, None),
        y_scale_coefficient(-4.9407e-15, Some(-14)),
        y_scale_coefficient(-f64::MAX, Some(308)),
    ] {
        assert!(label.bytes().filter(u8::is_ascii_digit).count() <= 5);
        assert!(label.len() as f32 * 6.5 + Y_TICK_WIDTH + 2. * Y_LABEL_INSET <= Y_LANE_WIDTH);
    }
    assert_eq!(y_scale_coefficient(-0.012346, None), "-0.0123");
    assert_eq!(y_gutters(1), (Y_LANE_WIDTH, 0.));
    assert_eq!(y_gutters(4), (112., 112.));
}

#[test]
fn legend_names_keep_normal_labels_and_bound_only_long_names() {
    for name in [
        "ALGO4 · HRV confidence  Y1",
        "ALGO5 · RRI count  Y2",
        "通道 1 · 信号幅值  Y1",
    ] {
        assert_eq!(compact_trace_name(name, 36), name);
    }
    let long = "这是一个非常长的信号通道名称专门用于测试显示宽度与可读性".repeat(4);
    let compact = compact_trace_name(&long, 36);
    assert_eq!(compact.chars().count(), 36);
    assert!(compact.ends_with('…'));
    assert_eq!(compact_trace_name(&long, 0), "");
    assert_eq!(compact_trace_name(&long, 1), "…");
}

#[test]
fn scientific_y_axes_share_one_exponent_with_non_overlapping_header() {
    assert_eq!(y_exponent_label(28), "e+28");
    assert_eq!(y_exponent_label(-12), "e-12");
    let ticks = [-f64::MAX, -3.1e307, 0., 3.1e307, f64::MAX];
    let power = y_scale_exponent(&ticks);
    assert_eq!(power, Some(308));
    assert_eq!(
        ticks.map(|v| y_scale_coefficient(v, power)),
        ["-1.7977", "-0.31", "0", "0.31", "1.7977"]
    );
    let sub = f64::from_bits(1);
    assert_eq!(y_scale_exponent(&[sub; 5]), Some(-324));
    assert_eq!(y_scale_coefficient(-sub, Some(-324)), "-4.9407");
    assert_eq!(y_scale_coefficient(-0., power), "0");
    assert_eq!(y_scale_exponent(&[10.; 5]), None);
    assert_eq!(y_scale_coefficient(10., None), "10");
    assert!(std::hint::black_box(Y_MULTIPLIER_TOP) >= AXIS_LINE_HEIGHT * 1.5);
}

fn visible_y_axes(chart: &Chart) -> usize {
    let visible = chart.lines.iter().filter(|line| line.visible);
    if chart.shared || chart.fixed.is_some() {
        return usize::from(visible.count() > 0);
    }
    let mut groups = [(false, 0); MAX_TRACES];
    let mut count = 0;
    for line in visible {
        let key = chart
            .y_group(line.col)
            .map_or((false, line.col), |group| (true, group));
        if !groups[..count].contains(&key) && count < groups.len() {
            groups[count] = key;
            count += 1;
        }
    }
    count
}

fn y_gutters(axes: usize) -> (f32, f32) {
    (
        axes.div_ceil(2) as f32 * Y_LANE_WIDTH,
        (axes / 2) as f32 * Y_LANE_WIDTH,
    )
}

fn plot_frame(
    d: &Document,
    id: usize,
    w: &PlotWorkspace,
    style: ChartStyle<'_>,
    en: bool,
    cx: &mut Cx<'_>,
) -> gpui_kit::Div {
    let t = style.tokens;
    let c = &d.charts[id];
    let (lo, hi) = zoom_preview_range(d, c, id, w);
    let mut left = div().flex();
    let mut right = div().flex();
    let scales = if d.is_indexed() {
        match indexed::window(w, d, c, (lo, hi), false) {
            indexed::QueryState::Ready(windows) => y_axes_from_bounds(
                c,
                t,
                d.ordered_lines(c)
                    .into_iter()
                    .filter(|line| line.visible)
                    .map(|line| {
                        let stats = c
                            .lines
                            .iter()
                            .filter(|l| l.visible)
                            .zip(windows.iter())
                            .find(|(l, _)| l.col == line.col)
                            .map(|(_, v)| v.stats);
                        (line.col, stats.filter(|s| s.n > 0).map(|s| (s.min, s.max)))
                    }),
            ),
            _ => y_axes_from_bounds(
                c,
                t,
                d.ordered_lines(c)
                    .into_iter()
                    .filter(|l| l.visible)
                    .map(|l| (l.col, None)),
            ),
        }
    } else {
        y_axes(
            &d.data,
            c,
            t,
            (lo, hi),
            d.ordered_lines(c).into_iter().map(|line| line.col),
        )
    };
    let slots = d
        .charts
        .iter()
        .map(visible_y_axes)
        .max()
        .unwrap_or_default();
    let (left_width, right_width) = y_gutters(slots.max(scales.len()));
    left = left.flex_none().w(px(left_width)).justify_end();
    right = right.flex_none().w(px(right_width)).justify_start();
    let show_multiplier = scales
        .iter()
        .any(|(_, axis, _)| axis.is_some_and(|axis| y_scale_exponent(&axis.ticks()).is_some()));
    let reading_axis = scales
        .iter()
        .find_map(|(_, axis, active)| if *active { *axis } else { None })
        .or_else(|| scales.iter().find_map(|(_, axis, _)| *axis));
    // Reverse the left lanes so Y1 is closest to the canvas, as is Y2 on the right.
    for (i, (color, axis, active)) in scales.iter().copied().enumerate().rev() {
        if i % 2 == 0 {
            left = left.child(scale_labels(axis, c, color, true, active))
        }
    }
    for (_, (color, axis, active)) in scales.into_iter().enumerate().filter(|(i, _)| i % 2 != 0) {
        right = right.child(scale_labels(axis, c, color, false, active));
    }
    let mut ticks = div()
        .relative()
        .w_full()
        .h(px(AXIS_LINE_HEIGHT))
        .overflow_hidden()
        .text_size(px(AXIS_TEXT_SIZE))
        .line_height(px(AXIS_LINE_HEIGHT))
        .text_color(rgb(t.ink_muted));
    let positions = x_ticks(d.axis(), (lo, hi));
    for (k, &(x, _)) in positions.iter().enumerate() {
        let (left, width) = tick_slot(&positions, k);
        let label = div()
            .absolute()
            .left(gpui_kit::relative(left))
            .w(gpui_kit::relative(width))
            .truncate()
            .child(zoned_tick_label(d.axis(), x, style.zone));
        ticks = ticks.child(if k == 0 {
            label
        } else if k + 1 == positions.len() {
            label.text_right()
        } else {
            label.text_center()
        });
    }
    let center = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(chart_canvas(d, id, style, false, w, reading_axis, en, cx))
        .child(ticks);
    let overview = div()
        .flex()
        .flex_col()
        .w_full()
        .text_size(px(AXIS_TEXT_SIZE))
        .text_color(rgb(t.ink_muted))
        .child(
            div()
                .flex()
                .w_full()
                .px_0()
                .pl(px(left_width))
                .pr(px(right_width))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(chart_canvas(d, id, style, true, w, None, en, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .gap(px(space::SM))
                .pl(px(left_width))
                .pr(px(right_width))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(if en { "Extent" } else { "全域" }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .child(zoned_tick_label(d.axis(), d.extent().1, style.zone)),
                ),
        );
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(space::XS))
        .child(
            div()
                .flex()
                .w_full()
                .when(show_multiplier, |row| row.pt(px(Y_MULTIPLIER_INSET)))
                .child(left)
                .child(center)
                .child(right),
        )
        .when(c.overview_visible, |root| root.child(overview))
}
fn axis_unit<'a>(d: &'a Document, c: &Chart) -> Option<&'a str> {
    if d.source.is_some() {
        let unit = live_unit(d, c.lines.first()?.col)?;
        return c
            .lines
            .iter()
            .all(|line| live_unit(d, line.col) == Some(unit))
            .then_some(unit);
    }
    if c.compatible(d.metadata()) {
        return d.names()[c.lines[0].col]
            .strip_suffix(']')?
            .rsplit_once('[')
            .map(|(_, v)| v.trim());
    }
    if d.is_example && !c.lines.is_empty() {
        if c.lines.iter().all(|line| {
            matches!(
                d.names()[line.col].as_str(),
                "IR" | "Red" | "Green" | "Blue"
            )
        }) {
            return Some("ADC");
        }
        if c.lines
            .iter()
            .all(|line| matches!(d.names()[line.col].as_str(), "AccX" | "AccY" | "AccZ"))
        {
            return Some("g");
        }
    }
    None
}
fn offset_description(number: usize, name: &str, axis: &Axis, delta: i64, en: bool) -> String {
    let amount = axis.amount(delta);
    let unit = unit(axis, en);
    let mut description = if en {
        format!("Fig. {number} · {name} · X offset: {amount} {unit}")
    } else {
        format!("图 {number} · {name} · X 偏移：{amount} {unit}")
    };
    if let Axis::Regular { hz } | Axis::Frames { fps: hz, .. } = axis {
        description.push_str(&format!(" ({} ms)", concise(delta as f64 * 1000. / hz)));
    }
    description
}

const ANALYSIS_TRACE_WIDTH: f32 = space::XXL * 3. + space::SM;
const ANALYSIS_AXIS_WIDTH: f32 = space::XL * 2.;
const ANALYSIS_OFFSET_WIDTH: f32 = space::XXL * 2. + space::SM;
const ANALYSIS_STAT_WIDTH: f32 = control::FORM * 2. + space::XS;
const ANALYSIS_READ_WIDTH: f32 = TOOLBAR_HEIGHT;
const ANALYSIS_INPUT_HEIGHT: f32 = control::ICON_COMPACT;
const ANALYSIS_MIN_WIDTH: f32 = ANALYSIS_TRACE_WIDTH
    + ANALYSIS_AXIS_WIDTH
    + ANALYSIS_OFFSET_WIDTH
    + ANALYSIS_STAT_WIDTH * 4.
    + TOOLBAR_HEIGHT
    + ANALYSIS_READ_WIDTH
    + space::SM * 8.;

fn analysis_stats_cells(stats: Stats, en: bool) -> [(&'static str, String); 4] {
    let [_, min, max, avg, diff] = metric_cells(stats, en);
    [max, min, avg, diff]
}
fn analysis_row() -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .flex_none()
        .gap(px(space::SM))
}
fn analysis_cell(width: f32, right: bool, body: impl IntoElement) -> gpui_kit::Div {
    let cell = div()
        .w(px(width))
        .flex_none()
        .px(px(space::XS))
        .truncate()
        .child(body);
    if right {
        cell.text_right()
    } else {
        cell.text_center()
    }
}

fn render_chart(
    id: usize,
    d: &Document,
    w: &PlotWorkspace,
    style: ChartStyle<'_>,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let t = style.tokens;
    let c = &d.charts[id];
    let prefix = format!("chart-{id}");
    let axis = d.axis();
    let algo_waiting = if let Axis::Frames { function_id, .. } = d.axis() {
        let key_prefix = format!("f{function_id}.algo[");
        let mut visible = c.lines.iter().filter(|line| line.visible).peekable();
        visible.peek().is_some()
            && visible.all(|line| {
                d.names()[line.col].starts_with(&key_prefix)
                    && d.data.values[line.col].iter().all(Option::is_none)
            })
    } else {
        false
    };
    let full_title = title_for_chart(d, id, en);
    let title = div()
        .min_w_0()
        .max_w_full()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .text_sm()
        .child(full_title.clone());
    let title = if algo_waiting {
        title
            .id(format!("{prefix}-title"))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(if en {
                    "No algorithm results in the current buffer."
                } else {
                    "当前缓冲区还没有收到算法结果。"
                })
                .build(window, cx)
            })
            .into_any_element()
    } else {
        title
            .id(format!("{prefix}-title"))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full_title.clone()).build(window, cx)
            })
            .into_any_element()
    };
    let chart_channels = choices::channels(d, c, Some(id), en, cx);
    let mut header = plot_toolbar()
        .pb(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(
            pinned_plot_heading(title)
                .child(choices::height(
                    c,
                    w.pane.active,
                    choices::HeightTarget::Chart(c.number),
                    en,
                    cx,
                ))
                .child(div().flex_none().child(chart_channels)),
        )
        .child(plot_icon(
            &format!("{prefix}-more"),
            IconId::Pulse,
            if en { "Analysis" } else { "分析" },
            Some(c.tools),
            t.accent,
            cx,
            move |w, _, _| {
                w.pane.editor = None;
                w.pane.fixed_editor = None;
                w.pane.error = None;
                if let Some(d) = w.current_mut()
                    && let Some(chart) = d.charts.get_mut(id)
                {
                    chart.tools = !chart.tools;
                    chart.offsets = false;
                    chart.configure = false;
                }
            },
        ));
    if d.charts.len() > 1 || matches!(axis, Axis::Frames { .. }) {
        header = header.child(
            action_group()
                .pl(px(space::XS))
                .border_l_1()
                .border_color(rgb(t.line))
                .child(plot_icon(
                    &format!("{prefix}-remove"),
                    IconId::Clear,
                    if en { "Remove" } else { "移除" },
                    None,
                    t.accent,
                    cx,
                    move |w, _, _| {
                        w.pane.editor = None;
                        w.pane.error = None;
                        w.pane.drag = None;
                        w.pane.fixed_editor = None;
                        if let Some(doc) = w.current_mut()
                            && (doc.charts.len() > 1 || matches!(doc.axis(), Axis::Frames { .. }))
                            && id < doc.charts.len()
                        {
                            doc.charts.remove(id);
                            doc.output = None;
                        }
                    },
                )),
        );
    }
    let mut body = card(t).px(px(space::SM)).py(px(space::SM)).child(header);
    if let Some(draft) = w
        .pane
        .fixed_editor
        .as_ref()
        .filter(|d| d.owns(w.pane.active, id))
    {
        body = body.child(draft.panel(t, en, cx));
    }
    if c.configure {
        if let Some((old, new)) = c.replacement {
            let mut choose = row().gap(px(space::XS)).child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(add_chart::preview(d, c, old, new, en)),
            );
            choose = choose.child(choices::replacement(d, c, id, old, new, en, cx));
            body = body.child(
                choose
                    .child(div().flex_1())
                    .child(button(
                        &format!("{prefix}-leave-swap"),
                        if en { "Cancel" } else { "取消" },
                        cx,
                        move |w, _, _| {
                            if let Some(doc) = w.current_mut() {
                                doc.charts[id].replacement = None;
                            }
                        },
                    ))
                    .child(
                        button(
                            &format!("{prefix}-apply-swap"),
                            if en { "Apply" } else { "应用配置" },
                            cx,
                            move |w, _, _| {
                                w.pane.editor = None;
                                w.pane.error = None;
                                if let Some(doc) = w.current_mut() {
                                    let count = doc.names().len();
                                    if doc.charts[id].apply_replacement(count) {
                                        doc.charts[id].configure = false;
                                        doc.output = None;
                                    }
                                }
                            },
                        )
                        .primary(),
                    ),
            );
        } else {
            body = body.child(add_chart::assignments(d, c, Some(id), t, en, cx));
        }
        if let Some(e) = &c.error {
            body = body.child(div().text_color(rgb(t.danger)).child(label(status(e, en))))
        }
    }
    let mut actions = plot_toolbar();
    let visibility = match (c.lines.iter().any(|l| !l.visible), en) {
        (true, true) => "Show all",
        (true, false) => "全显",
        (false, true) => "Hide all",
        (false, false) => "全隐",
    };
    actions = actions.child(button(
        &format!("{prefix}-visibility"),
        visibility,
        cx,
        move |w, _, _| {
            if let Some(doc) = w.current_mut() {
                doc.charts[id].cycle_visibility();
            }
        },
    ));
    actions = actions.child(button(
        &format!("{prefix}-png"),
        if en { "Save PNG" } else { "保存 PNG" },
        cx,
        move |w, window, cx| {
            let Some(d) = w.current() else { return };
            let frame = if d.is_indexed() {
                let c = &d.charts[id];
                match indexed::window(w, d, c, c.range, false) {
                    indexed::QueryState::Ready(windows) => Snapshot::capture_projected(
                        c,
                        t,
                        project_windows(
                            c,
                            t,
                            false,
                            c.range,
                            c.lines
                                .iter()
                                .filter(|line| line.visible)
                                .zip(windows.iter()),
                        ),
                    ),
                    indexed::QueryState::Pending => Err("CSV view is still loading".into()),
                    indexed::QueryState::Error(error) => Err(error.to_owned()),
                }
            } else if let Some(snapshot) = d.dashboard_snapshot.as_ref() {
                let c = &d.charts[id];
                Snapshot::capture_projected(
                    c,
                    t,
                    board::project_snapshot(&d.data, snapshot, c, t, false),
                )
            } else {
                Snapshot::capture(&d.data, &d.charts[id], t)
            };
            match frame {
                Ok(snapshot) => w.save(Export::Png(snapshot), window.window_handle(), cx),
                Err(e) => {
                    defer_plot_failure(cx, window.window_handle(), e);
                }
            }
        },
    ));
    if c.tools {
        let include = if en {
            "Include statistics in CSV"
        } else {
            "CSV 导出包含统计"
        };
        actions = actions.child(
            button(
                &format!("{prefix}-preview-csv"),
                if en {
                    "Chart CSV preview"
                } else {
                    "整图 CSV 预览"
                },
                cx,
                move |w, window, cx| w.preview_snapshot(id, None, window, cx),
            )
            .disabled(!c.lines.iter().any(|line| line.visible)),
        );
        body = body.child(
            actions.child(choices::axis(d, c, Some(id), en, cx)).child(
                gpui_kit::component::checkbox::Checkbox::new(format!("{prefix}-csv-stats"))
                    .with_size(gpui_kit::component::Size::Large)
                    .min_h(px(crate::ui::design::control::FORM))
                    .items_center()
                    .label(include)
                    .checked(d.include_stats)
                    .on_change(pane::listen(cx, |app, _, _, cx| {
                        if let Some(doc) = app.plot_workspace.current_mut() {
                            doc.include_stats = !doc.include_stats;
                            doc.output = None;
                        }
                        cx.notify();
                    })),
            ),
        );
    }
    let analysis = c.tools || c.offsets;
    let group_key = |col| {
        if c.shared || c.fixed.is_some() {
            (true, c.lines.first().map_or(col, |line| line.col))
        } else {
            c.y_group(col).map_or((false, col), |key| (true, key))
        }
    };
    let lines = d.ordered_lines(c);
    let mut axes = Vec::new();
    for line in lines.iter().copied() {
        let key = group_key(line.col);
        if !axes.iter().any(|&(existing, _)| existing == key) {
            axes.push((key, line.col));
        }
    }
    let mut legend = div()
        .flex()
        .flex_col()
        .gap(px(space::XS))
        .w_full()
        .text_size(px(METRIC_TEXT_SIZE));
    let mut table = div()
        .flex()
        .flex_col()
        .gap(px(space::XXS))
        .flex_none()
        .w(px(ANALYSIS_MIN_WIDTH));
    let mut inline_legend = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .w_full()
        .min_w_0()
        .gap(px(space::XS));
    if analysis {
        let headers = analysis_stats_cells(Stats::default(), en);
        let mut columns = analysis_row()
            .text_color(rgb(t.ink_muted))
            .child(analysis_cell(
                ANALYSIS_READ_WIDTH,
                false,
                if en { "Read" } else { "读" },
            ))
            .child(analysis_cell(
                ANALYSIS_TRACE_WIDTH,
                false,
                if en { "Trace" } else { "曲线" },
            ))
            .child(analysis_cell(ANALYSIS_AXIS_WIDTH, false, "Y"))
            .child(analysis_cell(ANALYSIS_OFFSET_WIDTH, false, "X"));
        for (caption, _) in headers {
            columns = columns.child(analysis_cell(ANALYSIS_STAT_WIDTH, true, caption));
        }
        table = table.child(columns.child(div().w(px(TOOLBAR_HEIGHT)).flex_none()));
    }
    // The choice belongs to one trace, not every member of its group.
    // Projection looks up the chosen trace's actual axis after grouping.
    let reading_col = c
        .read_y_col
        .filter(|&col| lines.iter().any(|line| line.visible && line.col == col))
        .or_else(|| lines.iter().find(|line| line.visible).map(|line| line.col));
    if let Some(range) = c.selection {
        legend = legend.child(
            div()
                .text_color(rgb(t.accent))
                .child(selection_caption(axis, range, en)),
        );
    }
    for (series, line) in lines.into_iter().enumerate() {
        let col = line.col;
        let tag = format!("{prefix}-{col}");
        let key = group_key(col);
        let group_index = axes.iter().position(|&(g, _)| g == key).unwrap_or(0);
        let name = document_column_label(d, col);
        let color = channel_color(&t, line.color);
        let display_name = if analysis {
            name.clone()
        } else {
            format!("{}  Y{}", compact_trace_name(&name, 36), group_index + 1)
        };
        let trace = Button::new(format!("analysis-{tag}-toggle"))
            .with_size(Size::XSmall)
            .ghost()
            .accessibility_label(name.clone())
            .tooltip(document_column_hint(d, col, en))
            .text_color(rgb(if line.visible { color } else { t.ink_muted }))
            .on_click(pane::listen(cx, move |app, _, _, cx| {
                if let Some(doc) = app.plot_workspace.current_mut()
                    && let Some(l) = doc
                        .charts
                        .get_mut(id)
                        .and_then(|ch| ch.lines.iter_mut().find(|l| l.col == col))
                {
                    l.set_visible(!l.visible);
                    cx.notify();
                }
            }));
        if !analysis {
            inline_legend = inline_legend.child(
                div().flex_none().min_w_0().max_w_full().child(
                    trace
                        .px(px(space::XS))
                        .child(div().min_w_0().truncate().child(display_name)),
                ),
            );
            continue;
        }
        let read_name = if en {
            format!("Read Y: {name}")
        } else {
            format!("读数：{name}")
        };
        let read = gpui_kit::component::radio::Radio::new(format!("{tag}-read"))
            .accessibility_label(read_name.clone())
            .tooltip(read_name)
            .checked(reading_col == Some(col))
            .disabled(!line.visible)
            .on_change(pane::listen(cx, move |app, checked: &bool, _, cx| {
                if *checked
                    && let Some(chart) = app
                        .plot_workspace
                        .current_mut()
                        .and_then(|doc| doc.charts.get_mut(id))
                    && chart
                        .lines
                        .iter()
                        .any(|line| line.visible && line.col == col)
                {
                    chart.read_y_col = Some(col);
                    cx.notify();
                }
            }));
        let mut metric = analysis_row()
            .child(
                div()
                    .flex_none()
                    .w(px(ANALYSIS_READ_WIDTH))
                    .flex()
                    .justify_center()
                    .child(read),
            )
            .child(
                trace
                    .w(px(ANALYSIS_TRACE_WIDTH))
                    .justify_center()
                    .px(px(space::XS))
                    .child(div().min_w_0().truncate().child(display_name)),
            );
        if analysis {
            let independent = if en { "Own" } else { "独立" };
            let mut options = vec![(independent.to_string(), c.y_group(col).is_none(), false)];
            options.extend(
                axes.iter()
                    .enumerate()
                    .map(|(i, (g, _))| (format!("Y{}", i + 1), *g == key, false)),
            );
            let axis_groups = axes.clone();
            let group = choices::single(
                Button::new(format!("{tag}-y-group"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .w(px(ANALYSIS_AXIS_WIDTH))
                    .h(px(ANALYSIS_INPUT_HEIGHT))
                    .label(format!("Y{}", group_index + 1))
                    .tooltip(if en { "Y axis group" } else { "Y 轴组" }),
                options,
                cx,
                move |w, selected| {
                    let Some(ch) = w.current_mut().and_then(|doc| doc.charts.get_mut(id)) else {
                        return;
                    };
                    if selected == 0 {
                        ch.set_y_group(col, None);
                    } else if let Some(&((explicit, group), rep)) = axis_groups.get(selected - 1) {
                        if !explicit && rep == col {
                            return;
                        }
                        let existing = ch.y_group(rep);
                        let group = if explicit {
                            group
                        } else {
                            existing.unwrap_or(rep)
                        };
                        if !explicit && existing.is_none() {
                            ch.set_y_group(rep, Some(group));
                        }
                        ch.set_y_group(col, Some(group));
                    }
                },
            );
            let description = offset_description(c.number, &name, axis, line.delta, en);
            let offset = if w.pane.editor.is_some_and(|e| e.chart == id && e.col == col) {
                div()
                    .w(px(ANALYSIS_OFFSET_WIDTH))
                    .flex_none()
                    .capture_key_down(pane::listen(cx, move |app, e: &KeyDownEvent, win, cx| {
                        let w = &mut app.plot_workspace;
                        let Some(edit) = w.pane.editor else { return };
                        match e.keystroke.key.as_str() {
                            "up" | "down" => {
                                let n = if e.keystroke.key == "up" { 1 } else { -1 };
                                w.bump(
                                    id,
                                    col,
                                    n * if e.keystroke.modifiers.shift { 10 } else { 1 },
                                    win,
                                    cx,
                                );
                            }
                            "escape" => {
                                if let Some(l) = w.current_mut().and_then(|doc| {
                                    doc.charts
                                        .get_mut(id)
                                        .and_then(|ch| ch.lines.iter_mut().find(|l| l.col == col))
                                }) {
                                    l.set_delta(edit.original);
                                }
                                w.pane.editor = None;
                                w.pane.error = None;
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(Styled::h(
                        crate::ui::input_surface(Input::new(&w.pane.offset))
                            .aria_label(description.clone())
                            .with_size(Size::XSmall)
                            .text_center(),
                        px(ANALYSIS_INPUT_HEIGHT),
                    ))
                    .into_any_element()
            } else {
                button(
                    &format!("{tag}-edit"),
                    axis.amount(line.delta),
                    cx,
                    move |w, win, cx| {
                        w.begin_edit(id, col, win, cx);
                    },
                )
                .w(px(ANALYSIS_OFFSET_WIDTH))
                .h(px(ANALYSIS_INPUT_HEIGHT))
                .accessibility_label(description.clone())
                .tooltip(description)
                .into_any_element()
            };
            let offset = div().flex_none().w(px(ANALYSIS_OFFSET_WIDTH)).child(offset);
            let offset = crate::plot_smoke::offset_probe(offset, id, series);
            metric = metric.child(group).child(
                offset
                    .id(format!("{tag}-offset-wheel"))
                    .on_scroll(offset_wheel(id, col, cx)),
            );
            let (stats, placeholder) = if !line.visible {
                (Some(Stats::default()), "")
            } else if d.is_indexed() {
                match indexed::stats(w, d, c) {
                    indexed::QueryState::Ready(windows) => (
                        c.lines
                            .iter()
                            .filter(|l| l.visible)
                            .zip(windows.iter())
                            .find(|(l, _)| l.col == line.col)
                            .map(|(_, v)| v.stats),
                        "",
                    ),
                    indexed::QueryState::Pending => (None, "..."),
                    indexed::QueryState::Error(_) => (None, "!"),
                }
            } else {
                (
                    Some(
                        d.data
                            .window(line.col, c.selection.unwrap_or(c.range), line.delta)
                            .stats,
                    ),
                    "",
                )
            };
            for (_, value) in analysis_stats_cells(stats.unwrap_or_default(), en) {
                metric = metric.child(analysis_cell(
                    ANALYSIS_STAT_WIDTH,
                    true,
                    if stats.is_some() {
                        value
                    } else {
                        placeholder.to_owned()
                    },
                ));
            }
        }
        if analysis {
            metric = metric.child(choices::single_in(
                Button::new(format!("{tag}-actions"))
                    .ghost()
                    .xsmall()
                    .w(px(TOOLBAR_HEIGHT))
                    .accessibility_label(if en { "More" } else { "更多" })
                    .tooltip(if en { "More" } else { "更多" })
                    .child(Icon::new(IconId::More).size(px(COMPACT_GLYPH))),
                vec![
                    (
                        (if en { "Solo" } else { "单显" }).into(),
                        false,
                        c.lines.len() <= 1,
                    ),
                    (
                        (if en { "Preview CSV" } else { "CSV 预览" }).into(),
                        false,
                        false,
                    ),
                ],
                cx,
                move |app, action, window, cx| {
                    let w = &mut app.plot_workspace;
                    let Some(doc) = w.current_mut() else { return };
                    let Some(chart) = doc.charts.get_mut(id) else {
                        return;
                    };
                    if action == 0 {
                        chart.solo(col);
                        return;
                    }
                    w.preview_snapshot(id, Some(col), window, cx);
                },
            ));
        }
        table = table.child(metric);
        if let Some(range) = c.selection.filter(|_| line.visible) {
            table = table.child(div().text_color(rgb(t.accent)).child(if d.is_indexed() {
                match indexed::measurement(w, d, c, line.col) {
                    indexed::QueryState::Ready(value) => measurement_label(
                        d,
                        c,
                        line,
                        value.map(concise).unwrap_or_else(|| "\u{2014}".into()),
                    ),
                    indexed::QueryState::Pending => "...".into(),
                    indexed::QueryState::Error(_) => "!".into(),
                }
            } else {
                measurement(d, c, line, range)
            }));
        }
    }
    if analysis {
        legend = legend.child(
            div()
                .id(format!("{prefix}-analysis-grid"))
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .child(
                    // Equal spacers collapse instead of hiding the left edge on narrow screens.
                    div()
                        .flex()
                        .w_full()
                        .child(div().flex_1().min_w_0())
                        .child(table)
                        .child(div().flex_1().min_w_0()),
                ),
        );
    } else {
        legend = legend.child(inline_legend);
    }
    body.child(legend)
        .child(plot_frame(d, id, w, style, en, cx))
        .into_any_element()
}
pub fn render(context: &PageContext<'_>, w: &PlotWorkspace, cx: &mut Cx<'_>) -> AnyElement {
    let content = render_content(context, w, cx);
    let importing = w.pane.confirming_csv
        || w.pane.import_owner == Some(w.pane.active)
        || (w.pane.active != 0 && w.pane.entry == SourcePage::Csv);
    let t = context.tokens;
    let en = context.language == janus_services::Language::English;
    if importing {
        div()
            .relative()
            .size_full()
            .child(content)
            .child(csv_dialog::dialog(w, t, en, cx))
            .into_any_element()
    } else if let Some(snapshot) = w.current().and_then(|doc| doc.output.as_ref()) {
        div()
            .relative()
            .size_full()
            .child(content)
            .child(csv_snapshot::dialog(w, snapshot, t, en, cx))
            .into_any_element()
    } else {
        content
    }
}

fn render_content(context: &PageContext<'_>, w: &PlotWorkspace, cx: &mut Cx<'_>) -> AnyElement {
    let t = context.tokens;
    let en = context.language == janus_services::Language::English;
    let mut root = div()
        .id(if w.current().is_some_and(|doc| doc.draft.is_some()) {
            "plot-draft-scroll"
        } else if w.current().is_some() {
            "plot-scroll"
        } else {
            "plot-source-scroll"
        })
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .px(px(if w.current().is_some() {
            space::SM
        } else {
            space::MD
        }))
        .py(px(space::SM))
        .text_color(rgb(t.ink));
    let Some(d) = w.current() else {
        return root
            .child(source_page(w, t, en, context.mock(), cx))
            .into_any_element();
    };
    if d.sample_count() == 0 {
        return root.into_any_element();
    }
    if d.is_indexed() {
        indexed::ensure_visible(w, cx);
    }
    let utc = context.preferences.applied().utc;
    let zone = if utc || !matches!(d.axis(), Axis::Time { unix: true, .. }) {
        jiff::tz::TimeZone::UTC
    } else {
        janus_core::time::system_zone()
    };
    let chart_style = ChartStyle {
        tokens: t,
        zone: &zone,
    };
    let function = w.functions.get(&w.pane.active);
    let source_picker = if w.pane.active == LIVE_TAB
        && function.is_none()
        && let Some(binding) = &w.uart
    {
        hardware::selector(binding, en, cx)
    } else {
        None
    };
    let identity = w
        .toolbar_identity(d, en)
        .unwrap_or_else(|| if en { "Plot".into() } else { "绘图".into() });
    let title = div()
        .id("plot-source-identity")
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .text_sm()
        .child(identity.clone())
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(identity.clone()).build(window, cx)
        });
    let add = plot_icon(
        "add-chart",
        IconId::Add,
        if en { "Add chart" } else { "加图" },
        None,
        t.accent,
        cx,
        |w, window, cx| {
            w.pane.editor = None;
            w.pane.fixed_editor = None;
            w.pane.error = None;
            if let Some(doc) = w.current_mut()
                && !add_chart::append_empty(doc)
            {
                if let Some(error) = doc.notice.take() {
                    defer_plot_failure(cx, window.window_handle(), error);
                }
            }
        },
    );
    let add = crate::plot_smoke::probe(
        div().flex_none().child(add),
        crate::plot_smoke::Control::Add,
        0,
    );
    let mut header = plot_toolbar()
        .pb(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(
            pinned_plot_heading(title)
                .child(choices::frequency(d, w, en, cx))
                .child(add),
        );
    if let Some(picker) = source_picker {
        header = header.child(picker);
    }
    header = header
        .child(plot_icon(
            "open-file",
            IconId::OpenFolder,
            if en { "Open CSV" } else { "打开 CSV" },
            None,
            t.accent,
            cx,
            move |w, win, cx| w.choose_csv(en, win, cx),
        ))
        .child(plot_icon(
            "switch-source",
            IconId::Protocols,
            if en { "Sources" } else { "数据源" },
            None,
            t.accent,
            cx,
            |w, _, _| w.show_sources(),
        ));
    if let Some(source) = &d.source {
        header = header.child(choices::binding_details(source, en));
    }
    if w.pane.active == LIVE_TAB
        && w.parity_sources.is_none()
        && let Some(source) = d.source.as_ref()
        && let Some(target) = protocol_source::binding_target(source)
    {
        let expected = source.clone();
        let action = match (d.stale, en) {
            (true, true) => "Review binding",
            (true, false) => "核对绑定",
            (false, true) => "View binding",
            (false, false) => "查看绑定",
        };
        header = header.child(
            plot_icon_button("plot-live-review-source", IconId::Info, action).on_click(
                pane::listen(cx, move |app, _, _, cx| {
                    let workspace = &app.plot_workspace;
                    if workspace.pane.active == LIVE_TAB
                        && workspace.current().and_then(|doc| doc.source.as_ref())
                            == Some(&expected)
                        && app.protocol_panel.inspect_from_plot(target)
                    {
                        app.goto(crate::Route::Protocols);
                        if let Some(primary) = app.plot_workspace.dock.primary {
                            pane::activate(primary, cx, app.layout_probe.is_none());
                        }
                        cx.notify();
                    }
                }),
            ),
        );
    }
    if !d.stale
        && (w.pane.active == LIVE_TAB
            || function.is_some()
            || w.device_waves.contains_key(&w.pane.active))
    {
        let (action, hint) = match (d.paused, en) {
            (true, true) => ("Resume", "Resume at the newest buffered sample"),
            (true, false) => ("继续", "恢复到最新缓存样本"),
            (false, true) => ("Pause", "Freeze the view while buffering incoming samples"),
            (false, false) => ("暂停", "冻结当前视图，继续缓存新样本"),
        };
        let pause = plot_icon(
            "pause",
            if d.paused {
                IconId::Resume
            } else {
                IconId::Pause
            },
            action,
            Some(d.paused),
            t.accent,
            cx,
            |w, _, _| {
                let tab = w.pane.active;
                if let Some(wave) = w.device_waves.get_mut(&tab) {
                    if let Some((_, doc)) = w.csv.documents.get_mut(&tab) {
                        wave.toggle_pause(doc);
                    }
                } else if let Some(doc) = w.current_mut() {
                    doc.toggle_live_pause();
                }
            },
        )
        .tooltip(hint);
        header = header.child(crate::plot_smoke::probe(
            div().flex_none().child(pause),
            crate::plot_smoke::Control::Pause,
            0,
        ));
        if !d.follow && !d.paused {
            header = header.child(plot_icon(
                "follow",
                IconId::Latest,
                if en { "Follow latest" } else { "跟随最新" },
                None,
                t.accent,
                cx,
                |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.latest();
                    }
                },
            ));
        }
    }
    if d.import.is_some() {
        header = header.child(plot_icon(
            "edit-csv-options",
            IconId::Settings,
            if en { "CSV settings" } else { "导入设置" },
            None,
            t.accent,
            cx,
            |w, win, cx| w.edit_draft(1, win, cx),
        ));
    }
    if let Some(selection) = &d.segment {
        let text = if en {
            format!(
                "Segment {}/{}",
                selection.part + 1,
                selection.source.segments.len()
            )
        } else {
            format!(
                "分段 {}/{}",
                selection.part + 1,
                selection.source.segments.len()
            )
        };
        header = header.child(button("csv-segment-select", text, cx, |w, win, cx| {
            w.edit_draft(2, win, cx);
        }));
    }
    let mut playback = plot_toolbar();
    if w.csv.documents.contains_key(&w.pane.active) && d.time_base().is_some() {
        header = header.child(plot_icon(
            "playback-toggle",
            IconId::Resume,
            if en { "Playback" } else { "回放" },
            Some(d.playback_tools),
            t.accent,
            cx,
            |w, _, _| {
                if let Some(doc) = w.current_mut() {
                    doc.playback_tools = !doc.playback_tools;
                }
            },
        ));
        playback = playback
            .child(choices::speed(d.speed, w.pane.active, en, cx))
            .child(label(format!("{:.2} s", d.elapsed)))
            .child(plot_icon(
                "seek-back",
                IconId::History,
                if en { "Back 1 s" } else { "后退 1 秒" },
                None,
                t.accent,
                cx,
                |w, _, _| {
                    if let Some(d) = w.current_mut() {
                        d.seek(d.elapsed - 1.);
                    }
                },
            ))
            .child(plot_icon(
                "seek-forward",
                IconId::Right,
                if en { "Forward 1 s" } else { "前进 1 秒" },
                None,
                t.accent,
                cx,
                |w, _, _| {
                    if let Some(d) = w.current_mut() {
                        d.seek(d.elapsed + 1.);
                    }
                },
            ))
            .child(plot_icon(
                "play",
                if d.running {
                    IconId::Pause
                } else {
                    IconId::Resume
                },
                match (d.running, en) {
                    (true, true) => "Pause",
                    (true, false) => "暂停",
                    (false, true) => "Play",
                    (false, false) => "回放",
                },
                Some(d.running),
                t.accent,
                cx,
                |w, _, cx| w.play(cx),
            ))
            .child(plot_icon(
                "stop",
                IconId::RecordStop,
                if en { "Stop" } else { "停止" },
                None,
                t.accent,
                cx,
                |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.stop();
                    }
                },
            ))
            .child(plot_icon(
                "loop",
                IconId::Loopback,
                if en { "Loop" } else { "循环" },
                Some(d.repeat),
                t.accent,
                cx,
                |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.repeat = !doc.repeat;
                    }
                },
            ));
    }
    let zooming = !d.charts.is_empty() && d.charts.iter().all(|chart| chart.box_zoom);
    if !d.charts.is_empty() {
        let target = zoom_target(w, d);
        let show = d.charts.iter().any(|chart| chart.overview_visible);
        header = header
            .child(plot_icon(
                "workspace-zoom",
                IconId::Zoom,
                if en { "Box zoom" } else { "框选" },
                Some(zooming),
                t.accent,
                cx,
                move |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        for chart in &mut doc.charts {
                            chart.box_zoom = !zooming;
                        }
                    }
                },
            ))
            .child(
                plot_icon(
                    "workspace-undo",
                    IconId::History,
                    if en { "Undo zoom" } else { "撤销缩放" },
                    None,
                    t.accent,
                    cx,
                    |w, _, _| {
                        let Some(chart) = w
                            .current()
                            .filter(|d| !d.charts.is_empty())
                            .map(|d| zoom_target(w, d))
                        else {
                            return;
                        };
                        if let Some(doc) = w.current_mut() {
                            doc.undo(chart);
                        }
                    },
                )
                .disabled(d.charts[target].history.is_empty()),
            )
            .child(plot_icon(
                "workspace-reset",
                IconId::WindowMaximize,
                if en { "Full range" } else { "全范围" },
                None,
                t.accent,
                cx,
                |w, _, _| {
                    let Some(chart) = w
                        .current()
                        .filter(|d| !d.charts.is_empty())
                        .map(|d| zoom_target(w, d))
                    else {
                        return;
                    };
                    if let Some(doc) = w.current_mut() {
                        let (a, b) = doc.extent();
                        doc.navigate(chart, a, b);
                    }
                },
            ))
            .child(plot_icon(
                "workspace-overview",
                IconId::Density,
                if en { "Overview" } else { "缩略轴" },
                Some(show),
                t.accent,
                cx,
                move |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        for chart in &mut doc.charts {
                            chart.overview_visible = !show;
                        }
                    }
                },
            ));
    }
    let link = plot_icon(
        "plot-link",
        if d.linked {
            IconId::Connection
        } else {
            IconId::Disconnect
        },
        if en { "Link X" } else { "联动 X 轴" },
        Some(d.linked),
        t.accent,
        cx,
        move |w, _, _| {
            if let Some(doc) = w.current_mut() {
                let next = !doc.linked;
                doc.set_linked(next);
            }
        },
    );
    header = header.child(crate::plot_smoke::probe(
        div().flex_none().child(link),
        crate::plot_smoke::Control::Link,
        0,
    ));
    for (id, value, name) in [
        (
            "plot-analysis-on",
            true,
            if en { "Analyze all" } else { "全开分析" },
        ),
        (
            "plot-analysis-off",
            false,
            if en { "Close all" } else { "全关分析" },
        ),
    ] {
        header = header.child(plot_icon(
            id,
            if value {
                IconId::Pulse
            } else {
                IconId::WindowMinimize
            },
            name,
            Some(!d.charts.is_empty() && d.charts.iter().all(|c| c.tools == value)),
            t.accent,
            cx,
            move |w, _, _| {
                w.pane.editor = None;
                if let Some(doc) = w.current_mut() {
                    for chart in &mut doc.charts {
                        chart.tools = value;
                        chart.offsets = false;
                    }
                }
            },
        ));
    }
    root = root.child(header.w_full().min_w_0());
    if d.playback_tools || d.running {
        root = root.child(playback.flex_none());
    }
    if let Some(msg) = &d.notice {
        root = root.child(label(status(msg, en)));
    }
    if let Some(error) = &w.pane.error {
        root = root.child(
            div()
                .text_color(rgb(t.danger))
                .child(label(status(error, en))),
        );
    }
    if let Some(draft) = &d.draft {
        root = root.child(add_chart::panel(d, draft, w.pane.active, t, en, cx));
    }
    if let Some(f) = function
        && d.charts.is_empty()
    {
        return root
            .child(functions::available(f, t, en, cx))
            .into_any_element();
    }
    if indexed::source_error(w, d).is_some() {
        root = root.child(
            row()
                .child(div().text_color(rgb(t.danger)).child(if en {
                    "CSV source unavailable"
                } else {
                    "CSV 数据源不可用"
                }))
                .child(button(
                    "reload-indexed-source",
                    if en {
                        "Reload CSV"
                    } else {
                        "\u{91CD}\u{65B0}\u{8BFB}\u{53D6} CSV"
                    },
                    cx,
                    |w, win, cx| w.edit_draft(2, win, cx),
                )),
        );
    }
    if d.indexed_preview_pending.is_some() {
        root = root.child(row().child(button(
            "cancel-indexed-preview",
            if en {
                "Cancel CSV preview"
            } else {
                "\u{53D6}\u{6D88} CSV \u{9884}\u{89C8}"
            },
            cx,
            |w, _, _| {
                if let Some(doc) = w.current_mut() {
                    doc.cancel_pending_preview();
                }
            },
        )));
    }
    if d.indexed_save_cancel.is_some() {
        root = root.child(row().child(button(
            "cancel-indexed-export",
            if en {
                "Cancel CSV export"
            } else {
                "\u{53D6}\u{6D88} CSV \u{5BFC}\u{51FA}"
            },
            cx,
            |w, _, _| {
                if let Some(cancel) = w
                    .current_mut()
                    .and_then(|doc| doc.indexed_save_cancel.as_ref())
                {
                    cancel.store(true, Ordering::Release);
                }
            },
        )));
    }
    // Reveal a new chart once, after the ordinary optional toolbar rows.
    root = root.track_scroll(&d.chart_scroll);
    if let Some(index) = d.reveal_chart.take() {
        let prior = 2
            + usize::from(d.playback_tools || d.running)
            + usize::from(d.notice.is_some())
            + usize::from(w.pane.error.is_some())
            + usize::from(indexed::source_error(w, d).is_some())
            + usize::from(d.indexed_preview_pending.is_some())
            + usize::from(d.indexed_save_cancel.is_some());
        d.chart_scroll.scroll_to_item(prior + index);
    }
    for id in 0..d.charts.len() {
        root = root.child(render_chart(id, d, w, chart_style, en, cx));
    }
    root.into_any_element()
}

#[cfg(test)]
mod csv_tab_tests {
    #[test]
    fn example_reuses_edited_tab_without_replacing_other_documents() {
        let mut tabs = CsvTabs::default();
        let defaults = Defaults {
            skip: 0,
            header: false,
            stats: true,
            linked: true,
            window: 30,
        };
        let other = tabs
            .insert(
                "Optical · Demo.csv".into(),
                Import::sample().parse().unwrap(),
            )
            .unwrap();
        let id = tabs.example(defaults).unwrap();
        assert_ne!(id, other);
        let doc = &mut tabs.documents.get_mut(&id).unwrap().1;
        assert!(doc.is_example && doc.show_stats && doc.original_file.is_some());
        assert_eq!(doc.import, Some((2, true)));
        doc.seconds = 17;
        assert_eq!(tabs.example(defaults), Ok(id));
        assert_eq!(tabs.documents[&id].1.seconds, 17);
        assert_eq!(tabs.documents.len(), 2);
        assert!(!tabs.documents[&other].1.is_example);
    }

    use super::*;

    #[test]
    fn toolbar_keeps_the_full_csv_basename_but_never_its_directory() {
        let name = "传感器_实验_2026-08-11_09-35-42_long_session_第二次.csv";
        for prefix in ["", r"F:\private\logs\", "/home/private/"] {
            assert_eq!(csv_display_name(&format!("{prefix}{name}")), Some(name));
        }
        assert_eq!(csv_display_name(""), None);
    }

    #[test]
    fn offsets_are_bounded_by_the_raw_axis_even_after_zoom() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        let col = doc.charts[0].lines[0].col;
        let span = doc.data.x.last().unwrap() - doc.data.x.first().unwrap();
        doc.charts[0].range = (0, 10);
        assert!(PlotWorkspace::apply_offset(&mut doc, 0, col, &span.to_string()).is_ok());
        assert!(PlotWorkspace::apply_offset(&mut doc, 0, col, &(span + 1).to_string()).is_err());
        assert_eq!(doc.charts[0].lines[0].delta, span);
        assert!(PlotWorkspace::apply_offset(&mut doc, 0, col, &(-span).to_string()).is_ok());
    }

    #[test]
    fn source_and_toolbar_share_button_metrics_without_changing_chart_actions() {
        for id in [
            "open-file",
            "picker",
            "switch-source",
            "playback-toggle",
            "workspace-zoom",
            "workspace-reset",
            "add-chart",
            "edit-csv-0",
            "edit-csv-1",
            "edit-csv-2",
            "gh-rate",
        ] {
            assert!(toolbar_control(id));
        }
        assert!(!toolbar_control("chart-1-zoom"));
        assert!(!toolbar_control("chart-2-remove"));
        assert!(!chart_header_control("chart-1-zoom"));
        assert!(!chart_header_control("chart-1-in"));
        assert!(!chart_header_control("chart-1-out"));
        assert!(toolbar_control("workspace-undo"));
        assert!(toolbar_control("workspace-overview"));
        assert!(chart_header_control("chart-2-remove"));
        assert!(!chart_header_control("chart-2-apply-swap"));
    }

    #[test]
    fn offset_wheel_steps_both_ways_and_saturates_at_source_precision() {
        assert_eq!(stepped_offset(0, 1, 1, 12, 1), 1);
        assert_eq!(stepped_offset(0, 1, 1, 12, -1), -1);
        assert_eq!(stepped_offset(8, 1, 1, 12, 10), 12);
        assert_eq!(stepped_offset(-12, 1, 1, 12, -1), -12);
        assert_eq!(stepped_offset(0, 1_000_000, 10_000, 500_001, 1), 500_000);
        assert_eq!(
            stepped_offset(i64::MAX, i64::MAX, 1, i128::MAX, 10),
            i64::MAX
        );
        assert_eq!(stepped_offset(0, 2, 1, 0, 1), 0);
    }

    #[test]
    fn compact_analysis_grid_accounts_for_every_cell_and_gutter() {
        let widths = [
            ANALYSIS_READ_WIDTH,
            ANALYSIS_TRACE_WIDTH,
            ANALYSIS_AXIS_WIDTH,
            ANALYSIS_OFFSET_WIDTH,
            ANALYSIS_STAT_WIDTH,
            ANALYSIS_STAT_WIDTH,
            ANALYSIS_STAT_WIDTH,
            ANALYSIS_STAT_WIDTH,
            TOOLBAR_HEIGHT,
        ];
        assert_eq!(
            ANALYSIS_MIN_WIDTH,
            widths.iter().sum::<f32>() + (widths.len() - 1) as f32 * space::SM
        );
        assert!((ANALYSIS_STAT_WIDTH - 2. * space::XS) >= 9. * 6.6); // e.g. -1.0e-324
        let captions = analysis_stats_cells(Stats::default(), true).map(|(k, _)| k);
        assert_eq!(captions, ["Max", "Min", "Avg", "Diff"]);
    }

    #[test]
    fn csv_parameter_spans_reflow_without_changing_order() {
        assert_eq!(csv_field_spans(200.), [12; 4]);
        assert_eq!(csv_field_spans(400.), [6; 4]);
        assert_eq!(csv_field_spans(800.), [3, 3, 2, 4]);
    }

    #[test]
    fn csv_source_label_is_visible_in_both_languages() {
        assert_eq!(csv_source_label(false), "选择本地CSV文件");
        assert_eq!(csv_source_label(true), "Select a local CSV file");
        let whitelist = include_str!("../../../../../docs/specs/ui-copy-whitelist.md");
        assert!(whitelist.contains(csv_source_label(false)));
        assert!(whitelist.contains(csv_source_label(true)));
    }

    #[test]
    fn status_follows_source_and_current_chart_count() {
        assert_eq!(source_title(SourcePage::Csv, true), "CSV file");
        assert_eq!(source_title(SourcePage::Protocol, false), "已绑定的协议");
        let mut tabs = CsvTabs::default();
        let id = tabs
            .insert("sensor.csv".into(), Import::sample().parse().unwrap())
            .unwrap();
        let (title, doc) = tabs.documents.get_mut(&id).unwrap();
        doc.charts.clear();
        assert!(document_status(title, doc, true).contains("0 charts"));
        let summary = document_status(title, doc, false);
        assert!(summary.contains("600 个采样点"));
        assert!(!summary.contains("RX"));
        doc.stale = true;
        assert!(document_status(title, doc, false).ends_with("已冻结"));
    }

    #[test]
    fn paused_plot_status_does_not_mix_live_and_paused_labels() {
        let mut doc = Document::live();
        doc.paused = true;
        let summary = document_status(&live_source_name(&doc, false), &doc, false);
        assert!(summary.ends_with("已暂停"));
        assert!(!summary.contains("实时"));
        doc.stale = true;
        let summary = document_status(&live_source_name(&doc, true), &doc, true);
        assert!(summary.ends_with("Frozen"));
        assert!(!summary.contains("Paused"));
    }

    #[test]
    fn offset_names_track_the_chart_channel_and_live_value() {
        let axis = Axis::Regular { hz: 100. };
        assert_eq!(
            offset_description(1, "Green", &axis, 8, false),
            "图 1 · Green · X 偏移：8 点 (80 ms)"
        );
        assert_eq!(
            offset_description(2, "Blue", &axis, -8, true),
            "Fig. 2 · Blue · X offset: -8 samples (-80 ms)"
        );
        assert_eq!(
            offset_description(3, "Blue", &Axis::Index, 0, true),
            "Fig. 3 · Blue · X offset: 0 rows"
        );
    }

    #[test]
    fn metric_columns_keep_shared_edges_and_breaks_for_four_traces() {
        let traces = [
            Stats {
                n: 1,
                min: 0.,
                max: 0.,
                mean: 0.,
            },
            Stats {
                n: 123_456_789,
                min: -99.999,
                max: 9999.9,
                mean: 0.123,
            },
            Stats {
                n: 345,
                min: -1.2e-300,
                max: 1.9e110,
                mean: 1.0e101,
            },
            Stats::default(),
        ];
        let grid = MetricGrid::new(123_456_789);
        for en in [true, false] {
            for trace in traces {
                let cells = metric_cells(trace, en);
                // Model the fixed nonshrinking flex items after the trace toggle.
                for available in [320., 880.] {
                    let mut x = 72.;
                    let edges = std::array::from_fn::<_, 5, _>(|i| {
                        let width = grid.width(i);
                        let (caption, value) = &cells[i];
                        let label = if i == 0 { 8. } else { 22. };
                        assert!(!caption.is_empty());
                        assert!(label + value.chars().count() as f32 * 6.6 <= width);
                        if x + width > available {
                            x = 0.;
                        }
                        let left = x;
                        x += width + 8.;
                        (left, left + width)
                    });
                    assert_eq!(edges[0], (72., 142.5));
                    assert_eq!(edges[1], (150.5, 235.));
                    if available == 320. {
                        assert_eq!(edges[2..], [(0., 84.5), (92.5, 177.), (185., 269.5)]);
                    } else {
                        assert_eq!(edges[2..], [(243., 327.5), (335.5, 420.), (428., 512.5)]);
                    }
                }
            }
        }
        let mut details = grid;
        let short = details.detail(traces[0], true);
        let long = details.detail(traces[2], true);
        assert_eq!(short[3].1, "0.000");
        assert_eq!(long[2].1, format!("{:.3}", traces[2].max));
        assert!(details.width(2) > grid.width(2));
    }

    #[test]
    fn trace_cells_keep_count_and_diff_for_regular_long_and_empty_ranges() {
        let cells = metric_cells(
            Stats {
                n: 960,
                min: -1.25,
                max: 66.125,
                mean: 32.5,
            },
            false,
        );
        assert_eq!(
            cells,
            [
                ("n", "960"),
                ("最小", "-1.25"),
                ("最大", "66.125"),
                ("均值", "32.5"),
                ("Diff", "67.375")
            ]
            .map(|(k, v)| (k, v.to_owned()))
        );
        let signed = metric_cells(
            Stats {
                n: 600,
                min: -1.,
                max: 1.,
                mean: 0.,
            },
            true,
        );
        assert_eq!(signed.map(|(_, value)| value), ["600", "-1", "1", "0", "2"]);
        let long = metric_cells(
            Stats {
                n: 123_456_789,
                min: -1.25e110,
                max: 1.25e110,
                mean: -0.001,
            },
            true,
        );
        assert_eq!(long[0].1, "123456789");
        assert_eq!(long[3], ("Avg", "-0.001".to_owned()));
        assert_eq!(long[4], ("Diff", "2.5e110".to_owned()));
        let empty = metric_cells(Stats::default(), false);
        assert_eq!(empty[0].1, "0");
        assert!(empty[1..].iter().all(|(_, v)| v == "—"));
    }

    #[test]
    fn stream_tab_keeps_identity_and_only_freezes_for_stale_bindings() {
        let mut doc = Document::live();
        let id = LIVE_TAB as u64;
        assert_eq!(stream_tab(&doc, true), (id, "Live · Mock".into()));
        doc.paused = true;
        assert_eq!(stream_tab(&doc, true), (id, "Live · Mock".into()));
        assert_eq!(stream_tab(&doc, false), (id, "实时 · Mock".into()));
        doc.stale = true;
        assert_eq!(stream_tab(&doc, true), (id, "Frozen · Mock".into()));
        assert_eq!(stream_tab(&doc, false), (id, "已冻结 · Mock".into()));
    }

    #[test]
    fn live_units_belong_to_the_captured_field_not_to_csv_names() {
        let mut d = Document::live();
        for (field, unit) in [("temp", "°C"), ("hr", "bpm"), ("voltage", "V")] {
            d.data.names[0] = field.into();
            d.source.as_mut().unwrap().channel = field.into();
            let label = format!("{field} [{unit}]");
            assert_eq!(trace_label(&d, 0, 16), label);
            assert_eq!(axis_unit(&d, &d.charts[0]), Some(unit));
            assert!(title_for_chart(&d, 0, true).ends_with(&label));
            assert!(title_for_chart(&d, 0, false).ends_with(&label));
            assert_eq!(d.data.names[0], field);
        }
        d.data.names[0] = "temp".into();
        assert_eq!(axis_unit(&d, &d.charts[0]), None);
        d.source.as_mut().unwrap().channel = "future".into();
        d.data.names[0] = "future".into();
        assert_eq!(trace_label(&d, 0, 16), "future");
        assert_eq!(axis_unit(&d, &d.charts[0]), None);
        d.source = None;
        d.data.names[0] = "temp".into();
        assert_eq!(trace_label(&d, 0, 16), "temp");
        assert_eq!(axis_unit(&d, &d.charts[0]), None);
        assert_eq!(title_for_chart(&d, 0, true), "Chart 1  temp");
    }

    #[test]
    fn scope_units_and_reset_are_local_to_the_active_dataset() {
        let mut d = Document::build(Import::sample().parse().unwrap());
        assert_eq!(axis_unit(&d, &d.charts[0]), None);
        d.is_example = true;
        assert_eq!(axis_unit(&d, &d.charts[0]), Some("ADC"));
        assert_eq!(axis_unit(&d, &d.charts[1]), Some("g"));
        d.charts[0].lines[0].delta = 8;
        d.charts[0].range = (1, 40);
        d.charts[1].box_zoom = true;
        d.reset_viewports();
        assert_eq!(d.charts[0].range, d.data.extent());
        assert_eq!(d.charts[0].lines[0].delta, 8);
        assert!(!d.charts[1].box_zoom);
    }
    #[test]
    fn x_ticks_match_projected_samples_and_label_anchors() {
        let axis = Axis::Regular { hz: 100. };
        let ticks = x_ticks(&axis, (100, 300));
        assert_eq!(ticks[1], (133, 0.165));
        assert_eq!(tick_label(&axis, ticks[1].0), "1.33s");
        assert_eq!(ticks[3], (200, 0.5));
        assert_eq!(ticks.last(), Some(&(300, 1.)));
        let indexed = x_ticks(&Axis::Index, (0, 600));
        assert_eq!(indexed[1], (100, 1. / 6.));
        assert_eq!(tick_label(&Axis::Index, indexed[1].0), "100");
        let tiny = x_ticks(&Axis::Index, (-1, 1));
        assert_eq!(tiny, [(-1, 0.), (0, 0.5), (1, 1.)]);
        for positions in [ticks, indexed, tiny, x_ticks(&Axis::Index, (1, 8))] {
            let mut prev_end = 0.;
            for (i, &(_, f)) in positions.iter().enumerate() {
                let (start, width) = tick_slot(&positions, i);
                assert!(start >= prev_end - 1e-6 && width > 0.);
                if i == 0 {
                    assert_eq!(start, 0.);
                } else if i + 1 == positions.len() {
                    assert_eq!(start + width, 1.);
                } else {
                    assert!((start + width / 2. - f).abs() < 1e-6);
                }
                prev_end = start + width;
            }
        }
    }

    #[test]
    fn ticks_preserve_units_and_demo_charts_are_distinct() {
        let doc = Document::build(Import::sample().parse().unwrap());
        assert_eq!(title_for_chart(&doc, 0, false), "图 1  光学信号");
        assert_eq!(title_for_chart(&doc, 1, false), "图 2  三轴加速度");
        assert_eq!(tick_label(&Axis::Index, 10), "10");
        assert_eq!(tick_label(&Axis::Regular { hz: 100. }, 10), "0.1s");
        assert_eq!(concise(0.), "0");
    }
    #[test]
    fn removing_first_chart_preserves_its_sibling_and_next_draft_number() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.charts[1].height = 285.;
        doc.charts[1].lines[0].delta = 17;
        doc.charts.remove(0);
        assert_eq!(title_for_chart(&doc, 0, true), "Chart 2  Acceleration");
        assert!(doc.begin_chart());
        assert_eq!(doc.draft.as_ref().unwrap().number, 3);
        doc.draft.as_mut().unwrap().assign(4);
        assert!(doc.commit_chart());
        assert_eq!(doc.charts[0].height, 285.);
        assert_eq!(doc.charts[0].lines[0].delta, 17);
        assert_eq!(doc.charts[1].lines[0].delta, 0);
        assert_eq!(doc.charts[1].number, 3);
        assert_eq!(doc.reveal_chart.get(), Some(1));
    }
    #[test]
    fn display_order_does_not_reassign_trace_slots_or_styles() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.data.names = vec!["z".into(), "a".into(), "late".into()];
        let mut chart = Chart::new(&doc.data, [1, 0, 2].into_iter());
        chart.lines[0].delta = 12;
        assert_eq!(doc.ordered_cols(), [0, 1, 2]);
        assert_eq!(
            doc.ordered_lines(&chart)
                .iter()
                .map(|l| l.col)
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        doc.source_order = vec!["late".into(), "z".into(), "a".into()];
        assert_eq!(doc.ordered_cols(), [2, 0, 1]);
        assert_eq!(
            doc.ordered_lines(&chart)
                .iter()
                .map(|l| l.col)
                .collect::<Vec<_>>(),
            [2, 0, 1]
        );
        assert_eq!(chart.lines[0].col, 1);
        assert_eq!(chart.lines[0].delta, 12);
    }

    #[test]
    fn legend_switches_scope_per_chart_and_respects_statistics_toggle() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.show_stats = true;
        doc.charts[0].edit(&doc.data.axis, 0, "8").unwrap();
        doc.charts[0].selection = Some((100, 102));
        let read = |d: &Document, i: usize| legend_stats(d, &d.charts[i], &d.charts[i].lines[0]);
        let col = doc.charts[0].lines[0].col;
        doc.data.values[col][92..95].copy_from_slice(&[Some(7.), Some(110.), Some(3.)]);
        let stats = read(&doc, 0).unwrap();
        assert_eq!((stats.n, stats.min, stats.max), (2, 7., 110.));
        assert!(read(&doc, 1).unwrap().n > 2);
        doc.show_stats = false;
        assert!(read(&doc, 0).is_none());
        doc.show_stats = true;
        doc.charts[0].selection = None;
        assert!(read(&doc, 0).unwrap().n > 2);
        doc.charts[0].lines[0].visible = false;
        assert!(read(&doc, 0).is_none());
    }

    #[test]
    fn plot_ticks_are_calendar_values_but_selections_are_durations() {
        let axis = Axis::Time {
            unix: true,
            quantum: 1,
        };
        let east = jiff::tz::offset(8).to_time_zone();
        assert_eq!(zoned_tick_label(&axis, -1, &east), "07:59:59.999999999");
        assert_eq!(
            selection_caption(&axis, (-1, 999_999_999), true),
            "Selection · ΔX 1 s"
        );
        assert_eq!(zoned_tick_label(&Axis::Index, 5, &east), "5");
        assert_eq!(
            zoned_tick_label(&Axis::Regular { hz: 100. }, 5, &east),
            "0.05s"
        );
    }

    #[test]
    fn cursor_measurement_is_signed_offset_aware_and_not_peak_to_peak() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.is_example = true;
        doc.charts[0].edit(&doc.data.axis, 0, "8").unwrap();
        let c = &doc.charts[0];
        let line = &c.lines[0];
        let values = &mut doc.data.values[line.col];
        values[92..95].copy_from_slice(&[Some(7.), Some(110.), Some(3.)]);
        assert_eq!(cursor_delta(&doc.data, line, (100, 102)), Some(-4.));
        assert!(measurement(&doc, c, line, (100, 102)).ends_with("ΔY -4 ADC"));
        assert_eq!(cursor_delta(&doc.data, line, (0, 102)), None);
        let second = &doc.charts[1];
        assert!(measurement(&doc, second, &second.lines[0], (100, 102)).ends_with(" g"));
        doc.data.names[line.col] = "Probe [mV]".into();
        let mixed = measurement(&doc, c, line, (100, 102));
        assert!(mixed == "ΔY -4 mV");
        doc.data.values[line.col][94] = None;
        assert_eq!(cursor_delta(&doc.data, line, (100, 102)), None);
        doc.data.values[line.col][92] = Some(-f64::MAX);
        doc.data.values[line.col][94] = Some(f64::MAX);
        assert_eq!(cursor_delta(&doc.data, line, (100, 102)), None);
    }

    #[test]
    fn hover_keeps_raw_precision_and_source_position_after_live_offset() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        doc.charts[0].edit(&doc.data.axis, 0, "8").unwrap();
        let line = &doc.charts[0].lines[0];
        let stamp = doc.data.axis.display(doc.data.x[92]);
        for v in [12345.6789012345, -1.234567890123e-25, f64::MAX] {
            doc.data.values[line.col][92] = Some(v);
            let text = hover_sample(&doc.data, line, 100, &jiff::tz::TimeZone::UTC);
            assert_eq!(
                text.split_whitespace().next().unwrap().parse::<f64>(),
                Ok(v)
            );
            assert!(text.ends_with(&stamp));
        }
        doc.data.values[line.col][92] = None;
        assert_eq!(
            hover_sample(&doc.data, line, 100, &jiff::tz::TimeZone::UTC),
            format!("\u{2014}   \u{00b7}   {stamp}")
        );
        assert_eq!(
            hover_sample(&doc.data, line, 0, &jiff::tz::TimeZone::UTC),
            "\u{2014}"
        );
    }
    #[test]
    fn hover_exact_gh_frame_reads_each_visible_column_with_its_own_offset_and_axis() {
        let data = Dataset {
            axis: Axis::Frames {
                function_id: 1,
                fps: 25.,
                breaks: Default::default(),
            },
            x: vec![1, 2, 3, 4, 5],
            names: (0..4).map(|i| format!("f1.algo[{i}]")).collect(),
            values: vec![
                vec![Some(0.), Some(0.), Some(70.), Some(0.), Some(0.)],
                vec![Some(0.), Some(0.), Some(98.), Some(0.), Some(0.)],
                vec![Some(0.), Some(0.), Some(-0.25), Some(0.), Some(0.)],
                vec![Some(0.), Some(0.), None, Some(0.), Some(0.)],
            ],
            source_x: None,
            blank_cells: 0,
            na_cells: 0,
        };
        let mut chart = Chart::new(&data, 0..4);
        let zone = jiff::tz::TimeZone::UTC;
        for (i, expected) in ["70.0", "98.0", "-0.25", "\u{2014}"].iter().enumerate() {
            assert_eq!(
                hover_sample(&data, &chart.lines[i], 3, &zone)
                    .split_whitespace()
                    .next(),
                Some(*expected)
            );
        }
        assert_eq!(
            hover_sample(&data, &chart.lines[0], 2, &zone)
                .split_whitespace()
                .next(),
            Some("0.0")
        );
        for (i, shift) in [(0, 1), (1, -1), (2, 0)] {
            chart.lines[i].delta = shift;
        }
        chart.range = (1, 6);
        let traces = project(&data, &chart, Tokens::LIGHT, false);
        for (i, x, value) in [(0, 4, "70.0"), (1, 2, "98.0"), (2, 3, "-0.25")] {
            let fraction = (x - chart.range.0) as f32 / (chart.range.1 - chart.range.0) as f32;
            assert!(
                traces[i]
                    .points
                    .iter()
                    .any(|point| (point.0 - fraction).abs() < 1e-6)
            );
            let sample = hover_sample(&data, &chart.lines[i], x, &zone);
            assert_eq!(sample.split_whitespace().next(), Some(value));
            assert!(sample.ends_with(&data.axis.display(3)));
        }
        assert_eq!(
            hover_sample(&data, &chart.lines[0], 3, &zone)
                .split_whitespace()
                .next(),
            Some("0.0")
        );
    }
    #[test]
    fn aligned_fixture_uses_shifted_sample_for_hover_and_visible_stats() {
        let data = Import::sample().parse().unwrap();
        let mut doc = Document::build(data);
        doc.charts[0].edit(&doc.data.axis, 0, "8").unwrap();
        let delta = doc.charts[0].lines[0].delta;
        assert_eq!(doc.data.nearest(100, delta), Some(92));
        assert_eq!(
            doc.data.window(0, (100, 101), delta).stats.mean,
            doc.data.values[0][92].unwrap()
        );
        assert_eq!(doc.charts[1].lines[0].delta, 0);
    }
    #[test]
    fn reimport_preview_never_mutates_the_committed_chart() {
        let file = Import::sample();
        let mut doc = Document::build(file.parse().unwrap());
        doc.original_file = Some(file.clone());
        doc.charts[0].lines[0].delta = 8;
        doc.charts[0].range = (4, 50);
        let mut draft = doc.original_file.clone().unwrap();
        draft.rate = "25".into();
        draft.header = false;
        assert!(draft.parse().is_err());
        draft.header = true;
        let updated = draft.parse().unwrap();
        assert_eq!(updated.axis, Axis::Regular { hz: 25. });
        assert_eq!(doc.data.axis, Axis::Regular { hz: 100. });
        assert_eq!(doc.charts[0].range, (4, 50));
        assert_eq!(doc.charts[0].lines[0].delta, 8);
        assert_eq!(doc.original_file, Some(file));
    }
    #[test]
    fn csv_issues_localize_on_render_without_changing_the_source_location() {
        for (csv, zh, en) in [
            (
                "time,IR,Red\n0,1,2\n1,bad,3",
                "第 4 行第 2 列：无效数值",
                "Row 4, column 2: invalid number",
            ),
            (
                "time,IR\n2,1\n1,2",
                "第 4 行第 1 列：时间倒序",
                "Row 4, column 1: time went backwards",
            ),
            (
                "time,IR\n1,2,3",
                "第 3 行：需要 2 列，实际 3 列",
                "Row 3: expected 2 columns, found 3",
            ),
            (
                "IR,ir\n1,2",
                "第 2 行第 2 列：列名为空或重复",
                "Row 2, column 2: empty or duplicate name",
            ),
            (
                "A,B\n1,2\"",
                "第 3 行：引号位置无效",
                "Row 3: misplaced quote",
            ),
            (
                "A,B\n1,\"2\n3",
                "第 3 行：引号未闭合",
                "Row 3: unclosed quote",
            ),
            (
                "\"A\nB\",C\r\n1,NaN",
                "第 4 行第 2 列：无效数值",
                "Row 4, column 2: invalid number",
            ),
        ] {
            let mut file = Import::picked(format!("metadata\r\n{csv}"));
            file.skip = "1".into();
            file.allow_na = true;
            let issue = parse_preview(&file).0.unwrap_err();
            assert_eq!(csv_status(&issue, false), zh);
            assert_eq!(csv_status(&issue, true), en);
        }
    }

    #[test]
    fn csv_options_show_localized_errors_and_never_commit_invalid_data() {
        let mut file = Import::picked("time,IR\n1,2".into());
        file.columns = "2,2".into();
        let error = file.parse().unwrap_err();
        assert_eq!(
            csv_status(&error, true),
            "Column 2 is repeated or used for time"
        );
        assert_eq!(csv_status(&error, false), "第 2 列重复或已用作时间列");
        file.time_column = Some(2);
        let mut preview = Preview::default();
        preview.resolve(preview.revision, file.parse());
        let error = preview.error.as_ref().unwrap();
        assert_eq!(csv_status(error, true), "Time column out of range");
        assert_eq!(csv_status(error, false), "时间列超出范围");
        assert!(preview.take().is_none());
    }

    #[test]
    fn metadata_recovery_is_opt_in_and_validates_the_entire_file() {
        let mut file = Import::sample();
        file.skip = "0".into();
        let (result, suggestion) = parse_preview(&file);
        assert_eq!(result.unwrap_err(), CsvIssue::InvalidNumber(2, 1));
        assert_eq!(suggestion, Some(2));
        assert_eq!(file.skip, "0");
        file.skip = suggestion.unwrap().to_string();
        let (data, suggestion) = parse_preview(&file);
        assert_eq!(suggestion, None);
        let data = data.unwrap();
        assert_eq!(data.x.len(), 600);
        assert_eq!(preview_axis(&data.axis, true), "Seconds (sample rate)");
        assert_eq!(preview_axis(&Axis::Index, true), "Row index");
        assert_eq!(
            preview_axis(
                &Axis::Time {
                    unix: true,
                    quantum: 1
                },
                true
            ),
            "Timestamp"
        );
        file.skip = "0".into();
        file.header = false;
        assert_eq!(parse_preview(&file).1, None);
        file.header = true;
        file.raw.push_str("bad,1,2,3,4,5,6");
        assert_eq!(parse_preview(&file).1, None);
        for prefix in [
            "a,b\n1,2\nbad,row",
            "42",
            "title\nold,header",
            "title\na,a",
            "title\n1,2",
        ] {
            let file = Import::picked(format!("{prefix}\nx,y\n1,2\n3,4"));
            assert_eq!(parse_preview(&file).1, None);
        }
    }
    #[test]
    fn source_mapping_uses_physical_columns() {
        let mut file = Import::picked("meta\n\"A,B\",IR,Red\n1,N/A,4".into());
        file.skip = " 1 ".into();
        assert_eq!(source_fields(&file).unwrap(), ["A,B", "IR", "Red"]);
        assert_eq!(csv_location(&file.parse().unwrap_err()), Some((3, 2)));
        file.header = false;
        file.raw = "meta\n1,2,3\n4,5,6".into();
        assert_eq!(source_fields(&file).unwrap().len(), 3);
        assert_eq!(raw_preview(&file)[1], (2, "1,2,3"));
        file.raw = "meta\n\"x\ny\",2,3".into();
        assert!(source_fields(&file).is_none());
    }
    #[test]
    fn original_row_numbers_survive_long_metadata() {
        let mut file = Import::sample();
        assert_eq!(raw_preview(&file)[2].0, 3);
        file.skip = "40".into();
        let rows = raw_preview(&file);
        assert_eq!(
            rows.iter().take(5).map(|(i, _)| *i).collect::<Vec<_>>(),
            [1, 2, 40, 41, 42]
        );
    }
    #[test]
    fn translated_units_and_export_status_keep_filenames_intact() {
        assert_eq!(unit(&Axis::Index, true), "rows");
        assert_eq!(unit(&Axis::Regular { hz: 100. }, true), "samples");
        assert_eq!(
            status("已保存 测试.csv · 22 字节", true),
            "Saved 测试.csv · 22 bytes"
        );
        assert_eq!(status("已取消导出", false), "已取消导出");
    }
    #[test]
    fn drag_coordinates_are_clamped_to_the_chart() {
        let bounds = Bounds {
            origin: point(px(10.), px(0.)),
            size: gpui_kit::size(px(80.), px(40.)),
        };
        assert_eq!(chart_x(bounds, px(50.), (1000, 2000)), Some(1500));
        assert_eq!(chart_x(bounds, px(2.), (1000, 2000)), Some(1000));
        assert_eq!(chart_x(bounds, px(100.), (1000, 2000)), Some(2000));
        assert_eq!(chart_x(bounds, px(10.), (2000, 1000)), None);
    }

    #[test]
    fn active_device_wave_documents_do_not_use_file_capacity() {
        let mut tabs = CsvTabs::default();
        let id = tabs
            .insert("device".into(), Import::sample().parse().unwrap())
            .unwrap();
        tabs.documents.get_mut(&id).unwrap().1.uart = true;
        assert_eq!(tabs.file_count(), 0);
        for i in 0..MAX_CSV_TABS {
            tabs.insert(format!("{i}.csv"), Import::sample().parse().unwrap())
                .unwrap();
        }
        assert_eq!(tabs.file_count(), MAX_CSV_TABS);
        assert!(
            tabs.insert("extra.csv".into(), Import::sample().parse().unwrap())
                .is_err()
        );
    }
    #[test]
    fn opening_and_closing_csv_tabs_does_not_replace_existing_data_or_reuse_ids() {
        let mut tabs = CsvTabs::default();
        let data = || {
            Import::picked("time,value\n0,11\n1,12\n2,13".into())
                .parse()
                .unwrap()
        };
        let a = tabs.insert("same.csv".into(), data()).unwrap();
        let b = tabs.insert("same.csv".into(), data()).unwrap();
        assert_ne!(a, b);
        tabs.documents.get_mut(&a).unwrap().1.paused = true;
        assert!(!tabs.documents[&b].1.paused);
        assert_eq!(tabs.close(b), Some(a));
        let c = tabs.insert("another.csv".into(), data()).unwrap();
        assert!(c > b);
        assert_eq!(tabs.documents[&a].0, "same.csv");
    }
}
