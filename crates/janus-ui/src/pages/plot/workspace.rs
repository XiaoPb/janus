//! GPUI adapter for bounded CSV previews and deterministic decoded mock samples.
use super::export::{Snapshot, project};
use super::{channel_color, memory::*};
use crate::pages::PageContext;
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
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    base::input::{InputEvent, InputState},
    component::{
        Sizable, Size,
        button::{Button, ButtonVariants},
        input::Input,
        switch::Switch,
    },
    div, px, relative, rgb,
};
use std::{cell::Cell, collections::BTreeMap, rc::Rc, time::Duration};

mod add_chart;
mod choices;
mod csv_dialog;
mod csv_open;
#[cfg(target_os = "linux")]
mod csv_picker_linux;
#[cfg(target_os = "macos")]
mod csv_picker_macos;
#[cfg(windows)]
use crate::pages::file_picker::{Filter, pick};
mod detached;
mod detached_view;
mod first_frame;
mod fixed;
mod functions;
mod grid;
mod hardware;
mod pane;
mod parity;
mod protocol_source;
mod source_devices;
type Cx<'a> = Context<'a, JanusApp>;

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
    overview: bool,
    origin: i64,
    selection: bool,
}

fn chart_x(bounds: Bounds<Pixels>, position: Pixels, range: (i64, i64)) -> Option<i64> {
    let width = f32::from(bounds.size.width);
    if width <= 0. || range.1 <= range.0 {
        return None;
    }
    let fraction = (f32::from(position - bounds.origin.x) / width).clamp(0., 1.);
    Some(range.0.saturating_add(
        (f64::from(fraction) * (range.1.saturating_sub(range.0)) as f64).round() as i64,
    ))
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
        self.documents.values().filter(|(_, doc)| !doc.uart).count()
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
        if self.file_count() >= MAX_CSV_TABS {
            return Err("已达 8 个 CSV 标签上限，请先关闭一个标签");
        }
        let key = self.next;
        self.next = self.next.checked_add(1).ok_or("CSV 标签编号已耗尽")?;
        self.documents.insert(key, (label, Document::build(data)));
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
    live: Option<Document>,
    uart: Option<hardware::Binding>,
    functions: BTreeMap<usize, functions::FunctionTab>,
    device_waves: BTreeMap<usize, hardware::DeviceWave>,
    defaults: Defaults,
    // The demo clock never calls a device or legacy parse_key_value path.
    origins: BTreeMap<usize, PathBuf>,
    recent: Vec<PathBuf>,
    first_frame: Option<first_frame::Pending>,
    sources: Vec<Source>,
    parity_sources: Option<Vec<Source>>,
    clock: u64,
    playback: u64,
    pane: Pane,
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
    suggested_skip: Option<usize>,
    pending: bool,
    skip: Field,
    rate: Field,
    columns: Field,
    time: Field,
    offset: Field,
    fps: Field,
    editing_fps: Option<usize>,
    editor: Option<Editor>,
    fixed_editor: Option<fixed::Draft>,
    drag: Option<ChartDrag>,
    error: Option<String>,
    draft_path: Option<PathBuf>,
    import_owner: Option<usize>,
    import_focus: gpui_kit::FocusHandle,
    source_target: usize,
    form_width: Rc<Cell<f32>>,
    sources_width: Rc<Cell<f32>>,
    legend_columns: Rc<Cell<usize>>,
    handles: [gpui_kit::FocusHandle; 6],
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
        let fps = field(janus_services::GH_DEFAULT_FPS.to_string(), window, cx);
        cx.subscribe(&fps, move |app, input, event: &InputEvent, cx| {
            pane::scope(app, id, cx, |app, cx| {
                let w = &mut app.plot_workspace;
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                    && input == w.pane.fps
                    && let Some(tab) = w.pane.editing_fps.take()
                    && tab == w.pane.active
                    && let Some(f) = w.functions.get_mut(&tab)
                {
                    f.set_fps(&input.read(cx).value());
                    cx.notify();
                }
            });
        })
        .detach();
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
                        let Some(chart) = doc.charts.get_mut(edit.chart) else {
                            return;
                        };
                        w.pane.error = chart.edit(&doc.data.axis, edit.col, &value).err();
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
            suggested_skip: None,
            pending: false,
            skip,
            rate,
            columns,
            time,
            offset,
            fps,
            editing_fps: None,
            editor: None,
            fixed_editor: None,
            drag: None,
            error: None,
            draft_path: None,
            import_owner: None,
            import_focus: cx.focus_handle(),
            source_target: 0,
            form_width: Rc::new(Cell::new(0.)),
            sources_width: Rc::new(Cell::new(0.)),
            legend_columns: Rc::new(Cell::new(1)),
            handles: std::array::from_fn(|_| cx.focus_handle()),
        }
    }
    pub fn new(window: &mut Window, cx: &mut Cx<'_>, mock: bool) -> Self {
        Self {
            dock: detached::Dock::new(window),
            csv: CsvTabs::default(),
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
        if let Some((title, _)) = self.csv.documents.get(&tab) {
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
            self.pane.editing_fps = None;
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
        (doc.draft.is_some(), doc.linked, doc.paused)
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
        self.pane.preview.invalidate();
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
                    .ok_or("时间列从 1 开始，留空自动识别")?,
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
        if !self.pane.detached && !self.dock.away(0) {
            self.select_tab(0);
        } else {
            self.dismiss_import();
        }
        self.pane.file = Import::picked(String::new());
        self.pane.title.clear();
        self.pane.draft_path = None;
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
                            w.pane.preview.error = Some("无法打开文件选择器".into());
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
    fn commit_csv_preview(&mut self) -> Result<usize, CsvIssue> {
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
        let data = self.pane.preview.take().ok_or("请先预览 CSV")?;
        let id = match existing {
            Some(id) => {
                self.csv
                    .documents
                    .insert(id, (self.pane.title.clone(), Document::build(data)));
                id
            }
            None => self.csv.insert(self.pane.title.clone(), data)?,
        };
        if let Some((_, doc)) = self.csv.documents.get_mut(&id) {
            self.defaults.apply(doc);
            doc.linked = linked;
            if self.pane.draft_path.is_some() {
                doc.charts = csv_open::charts(&doc.data);
            }
            doc.is_example = self.pane.draft_path.is_none()
                && self.pane.file.header
                && self.pane.file.skip == "2"
                && self.pane.file.time_column.is_none();
            doc.original_file = Some(self.pane.file.clone());
            doc.import = Some((
                self.pane.file.skip.trim().parse().unwrap_or(0),
                self.pane.file.header,
            ));
        }
        if let Some(path) = self.pane.draft_path.clone() {
            self.origins.insert(id, path.clone());
            self.recent.retain(|p| p != &path);
            self.recent.insert(0, path);
            self.recent.truncate(MAX_CSV_TABS);
        }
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
                        .map(|line| doc.data.names[line.col].as_str())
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
            doc.data.x.len(),
            doc.data.names.len(),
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
            let mut picked = Import::picked(String::new());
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
        let reload_path = if apply && recent.is_none() {
            self.pane.draft_path.clone()
        } else {
            None
        };
        self.pane.pending = true;
        cx.spawn_in(window, async move |this, cx| {
            let task = cx.background_spawn(async move {
                let (loaded, result) = if let Some(path) = recent {
                    request.raw = janus_services::read_plot_csv_content(&path)?;
                    let path = std::fs::canonicalize(&path).unwrap_or(path);
                    let result = csv_open::prepare(&mut request);
                    (Some(path), (result, None))
                } else {
                    let parsed = if let Some(path) = reload_path {
                        request.raw = janus_services::read_plot_csv_content(&path)?;
                        (csv_open::parse_selected(&mut request), None)
                    } else {
                        parse_preview(&request)
                    };
                    (None, parsed)
                };
                Ok::<_, String>((request, loaded, result))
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
                    match result {
                        Ok((file, title, (parsed, suggested_skip))) => {
                            if let Some(id) = title.as_deref().and_then(|path| w.open_csv_tab(path))
                            {
                                w.pane.entry = SourcePage::Choose;
                                w.navigate_to(id);
                                cx.notify();
                                return;
                            }
                            w.pane.suggested_skip = suggested_skip;
                            w.pane.file = file;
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
                            w.pane.preview.resolve(token, parsed);
                            if apply
                                && w.pane.preview.ready.is_some()
                                && let Err(error) = w.commit_csv_preview()
                            {
                                w.pane.preview.error = Some(error);
                            }
                        }
                        Err(err) => w.pane.preview.resolve(token, Err(CsvIssue::Message(err))),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn save(&mut self, task: Export, cx: &mut Cx<'_>) {
        let tab = self.pane.active;
        let (name, ext) = match &task {
            Export::Csv(_) => ("selection.csv", "csv"),
            Export::Png(_) => ("plot.png", "png"),
        };
        let Some(doc) = self.current_mut() else {
            return;
        };
        if doc.saving {
            return;
        }
        doc.saving = true;
        doc.notice = Some("等待选择保存位置…".into());
        let picker = cx.prompt_for_new_path(std::path::Path::new("."), Some(name));
        cx.spawn(async move |this, cx| {
            let outcome = match picker.await {
                Ok(Ok(Some(path))) => {
                    cx.background_spawn(async move {
                        let bytes = match task {
                            Export::Csv(text) => text.into_bytes(),
                            Export::Png(frame) => frame.encode()?,
                        };
                        janus_services::write_plot_export(&path, &bytes, ext)?;
                        Ok::<_, String>(format!(
                            "已保存 {} · {} 字节",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            bytes.len()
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
                if let Some(doc) = doc.filter(|d| d.saving) {
                    doc.saving = false;
                    doc.notice = Some(outcome.unwrap_or_else(|e| e));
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
        let (a, b) = doc.data.extent();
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
    fn begin_edit(&mut self, chart: usize, col: usize, window: &mut Window, cx: &mut Cx<'_>) {
        let Some(doc) = self.current() else { return };
        let Some(line) = doc.charts[chart].lines.iter().find(|line| line.col == col) else {
            return;
        };
        let original = line.delta;
        let s = doc.data.axis.amount(original);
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
        let Some(line) = doc.charts[id].lines.iter().find(|line| line.col == col) else {
            return;
        };
        let Some(delta) = line.delta.checked_add(doc.data.axis.step() * n) else {
            self.pane.error = Some("偏移量超出范围".into());
            return;
        };
        let s = doc.data.axis.amount(delta);
        self.pane.error = doc.charts[id].edit(&doc.data.axis, col, &s).err();
        if self.pane.error.is_none()
            && self
                .pane
                .editor
                .is_some_and(|e| e.chart == id && e.col == col)
        {
            self.pane
                .offset
                .update(cx, |input, cx| input.set_value(s, win, cx));
        }
    }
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
}

const CSV_PREVIEW_KEY_WIDTH: f32 = 113.;
const CSV_ROW_NUMBER_WIDTH: f32 = 48.;
const CSV_ROW_ROLE_WIDTH: f32 = 65.;
const SCALE_LABEL_WIDTH: f32 = 43.;
const MEASURE_MIN_WIDTH: f32 = 115.;
const OFFSET_CAPTION_WIDTH: f32 = 42.;
const TOOLBAR_TEXT_SIZE: f32 = 13.;
const TRACE_MARKER_SIZE: f32 = space::SM;
const OVERVIEW_TRACE_STROKE: f32 = space::HAIRLINE;
const CHART_TRACE_STROKE: f32 = 1.7;
const OVERVIEW_SAMPLE_RADIUS: f32 = space::XXS;
const CHART_SAMPLE_RADIUS: f32 = 3.5;
const OVERVIEW_SAMPLE_STROKE: f32 = 1.5;
const CHART_SAMPLE_STROKE: f32 = space::XXS;
const GRID_STROKE: f32 = space::HAIRLINE;
const GUIDE_STROKE: f32 = space::HAIRLINE;
const RANGE_STROKE: f32 = space::XXS;
const LEGEND_NAME_ALLOWANCE: f32 = space::MD;
const LEGEND_STAT_ALLOWANCE: f32 = 26.;

const TOOLBAR_HEIGHT: f32 = control::PLOT;
const OVERVIEW_HEIGHT: f32 = 16.;
const CSV_ROW_HEIGHT: f32 = 26.;
const METRIC_LINE_HEIGHT: f32 = 18.;
const METRIC_TEXT_SIZE: f32 = 11.;
const AXIS_TEXT_SIZE: f32 = 10.;
const AXIS_LINE_HEIGHT: f32 = 16.;
const OFFSET_HEIGHT: f32 = control::ICON_COMPACT + space::XS;
const OFFSET_WIDTH: f32 = 210.;
const OFFSET_FIELD_WIDTH: f32 = 58.;
const OFFSET_STEP_WIDTH: f32 = 26.;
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
        && ["-zoom", "-channels", "-offset", "-more", "-remove"]
            .iter()
            .any(|suffix| id.ends_with(suffix))
}

fn toolbar_switch(
    id: &'static str,
    label: &'static str,
    checked: bool,
    apply: fn(&mut Document, bool),
    cx: &mut Cx<'_>,
) -> AnyElement {
    // Kit styles the switch wrapper, not the inner hit area. Extend the
    // target into the padding using the same captured value, not a second toggle.
    let switch = Switch::new(id)
        .with_size(Size::Medium)
        .checked(checked)
        .label(label)
        .accessibility_label(label)
        .on_change(pane::listen(cx, move |app, v: &bool, _, cx| {
            cx.stop_propagation();
            if let Some(doc) = app.plot_workspace.current_mut() {
                apply(doc, *v);
                cx.notify();
            }
        }));
    let root = if id == "plot-link" {
        crate::plot_smoke::probe(div(), crate::plot_smoke::Control::Link, 0)
    } else {
        div()
    };
    root.id(SharedString::from(format!("{id}-target")))
        .h(px(TOOLBAR_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .cursor_pointer()
        .child(switch)
        .on_click(pane::listen(cx, move |app, _, _, cx| {
            if let Some(doc) = app.plot_workspace.current_mut() {
                apply(doc, !checked);
                cx.notify();
            }
        }))
        .into_any_element()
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
            .px(px(space::SM))
    } else if chart_header_control(id) {
        button.h(px(control::PLOT))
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
        (InvalidQuote(r), true) => format!("Row {r}: misplaced quote"),
        (InvalidQuote(r), false) => format!("第 {r} 行：引号位置无效"),
        (OpenQuote(r), true) => format!("Row {r}: unclosed quote"),
        (OpenQuote(r), false) => format!("第 {r} 行：引号未闭合"),
    }
}
fn status(message: &str, en: bool) -> String {
    if !en {
        return message.to_owned();
    }
    match message {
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
        "预览最多 256 列" => "Preview is limited to 256 columns",
        "预览最多 2000000 个单元格" => "Preview is limited to 2,000,000 cells",
        "时间列超出范围" => "Time column out of range",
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
    let n = doc.data.x.len();
    let charts = doc.charts.len();
    let state = match (doc.stale, doc.paused, doc.running, en) {
        (true, _, _, true) => " · Frozen",
        (true, _, _, false) => " · 已冻结",
        (_, true, _, true) => " · Paused",
        (_, true, _, false) => " · 已暂停",
        (_, _, true, true) => " · Running",
        (_, _, true, false) => " · 运行中",
        (_, _, _, true) if doc.source.is_some() || matches!(doc.data.axis, Axis::Frames { .. }) => {
            " · Live"
        }
        (_, _, _, false)
            if doc.source.is_some() || matches!(doc.data.axis, Axis::Frames { .. }) =>
        {
            " · 实时"
        }
        _ => "",
    };
    let samples = if doc.uart || matches!(doc.data.axis, Axis::Frames { .. }) {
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
                    .outline(),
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
        | CsvIssue::TimeOrder(row, col) => Some((row, col)),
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
    let mut rows = raw_preview(file);
    if let Some((bad, _)) = location
        && rows.last().is_some_and(|(last, _)| bad > *last)
        && let Some(line) = file.raw.lines().nth(bad - 1)
    {
        rows.pop();
        rows.push((bad, line));
    }
    for (i, line) in rows {
        if !file.header && i == skip.saturating_add(1) && width > 0 {
            let mut mapping = div()
                .flex()
                .items_center()
                .w_full()
                .h(px(CSV_ROW_HEIGHT))
                .px(px(space::SM))
                .text_sm()
                .text_color(rgb(t.accent))
                .bg(rgb(t.accent_soft))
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
    if reselect { button } else { button.outline() }
}

fn csv_source_card(t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    card(t).child(
        row()
            .w_full()
            .justify_end()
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
        (if en { "Time #" } else { "时间列 #" }, &w.pane.time),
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
    if editing_tab {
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
        let mut status = csv_status(error, en);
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
    if !editing_tab && let Some((_, data)) = &w.pane.preview.ready {
        let editing = w
            .pane
            .draft_path
            .as_deref()
            .and_then(|p| w.open_csv_tab(p))
            .is_some();
        panel = panel.child(
            row()
                .child(label(format!("X: {}", preview_axis(&data.axis, en))))
                .child(button(
                    "commit",
                    match (editing, en) {
                        (true, true) => "Apply",
                        (true, false) => "应用",
                        (false, true) => "Open in new tab",
                        (false, false) => "打开为新 CSV 标签",
                    },
                    cx,
                    |w, _, _| {
                        if let Err(error) = w.commit_csv_preview() {
                            w.pane.preview.error = Some(error);
                        }
                    },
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
    if w.pane.entry == SourcePage::Csv {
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
    prepaint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl gpui_kit::Element {
    let data = &doc.data;
    let (a, b) = if overview { data.extent() } else { c.range };
    let traces = project(data, c, t, overview);
    let ticks = x_ticks(&data.axis, (a, b));
    let range = c.range;
    let selected = c.selection;
    let cursor = c.cursor.filter(|&x| !overview && (a..b).contains(&x));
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
        for i in 0..=4 {
            let f = i as f32 / 4.;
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
        if let Some(x) = cursor {
            let mut guide = PathBuilder::stroke(px(GUIDE_STROKE));
            guide.move_to(pos(project(x), 0.));
            guide.line_to(pos(project(x), 1.));
            if let Ok(p) = guide.build() {
                win.paint_path(p, rgb(t.accent));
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

fn chart_canvas(
    doc: &Document,
    c: &Chart,
    id: usize,
    style: ChartStyle<'_>,
    overview: bool,
    handle: &gpui_kit::FocusHandle,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let t = style.tokens;
    let data = &doc.data;
    let (a, b) = if overview { data.extent() } else { c.range };
    let cursor = c.cursor.filter(|&x| !overview && (a..b).contains(&x));
    let bounds_ref = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let prepaint_bounds = Rc::clone(&bounds_ref);
    let down_bounds = Rc::clone(&bounds_ref);
    let draw = chart_art(doc, c, t, overview, move |bounds, _, _| {
        prepaint_bounds.set(Some(bounds));
    });
    let move_bounds = Rc::clone(&bounds_ref);
    let wheel_bounds = Rc::clone(&bounds_ref);
    let handle = handle.clone();
    let pane = div().id(format!("plot-drag-{id}-{overview}"));
    let pane = if overview {
        pane
    } else {
        pane.track_focus(&handle)
            .on_mouse_move(pane::listen(
                cx,
                move |app, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let Some(x) = move_bounds
                        .get()
                        .and_then(|bounds| chart_x(bounds, event.position.x, (a, b)))
                    else {
                        return;
                    };
                    let x = x.min(b - 1);
                    if let Some(doc) = app.plot_workspace.current_mut()
                        && let Some(c) = doc.charts.get_mut(id)
                        && c.cursor != Some(x)
                    {
                        c.cursor = Some(x);
                        cx.notify();
                    }
                },
            ))
            .on_hover(pane::listen(cx, move |app, hovered: &bool, _, cx| {
                if !*hovered
                    && let Some(doc) = app.plot_workspace.current_mut()
                    && let Some(c) = doc.charts.get_mut(id)
                    && c.cursor.take().is_some()
                {
                    cx.notify();
                }
            }))
            .focus(move |s| s.border_1().border_color(rgb(t.accent)))
            .on_key_down(pane::listen(cx, move |app, e: &KeyDownEvent, _, cx| {
                if e.keystroke.modifiers.control
                    && e.keystroke.key == "z"
                    && let Some(doc) = app.plot_workspace.current_mut()
                {
                    doc.undo(id);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_scroll(pane::listen(
                cx,
                move |app, e: &gpui_kit::ScrollEvent, window, cx| {
                    let dy = f32::from(e.delta.pixel_delta(px(16.)).y);
                    let Some(anchor) = wheel_bounds
                        .get()
                        .and_then(|bounds| chart_x(bounds, e.position.x, (a, b)))
                    else {
                        return;
                    };
                    if dy != 0. {
                        let w = &mut app.plot_workspace;
                        window.focus(&w.pane.handles[id], cx);
                        if let Some(doc) = w.current_mut() {
                            doc.wheel(id, anchor, dy > 0., e.modifiers.control);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                },
            ))
    };
    let pane =
        pane.relative()
            .w_full()
            .h(px(if overview { OVERVIEW_HEIGHT } else { c.height }))
            .bg(rgb(if overview { t.background } else { t.surface }))
            .on_mouse_down(
                MouseButton::Left,
                pane::listen(cx, move |app, e: &MouseDownEvent, window, cx| {
                    let w = &mut app.plot_workspace;
                    window.focus(&handle, cx);
                    if e.click_count >= 2 {
                        w.pane.drag = None;
                        if let Some(doc) = w.current_mut() {
                            let (lo, hi) = doc.data.extent();
                            doc.running = false;
                            doc.navigate(id, lo, hi);
                            let chart = &mut doc.charts[id];
                            chart.fixed = None;
                            chart.scale = 1.;
                            chart.selection = None;
                        }
                        cx.notify();
                        return;
                    }
                    w.pane.drag = down_bounds
                        .get()
                        .and_then(|bounds| chart_x(bounds, e.position.x, (a, b)))
                        .map(|origin| ChartDrag {
                            tab: w.pane.active,
                            chart: id,
                            overview,
                            origin,
                            selection: !overview && e.modifiers.shift,
                        });
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                pane::listen(cx, move |app, e: &MouseUpEvent, _, cx| {
                    let w = &mut app.plot_workspace;
                    let Some(drag) = w.pane.drag.take().filter(|g| {
                        g.tab == w.pane.active && g.chart == id && g.overview == overview
                    }) else {
                        return;
                    };
                    let Some(end) = bounds_ref
                        .get()
                        .and_then(|bounds| chart_x(bounds, e.position.x, (a, b)))
                    else {
                        return;
                    };
                    let Some(doc) = w.current_mut() else { return };
                    let Some(chart) = doc.charts.get(id) else {
                        return;
                    };
                    let (start, stop) = chart.range;
                    let width = stop.saturating_sub(start);
                    doc.running = false;
                    doc.output = None;
                    if !overview && doc.charts[id].box_zoom && !drag.selection {
                        if end != drag.origin {
                            doc.navigate(id, end.min(drag.origin), end.max(drag.origin));
                        }
                    } else if drag.selection {
                        let range = (drag.origin.min(end), drag.origin.max(end));
                        doc.charts[id].selection = (range.0 < range.1).then_some(range);
                    } else {
                        let extent = doc.data.extent();
                        let max_start = extent.1.saturating_sub(width).max(extent.0);
                        let low = if overview && end == drag.origin {
                            end.saturating_sub(width / 2)
                        } else {
                            let delta = if overview {
                                end.saturating_sub(drag.origin)
                            } else {
                                drag.origin.saturating_sub(end)
                            };
                            start.saturating_add(delta)
                        }
                        .clamp(extent.0, max_start);
                        doc.navigate(id, low, low.saturating_add(width));
                    }
                    cx.notify();
                }),
            )
            .child(draw);
    if let Some(x) = cursor {
        let mut tip = div()
            .absolute()
            .top_1()
            .rounded(crate::ui::design::corner::MD)
            .px(px(space::SM))
            .py(px(space::XS))
            .text_size(px(METRIC_TEXT_SIZE))
            .bg(rgb(t.surface))
            .border_1()
            .border_color(rgb(t.line))
            .flex()
            .flex_col()
            .child(data.axis.display_at(x, style.zone));
        tip = if x - a < (b - a) / 2 {
            tip.right_1()
        } else {
            tip.left_1()
        };
        for l in doc.ordered_lines(c).into_iter().filter(|l| l.visible) {
            let sample = hover_sample(data, l, x, style.zone);
            let name = trace_label(doc, l.col, 16);
            tip = tip.child(
                div()
                    .text_color(rgb(channel_color(&t, l.color)))
                    .child(format!("{name}   {sample}")),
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

fn legend_stats(d: &Document, c: &Chart, line: &Line) -> Option<Stats> {
    (line.visible && d.show_stats).then(|| {
        d.data
            .window(line.col, c.selection.unwrap_or(c.range), line.delta)
            .stats
    })
}

fn measurement(d: &Document, c: &Chart, line: &Line, range: (i64, i64)) -> String {
    let dy = cursor_delta(&d.data, line, range)
        .map(concise)
        .unwrap_or_else(|| "—".into());
    if matches!(d.data.axis, Axis::Frames { .. }) {
        return format!("ΔY {dy}");
    }
    let name = &d.data.names[line.col];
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
#[derive(Clone, Copy)]
struct MetricGrid([usize; 5]);
type MetricCells = [(&'static str, String); 5];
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
    fn append(self, mut row: gpui_kit::Div, cells: MetricCells, muted: u32) -> gpui_kit::Div {
        for (i, (caption, value)) in cells.into_iter().enumerate() {
            row = row.child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(self.width(i)))
                    .min_h(px(METRIC_LINE_HEIGHT))
                    .line_height(px(METRIC_LINE_HEIGHT))
                    .justify_between()
                    .items_center()
                    .text_size(px(METRIC_TEXT_SIZE))
                    .child(div().flex_none().text_color(rgb(muted)).child(caption))
                    .child(
                        div()
                            .flex_none()
                            .line_height(px(METRIC_LINE_HEIGHT))
                            .whitespace_nowrap()
                            .child(value),
                    ),
            );
        }
        row
    }
}
fn metric_row() -> gpui_kit::Div {
    div()
        .min_h(px(METRIC_LINE_HEIGHT))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(space::SM))
        .w_full()
        .min_w_0()
        .flex_none()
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
        Axis::Regular { hz } => format!("{}s", concise(x as f64 / hz)),
    }
}
// Units belong to the captured binding, never to a CSV column with the same
// spelling.
fn live_unit(d: &Document, col: usize) -> Option<&'static str> {
    let source = d.source.as_ref()?;
    if d.data.names.get(col)? != *source.projection()?.columns().get(col)? {
        return None;
    }
    protocol_source::field_unit(source)
}

fn trace_label(d: &Document, col: usize, limit: usize) -> String {
    let name = functions::column_label(&d.data, col)
        .chars()
        .take(limit)
        .collect::<String>();
    match live_unit(d, col) {
        Some(unit) => format!("{name} [{unit}]"),
        None => name,
    }
}

fn title_for_chart(d: &Document, id: usize, en: bool) -> String {
    let labels: Vec<_> = d
        .ordered_lines(&d.charts[id])
        .into_iter()
        .map(|l| d.data.names[l.col].as_str())
        .collect();
    if d.source.is_some()
        && let [line] = d.charts[id].lines.as_slice()
    {
        return format!(
            "{} {}  {}",
            if en { "Chart" } else { "图" },
            d.charts[id].number,
            trace_label(d, line.col, 18),
        );
    }
    let gh_group = match d.data.axis {
        Axis::Frames { function_id, .. } => ["raw", "gs", "algo"].into_iter().find(|kind| {
            let prefix = format!("f{function_id}.{kind}[");
            !labels.is_empty() && labels.iter().all(|v| v.starts_with(&prefix))
        }),
        _ => None,
    };
    let tag = if gh_group == Some("raw") {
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
        tag.chars().take(18).collect::<String>()
    )
}
fn scale_labels(stats: Stats, c: &Chart, color: u32, left: bool) -> gpui_kit::Div {
    let (lo, hi) = c.fixed.unwrap_or((stats.min, stats.max));
    let mid = lo * 0.5 + hi * 0.5;
    let half = if lo == hi {
        (lo.abs() * 0.05).max(0.5)
    } else {
        (hi * 0.5 - lo * 0.5) / if c.fixed.is_some() { 1. } else { 0.88 }
    } / c.scale;
    let mut side = div()
        .w(px(SCALE_LABEL_WIDTH))
        .px(px(space::XS))
        .flex_none()
        .flex()
        .flex_col()
        .justify_between()
        .h(px(c.height))
        .text_size(px(AXIS_TEXT_SIZE))
        .text_color(rgb(color));
    if left {
        side = side.text_right();
    }
    for v in [mid + half, mid, mid - half] {
        side = side.child(
            div()
                .truncate()
                .child(if stats.n == 0 && c.fixed.is_none() {
                    "—".into()
                } else {
                    concise(v)
                }),
        );
    }
    side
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
    let data = &d.data;
    let (lo, hi) = c.range;
    let mut left = div().flex();
    let mut right = div().flex();
    let mut scales = vec![];
    for line in c.lines.iter().filter(|l| l.visible) {
        let stats = data.window(line.col, c.range, line.delta).stats;
        let color = channel_color(&t, line.color);
        scales.push((stats, color));
    }
    if c.fixed.is_some() || c.shared {
        let mut total = Stats::default();
        for (stats, _) in &scales {
            if stats.n == 0 {
                continue;
            }
            if total.n == 0 {
                total = *stats;
            } else {
                total.min = total.min.min(stats.min);
                total.max = total.max.max(stats.max);
            }
        }
        scales = vec![(total, t.ink_muted)];
    }
    let n = scales.len();
    for (i, (stats, color)) in scales.into_iter().enumerate() {
        if i % 2 == 0 {
            left = left.child(scale_labels(stats, c, color, true))
        } else {
            right = right.child(scale_labels(stats, c, color, false))
        }
    }
    let mut ticks = div()
        .relative()
        .w_full()
        .h(px(AXIS_LINE_HEIGHT))
        .overflow_hidden()
        .text_size(px(AXIS_TEXT_SIZE))
        .line_height(px(AXIS_LINE_HEIGHT))
        .text_color(rgb(t.ink_muted));
    let positions = x_ticks(&data.axis, (lo, hi));
    for (k, &(x, _)) in positions.iter().enumerate() {
        let (left, width) = tick_slot(&positions, k);
        let label = div()
            .absolute()
            .left(gpui_kit::relative(left))
            .w(gpui_kit::relative(width))
            .truncate()
            .child(zoned_tick_label(&data.axis, x, style.zone));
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
        .child(chart_canvas(
            d,
            c,
            id,
            style,
            false,
            &w.pane.handles[id],
            cx,
        ))
        .child(ticks);
    let overview = div()
        .flex()
        .items_center()
        .w_full()
        .text_size(px(AXIS_TEXT_SIZE))
        .text_color(rgb(t.ink_muted))
        .child(
            div()
                .w(px((43 * n.div_ceil(2)) as f32))
                .child(if en { "Extent" } else { "全局" }),
        )
        .child(div().flex_1().min_w_0().child(chart_canvas(
            d,
            c,
            id,
            style,
            true,
            &w.pane.handles[id],
            cx,
        )))
        .child(
            div()
                .w(px((43 * (n / 2).max(1)) as f32))
                .text_right()
                .child(zoned_tick_label(&data.axis, data.extent().1, style.zone)),
        );
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(space::XS))
        .child(div().flex().w_full().child(left).child(center).child(right))
        .child(overview)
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
    if c.compatible(&d.data) {
        return d.data.names[c.lines[0].col]
            .strip_suffix(']')?
            .rsplit_once('[')
            .map(|(_, v)| v.trim());
    }
    if d.is_example && !c.lines.is_empty() {
        if c.lines.iter().all(|line| {
            matches!(
                d.data.names[line.col].as_str(),
                "IR" | "Red" | "Green" | "Blue"
            )
        }) {
            return Some("ADC");
        }
        if c.lines
            .iter()
            .all(|line| matches!(d.data.names[line.col].as_str(), "AccX" | "AccY" | "AccZ"))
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

fn described(button: Button, hint: String) -> Button {
    button.accessibility_label(hint.clone()).tooltip(hint)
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
    let axis = &d.data.axis;
    let (a, b) = c.range;
    let span = b - a;
    let algo_waiting = if let Axis::Frames { function_id, .. } = d.data.axis {
        let key_prefix = format!("f{function_id}.algo[");
        let mut visible = c.lines.iter().filter(|line| line.visible).peekable();
        visible.peek().is_some()
            && visible.all(|line| {
                d.data.names[line.col].starts_with(&key_prefix)
                    && d.data.values[line.col].iter().all(Option::is_none)
            })
    } else {
        false
    };
    let title = div()
        .min_w_0()
        .max_w_full()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .text_sm()
        .child(title_for_chart(d, id, en));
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
        title.into_any_element()
    };
    let mut header = toolbar()
        .pb(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(title)
        .child(div().flex_1());
    let unit_name = axis_unit(d, c).unwrap_or_else(|| {
        if d.is_example
            && c.lines
                .iter()
                .any(|l| d.data.names[l.col].starts_with("Acc"))
            && c.lines.iter().any(|l| {
                matches!(
                    d.data.names[l.col].as_str(),
                    "Green" | "IR" | "Red" | "Blue"
                )
            })
        {
            "ADC / g"
        } else {
            "—"
        }
    });
    let visible_samples =
        d.data.x.partition_point(|&v| v < b) - d.data.x.partition_point(|&v| v < a);
    let axes = action_group()
        .child(choices::channels(d, c, Some(id), en, cx))
        .child(choices::axis(d, c, Some(id), en, cx));
    header = header
        .child(axes)
        .child(choices::height(
            c,
            w.pane.active,
            choices::HeightTarget::Chart(c.number),
            en,
            cx,
        ))
        .child(
            div()
                .text_size(px(METRIC_TEXT_SIZE))
                .text_color(rgb(t.ink_muted))
                .child(format!(
                    "{visible_samples} {} · {unit_name}",
                    match (d.source.is_some(), en) {
                        (_, true) if matches!(d.data.axis, Axis::Frames { .. }) => "frames",
                        (_, false) if matches!(d.data.axis, Axis::Frames { .. }) => "帧",
                        (true, true) => "time slots",
                        (true, false) => "个时间槽",
                        (false, true) => "samples",
                        (false, false) => "点",
                    }
                )),
        );
    let chart_edit = action_group()
        .child(button(
            &format!("{prefix}-zoom"),
            if en { "Zoom" } else { "放大" },
            cx,
            move |w, _, _| {
                if let Some(doc) = w.current_mut() {
                    doc.wheel(id, a + span / 2, true, false);
                }
            },
        ))
        .child(button(
            &format!("{prefix}-channels"),
            match (c.configure, en) {
                (true, true) => "Done",
                (true, false) => "收起",
                (false, true) => "Edit",
                (false, false) => "编辑",
            },
            cx,
            move |w, _, _| {
                w.pane.fixed_editor = None;
                let doc = w.current_mut().unwrap();
                let opening = !doc.charts[id].configure;
                for c in &mut doc.charts {
                    c.configure = false;
                }
                doc.charts[id].configure = opening;
            },
        ));
    let offset = button(
        &format!("{prefix}-offset"),
        if c.offsets {
            if en { "Collapse" } else { "收起偏移" }
        } else if en {
            "X offset"
        } else {
            "X 偏移"
        },
        cx,
        move |w, _, _| {
            w.pane.fixed_editor = None;
            let c = &mut w.current_mut().unwrap().charts[id];
            c.offsets = !c.offsets;
            c.configure = false;
            c.channel_draft = None;
            c.tools = false;
            c.replacement = None;
            w.pane.editor = None;
            w.pane.error = None;
        },
    );
    header = header.child(chart_edit).child(offset);
    header = header.child(button(
        &format!("{prefix}-more"),
        if en { "Tools" } else { "分析导出" },
        cx,
        move |w, _, _| {
            if let Some(d) = w.current_mut() {
                d.charts[id].tools = !d.charts[id].tools;
            }
        },
    ));
    if d.charts.len() > 1 || matches!(axis, Axis::Frames { .. }) {
        header = header.child(
            action_group()
                .pl(px(space::XS))
                .border_l_1()
                .border_color(rgb(t.line))
                .child(button(
                    &format!("{prefix}-remove"),
                    if en { "Remove" } else { "移除" },
                    cx,
                    move |w, _, _| {
                        w.pane.editor = None;
                        w.pane.error = None;
                        w.pane.drag = None;
                        w.pane.fixed_editor = None;
                        if let Some(doc) = w.current_mut()
                            && (doc.charts.len() > 1
                                || matches!(doc.data.axis, Axis::Frames { .. }))
                            && id < doc.charts.len()
                        {
                            doc.charts.remove(id);
                            doc.output = None;
                        }
                    },
                )),
        );
    }
    let mut body = card(t).px(px(space::MD)).py(px(space::SM));
    if !c.offsets {
        body = body.child(header);
    }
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
                                if let Some(doc) = w.current_mut()
                                    && doc.charts[id].apply_replacement(doc.data.names.len())
                                {
                                    doc.charts[id].configure = false;
                                    doc.output = None;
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
    let mut actions = row().child(button(
        &format!("{prefix}-box"),
        if c.box_zoom {
            if en { "Box zoom" } else { "框选放大" }
        } else {
            if en { "Pan" } else { "拖动平移" }
        },
        cx,
        move |w, _, _| {
            let c = &mut w.current_mut().unwrap().charts[id];
            c.box_zoom = !c.box_zoom;
        },
    ));
    for (slug, caption) in [
        ("back", "←"),
        ("in", if en { "Zoom in" } else { "放大" }),
        ("out", if en { "Zoom out" } else { "缩小" }),
        ("next", "→"),
        ("undo", if en { "Undo" } else { "撤销" }),
        ("fit", if en { "Fit" } else { "适配" }),
        (
            "select",
            match (c.selection.is_some(), en) {
                (true, true) => "Clear selection",
                (true, false) => "清除选区",
                (false, true) => "Measure center",
                (false, false) => "测量中段",
            },
        ),
    ] {
        actions = actions.child(button(
            &format!("{prefix}-{slug}"),
            caption,
            cx,
            move |w, _, _| {
                let doc = w.current_mut().unwrap();
                doc.running = false;
                let (left, right) = doc.data.extent();
                let step = (span / 4).max(1);
                let range = match slug {
                    "back" => {
                        let lo = a.saturating_sub(step).max(left);
                        (lo, lo.saturating_add(span))
                    }
                    "next" => {
                        let hi = b.saturating_add(step).min(right);
                        (hi.saturating_sub(span), hi)
                    }
                    "in" => (a + span / 4, b - span / 4),
                    "out" => (a.saturating_sub(span / 2), b.saturating_add(span / 2)),
                    "fit" => (left, right),
                    "select" => {
                        let chart = &mut doc.charts[id];
                        chart.selection = if chart.selection.is_some() {
                            None
                        } else {
                            Some((a + span / 4, b - span / 4))
                        };
                        return;
                    }
                    _ => {
                        doc.undo(id);
                        return;
                    }
                };
                doc.navigate(id, range.0, range.1);
            },
        ));
    }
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
        move |w, _, cx| {
            let Some(d) = w.current_mut() else { return };
            match Snapshot::capture(&d.data, &d.charts[id], t) {
                Ok(snapshot) => w.save(Export::Png(snapshot), cx),
                Err(e) => d.notice = Some(e),
            }
        },
    ));
    if c.tools {
        let include = if en {
            "Include statistics in CSV"
        } else {
            "CSV 导出包含统计"
        };
        body = body.child(
            actions.child(
                gpui_kit::component::checkbox::Checkbox::new(format!("{prefix}-csv-stats"))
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
    let mut legend = div()
        .flex()
        .items_center()
        .flex_wrap()
        .w_full()
        .text_size(px(METRIC_TEXT_SIZE));
    // Only whole channel cells wrap; the action rail never moves with a value.
    let mut adjustments = row().flex_1().min_w(px(OFFSET_WIDTH)).gap(px(space::XS));
    let mut adjustment_error = None;
    let offset_panel = row()
        .flex_none()
        .gap(px(space::SM))
        .min_h(px(OFFSET_HEIGHT))
        .border_1()
        .border_color(rgb(t.line))
        .py(px(space::XS))
        .px(px(space::SM))
        .rounded(crate::ui::design::corner::MD)
        .text_size(px(METRIC_TEXT_SIZE))
        .w_full()
        .bg(rgb(t.background));
    let offset_rail = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(space::XS))
        .child(
            div()
                .text_color(rgb(t.ink))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!(
                    "{} {} · X / {}",
                    if en { "Fig." } else { "图" },
                    c.number,
                    unit(axis, en)
                )),
        );
    let grid = MetricGrid::new(d.data.x.len());
    let mut details = grid;
    if let Some(range) = c.selection {
        legend = legend.child(
            div()
                .w_full()
                .line_height(px(METRIC_LINE_HEIGHT))
                .text_color(rgb(t.accent))
                .child(selection_caption(axis, range, en)),
        );
    }
    let traces = d
        .ordered_lines(c)
        .into_iter()
        .map(|line| {
            let stats = legend_stats(d, c, line);
            let tools = (c.tools && !c.configure && line.visible && d.show_stats).then(|| {
                let viewport = if c.selection.is_some() {
                    d.data.window(line.col, c.range, line.delta).stats
                } else {
                    stats.unwrap()
                };
                details.detail(viewport, en)
            });
            (line, stats, tools)
        })
        .collect::<Vec<_>>();
    for (line, stats, tools) in traces {
        let col = line.col;
        let tag = format!("{prefix}-{col}");
        let name = functions::column_label(&d.data, col);
        let color = channel_color(&t, line.color);
        let label_width = match &d.data.axis {
            Axis::Frames { .. } if c.trace_limit == 5 => 156.,
            Axis::Frames { .. } => 86.,
            _ => 64.,
        };
        let mut metric = if c.selection.is_some() {
            metric_row().gap(px(space::XS))
        } else if d.show_stats {
            metric_row()
        } else {
            div()
                .flex()
                .items_center()
                .w(px(label_width + space::SM))
                .max_w_full()
                .flex_grow(1.)
        };
        let visibility = match (en, line.visible) {
            (true, true) => "Hide",
            (true, false) => "Show",
            (false, true) => "隐藏",
            (false, false) => "显示",
        };
        metric = metric.child(
            div().w(px(label_width)).flex_none().truncate().child(
                Button::new(format!("analysis-{tag}-toggle"))
                    .ghost()
                    .accessibility_label(name.clone())
                    .on_click(pane::listen(cx, move |app, _, _, cx| {
                        let w = &mut app.plot_workspace;
                        if let Some(doc) = w.current_mut()
                            && let Some(l) = doc.charts[id].lines.iter_mut().find(|l| l.col == col)
                        {
                            l.set_visible(!l.visible);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(space::XS))
                            .child({
                                let marker = div()
                                    .flex_none()
                                    .size(px(TRACE_MARKER_SIZE))
                                    .rounded(crate::ui::design::corner::FULL)
                                    .border_1()
                                    .border_color(rgb(if line.visible {
                                        color
                                    } else {
                                        t.ink_muted
                                    }));
                                if line.visible {
                                    marker.bg(rgb(color))
                                } else {
                                    marker
                                }
                            })
                            .child(div().min_w_0().truncate().child(name.clone())),
                    )
                    .w_full()
                    .tooltip(format!(
                        "{visibility} {}",
                        functions::column_hint(&d.data, col, en)
                    ))
                    .with_size(Size::XSmall)
                    .text_color(rgb(if line.visible { color } else { t.ink_muted })),
            ),
        );
        if let Some(range) = c.selection.filter(|_| line.visible) {
            metric = metric.child(
                div()
                    .flex_none()
                    .min_w(px(MEASURE_MIN_WIDTH))
                    .line_height(px(METRIC_LINE_HEIGHT))
                    .whitespace_nowrap()
                    .text_color(rgb(t.accent))
                    .child(measurement(d, c, line, range)),
            );
        }
        if let Some(stats) = stats {
            metric = grid.append(metric, metric_cells(stats, en), t.ink_muted);
        }
        metric = if w.pane.legend_columns.get() == 2 && c.selection.is_none() {
            metric.w(relative(0.5)).flex_none()
        } else {
            metric.w_full().flex_none()
        };
        legend = legend.child(metric);
        let mut bar = row()
            .child(
                div()
                    .text_color(rgb(channel_color(&t, line.color)))
                    .child(label("●")),
            )
            .child(button(
                &format!("{tag}-vis"),
                format!("{} {}", name, if line.visible { "−" } else { "+" }),
                cx,
                move |w, _, _| {
                    let chart = &mut w.current_mut().unwrap().charts[id];
                    if let Some(l) = chart.lines.iter_mut().find(|x| x.col == col) {
                        l.set_visible(!l.visible);
                    }
                },
            ));
        if c.lines.len() > 1 {
            bar = bar.child(button(
                &format!("{tag}-solo"),
                if en { "Solo" } else { "单显" },
                cx,
                move |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.charts[id].solo(col);
                    }
                },
            ));
        }
        bar = bar.child(div().flex_1()).child(button(
            &format!("{tag}-slice"),
            if en { "Preview CSV" } else { "CSV 预览" },
            cx,
            move |w, _, _| {
                let doc = w.current_mut().unwrap();
                let chart = &doc.charts[id];
                let Some(line) = chart.lines.iter().find(|l| l.col == col) else {
                    return;
                };
                let range = chart.selection.unwrap_or(chart.range);
                let stats = doc.data.window(col, range, line.delta).stats;
                if stats.n == 0 {
                    doc.output = None;
                    doc.notice = Some("选区没有有效原始样本".into());
                    return;
                }
                let mut text = doc.data.slice_csv(col, range, line.delta);
                if doc.include_stats {
                    text.push_str(&format!(
                        "# Count,{}\n# Min,{}\n# Max,{}\n# Mean,{}\n# Diff,{}\n",
                        stats.n,
                        stats.min,
                        stats.max,
                        stats.mean,
                        stats.max - stats.min
                    ));
                }
                doc.notice = None;
                doc.output = Some(text);
                doc.chart_scroll.scroll_to_item(0);
            },
        ));
        if c.tools && !c.configure {
            body = body.child(bar);
        }
        if let Some(cells) = tools {
            let viewport = if c.selection.is_some() {
                metric_row().child(if en { "Viewport" } else { "视窗" })
            } else {
                metric_row()
            };
            body = body.child(
                details
                    .append(viewport, cells, t.ink_muted)
                    .id(SharedString::from(format!("{tag}-tools-stats")))
                    .overflow_x_scroll(),
            );
        }
        if c.offsets {
            let editing = w
                .pane
                .editor
                .is_some_and(|edit| edit.chart == id && edit.col == col);
            let description = offset_description(c.number, &name, axis, line.delta, en);
            let hint = |zh, english| format!("{description} · {}", if en { english } else { zh });
            let mut editrow = action_group()
                .w(px(OFFSET_WIDTH))
                .h(px(OFFSET_HEIGHT))
                .gap(px(space::XXS))
                .pl(px(space::XS))
                .border_l_1()
                .border_color(rgb(t.line))
                .child(
                    div()
                        .w(px(OFFSET_CAPTION_WIDTH))
                        .flex_none()
                        .truncate()
                        .text_size(px(METRIC_TEXT_SIZE))
                        .text_color(rgb(color))
                        .child(name.clone()),
                )
                .child(
                    described(
                        button(&format!("{tag}-minus"), "−", cx, move |w, win, cx| {
                            w.bump(id, col, -1, win, cx)
                        }),
                        hint("减小偏移", "Decrease offset"),
                    )
                    .w(px(OFFSET_STEP_WIDTH))
                    .flex_none(),
                );
            if editing {
                editrow = editrow.child(
                    div()
                        .w(px(OFFSET_FIELD_WIDTH))
                        .flex_none()
                        .capture_key_down(pane::listen(
                            cx,
                            move |app, e: &KeyDownEvent, win, cx| {
                                let w = &mut app.plot_workspace;
                                let Some(edit) = w.pane.editor else { return };
                                match e.keystroke.key.as_str() {
                                    "up" | "down" => {
                                        let sign = if e.keystroke.key == "up" { 1 } else { -1 };
                                        w.bump(
                                            id,
                                            col,
                                            if e.keystroke.modifiers.shift {
                                                sign * 10
                                            } else {
                                                sign
                                            },
                                            win,
                                            cx,
                                        );
                                    }
                                    "escape" => {
                                        let doc = w.current_mut().unwrap();
                                        if let Some(l) =
                                            doc.charts[id].lines.iter_mut().find(|l| l.col == col)
                                        {
                                            l.set_delta(edit.original);
                                        }
                                        w.pane.editor = None;
                                        w.pane.error = None;
                                    }
                                    _ => return,
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ))
                        .child(
                            Input::new(&w.pane.offset)
                                .aria_label(description.clone())
                                .with_size(Size::Small),
                        ),
                );
            } else {
                editrow = editrow.child(
                    div()
                        .rounded(crate::ui::design::corner::MD)
                        .border_1()
                        .border_color(rgb(t.line))
                        .bg(rgb(t.surface))
                        .w(px(OFFSET_FIELD_WIDTH))
                        .flex_none()
                        .overflow_hidden()
                        .text_center()
                        .child(
                            described(
                                button(
                                    &format!("{tag}-edit"),
                                    axis.amount(line.delta),
                                    cx,
                                    move |w, win, cx| w.begin_edit(id, col, win, cx),
                                ),
                                hint("编辑偏移，正值右移", "Edit offset; positive shifts right"),
                            )
                            .w_full()
                            .px(px(space::XXS))
                            .truncate(),
                        ),
                );
            }
            editrow = editrow.child(
                described(
                    button(&format!("{tag}-plus"), "+", cx, move |w, win, cx| {
                        w.bump(id, col, 1, win, cx)
                    }),
                    hint("增大偏移", "Increase offset"),
                )
                .w(px(OFFSET_STEP_WIDTH))
                .flex_none(),
            );
            if let Axis::Regular { hz } | Axis::Frames { fps: hz, .. } = axis {
                let ms = concise(line.delta as f64 * 1000. / hz);
                editrow = editrow.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(t.accent))
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{ms} ms")),
                );
            }
            if editing && let Some(error) = &w.pane.error {
                adjustment_error = Some(format!("{name}: {}", status(error, en)));
            }
            adjustments = adjustments.child(editrow);
        }
    }
    if c.offsets {
        let offset_actions = action_group().child(
            button(
                &format!("{prefix}-reset"),
                if en { "Zero" } else { "归零" },
                cx,
                move |w, _, _| {
                    w.pane.editor = None;
                    w.pane.error = None;
                    if let Some(doc) = w.current_mut() {
                        for l in &mut doc.charts[id].lines {
                            l.set_delta(0);
                        }
                        doc.output = None;
                    }
                },
            )
            .with_size(Size::Small),
        );
        body = body.child(
            offset_panel
                .child(
                    offset_rail.child(
                        offset_actions.child(
                            button(
                                &format!("{prefix}-collapse-offset"),
                                if en { "Collapse" } else { "收起" },
                                cx,
                                move |w, _, _| {
                                    w.pane.editor = None;
                                    w.pane.error = None;
                                    if let Some(doc) = w.current_mut() {
                                        doc.charts[id].offsets = false;
                                    }
                                },
                            )
                            .with_size(Size::Small)
                            .primary(),
                        ),
                    ),
                )
                .child(adjustments),
        );
        if let Some(error) = adjustment_error {
            body = body.child(div().text_color(rgb(t.danger)).child(error));
        }
    }
    body.child(legend)
        .child(plot_frame(d, id, w, style, en, cx))
        .into_any_element()
}
pub fn render(context: &PageContext<'_>, w: &PlotWorkspace, cx: &mut Cx<'_>) -> AnyElement {
    let content = render_content(context, w, cx);
    if w.pane.import_owner != Some(w.pane.active)
        && !(w.pane.active != 0 && w.pane.entry == SourcePage::Csv)
    {
        return content;
    }
    div()
        .relative()
        .size_full()
        .child(content)
        .child(csv_dialog::dialog(
            w,
            context.tokens,
            context.language == janus_services::Language::English,
            cx,
        ))
        .into_any_element()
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
        .px(px(space::MD))
        .py(px(space::SM))
        .text_color(rgb(t.ink));
    let Some(d) = w.current() else {
        return root
            .child(source_page(w, t, en, context.mock(), cx))
            .into_any_element();
    };
    if d.data.x.is_empty() {
        return root.into_any_element();
    }
    let utc = context.preferences.applied().utc;
    let zone = if utc || !matches!(d.data.axis, Axis::Time { unix: true, .. }) {
        jiff::tz::TimeZone::UTC
    } else {
        janus_core::time::system_zone()
    };
    let chart_style = ChartStyle {
        tokens: t,
        zone: &zone,
    };
    let function = w.functions.get(&w.pane.active);
    let source_actions = action_group().child(csv_file_button(en, false, cx));
    let source_actions = if function.is_some() {
        source_actions.child(hardware::manage(en, cx))
    } else if w.pane.active == LIVE_TAB
        && let Some(u) = &w.uart
    {
        source_actions.child(hardware::selector(u, en, cx))
    } else {
        source_actions.child(button(
            "switch-source",
            if en { "Sources" } else { "切换数据源" },
            cx,
            |w, _, _| w.show_sources(),
        ))
    };
    let mut header = toolbar()
        .pb(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(source_actions);
    let mut details = toolbar()
        .text_size(px(TOOLBAR_TEXT_SIZE))
        .text_color(rgb(t.ink_muted));
    if let Some(f) = function {
        details = details.child(functions::rate_editor(w, f, en, cx));
    }
    if let Some(source) = &d.source {
        details = details.child(choices::binding_details(source, en));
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
        details = details.child(
            Button::new("plot-live-review-source")
                .h(px(TOOLBAR_HEIGHT))
                .link()
                .label(action)
                .on_click(pane::listen(cx, move |app, _, _, cx| {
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
                })),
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
        let mut transport = action_group().child(
            button("pause", action, cx, |w, _, _| {
                let tab = w.pane.active;
                if let Some(wave) = w.device_waves.get_mut(&tab) {
                    if let Some((_, doc)) = w.csv.documents.get_mut(&tab) {
                        wave.toggle_pause(doc);
                    }
                } else if let Some(doc) = w.current_mut() {
                    doc.toggle_live_pause();
                }
            })
            .tooltip(hint),
        );
        if !d.follow && !d.paused {
            transport = transport.child(button(
                "follow",
                if en { "Follow latest" } else { "跟随最新" },
                cx,
                |w, _, _| {
                    if let Some(doc) = w.current_mut() {
                        doc.latest();
                    }
                },
            ));
        }
        header = header.child(crate::plot_smoke::probe(
            transport,
            crate::plot_smoke::Control::Pause,
            0,
        ));
    }
    if let Some((skip, header_enabled)) = d.import {
        let axis_caption = match d.data.axis {
            Axis::Regular { hz } => format!("{} Hz", concise(hz)),
            Axis::Time { unix: true, .. } => match (utc, en) {
                (true, _) => "Timestamp · UTC".into(),
                (false, true) => "Timestamp · Local".into(),
                (false, false) => "时间戳 · 本地".into(),
            },
            Axis::Time { .. } => "Time · s".into(),
            Axis::Frames { .. } => preview_axis(&d.data.axis, en).into(),
            Axis::Index => {
                if en {
                    "Row index".to_owned()
                } else {
                    "行号".to_owned()
                }
            }
        };
        let header_caption = match (en, header_enabled) {
            (true, true) => "Header",
            (true, false) => "No header",
            (false, true) => "含表头",
            (false, false) => "无表头",
        };
        let mut import = action_group().flex_wrap().max_w_full();
        for (i, title) in [
            if en {
                format!("Rate  {axis_caption}")
            } else {
                format!("采样  {axis_caption}")
            },
            if en {
                format!("Skip {skip}")
            } else {
                format!("跳过 {skip} 行")
            },
            header_caption.to_owned(),
        ]
        .into_iter()
        .enumerate()
        {
            import = import.child(button(
                &format!("edit-csv-{i}"),
                title,
                cx,
                move |w, win, cx| w.edit_draft(i, win, cx),
            ));
        }
        details = details.child(import);
    }
    let mut playback = toolbar();
    if w.csv.documents.contains_key(&w.pane.active) && d.time_base().is_some() {
        header = header.child(button(
            "playback-toggle",
            if en { "Playback" } else { "回放" },
            cx,
            |w, _, _| {
                if let Some(doc) = w.current_mut() {
                    doc.playback_tools = !doc.playback_tools;
                }
            },
        ));
        playback = playback
            .child(
                action_group()
                    .child(button("seek-back", "−1 s", cx, |w, _, _| {
                        if let Some(d) = w.current_mut() {
                            d.seek(d.elapsed - 1.)
                        }
                    }))
                    .child(label(format!("{:.2} s", d.elapsed)))
                    .child(button("seek-forward", "+1 s", cx, |w, _, _| {
                        if let Some(d) = w.current_mut() {
                            d.seek(d.elapsed + 1.)
                        }
                    })),
            )
            .child(
                action_group()
                    .child(button(
                        "play",
                        if d.running {
                            if en { "Pause" } else { "暂停" }
                        } else {
                            if en { "Play" } else { "回放" }
                        },
                        cx,
                        |w, _, cx| w.play(cx),
                    ))
                    .child(button(
                        "stop",
                        if en { "Stop" } else { "停止" },
                        cx,
                        |w, _, _| {
                            if let Some(doc) = w.current_mut() {
                                doc.stop()
                            }
                        },
                    )),
            )
            .child(
                action_group()
                    .child(choices::speed(d.speed, w.pane.active, en, cx))
                    .child(button(
                        "loop",
                        if d.repeat {
                            if en { "Loop on" } else { "循环 · 开" }
                        } else {
                            if en { "Loop off" } else { "循环 · 关" }
                        },
                        cx,
                        |w, _, _| {
                            if let Some(doc) = w.current_mut() {
                                doc.repeat = !doc.repeat
                            }
                        },
                    )),
            );
    }
    let zooming = !d.charts.is_empty() && d.charts.iter().all(|chart| chart.box_zoom);
    if !d.charts.is_empty() {
        header = header.child(
            action_group()
                .child(button(
                    "workspace-zoom",
                    match (zooming, en) {
                        (true, true) => "Pan",
                        (true, false) => "平移模式",
                        (false, true) => "Box zoom",
                        (false, false) => "区间放大",
                    },
                    cx,
                    move |w, _, _| {
                        if let Some(doc) = w.current_mut() {
                            for chart in &mut doc.charts {
                                chart.box_zoom = !zooming;
                            }
                        }
                    },
                ))
                .child(button(
                    "workspace-reset",
                    if en { "Reset" } else { "复位" },
                    cx,
                    |w, _, _| {
                        w.pane.fixed_editor = None;
                        if let Some(doc) = w.current_mut() {
                            doc.reset_viewports();
                        }
                    },
                )),
        );
    }
    let link_name = if en { "Link X" } else { "联动 X 轴" };
    let stats_name = if en { "Statistics" } else { "显示统计" };
    details = details
        .child(toolbar_switch(
            "plot-link",
            link_name,
            d.linked,
            Document::set_linked,
            cx,
        ))
        .child(toolbar_switch(
            "plot-stats",
            stats_name,
            d.show_stats,
            |doc, v| doc.show_stats = v,
            cx,
        ));
    let identity = w.toolbar_identity(d, en);
    let add_index = 1 + usize::from(identity.is_some());
    header =
        crate::plot_smoke::probe(header, crate::plot_smoke::Control::Add, add_index).child(button(
            "add-chart",
            if en { "Add chart" } else { "添加图表" },
            cx,
            |w, _, _| {
                w.pane.editor = None;
                w.pane.fixed_editor = None;
                w.pane.error = None;
                if let Some(doc) = w.current_mut() {
                    doc.begin_chart();
                }
            },
        ));
    // Use the committed source, not the picker draft or clipped tab caption.
    // An intrinsic-width item moves intact to the next toolbar line before
    // ellipsizing a name that exceeds even the full workspace width.
    if let Some(identity) = identity {
        header = header.child(
            div()
                .id("plot-source-identity")
                .flex_none()
                .max_w_full()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_sm()
                .child(identity.clone())
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(identity.clone()).build(window, cx)
                }),
        );
    }
    let measured = w.pane.legend_columns.clone();
    let header = div()
        .w_full()
        .min_w_0()
        .flex_none()
        .on_children_prepainted(move |children, window, _| {
            if let Some(header) = children.first() {
                let next = grid::columns(header.size.width.into());
                if measured.replace(next) != next {
                    window.refresh();
                }
            }
        })
        .child(header.w_full().min_w_0());
    root = root.child(header).child(details.flex_none());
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
        return root
            .child(add_chart::panel(d, draft, w.pane.active, t, en, cx))
            .into_any_element();
    }
    if let Some(f) = function
        && d.charts.is_empty()
    {
        return root
            .child(functions::available(f, t, en, cx))
            .into_any_element();
    }
    if let Some(output) = &d.output {
        root = root.child(
            card(t)
                .child(label(format!(
                    "{} · {} {}",
                    if en { "CSV snapshot" } else { "CSV 快照" },
                    output.len(),
                    if en { "bytes" } else { "字节" }
                )))
                .child(
                    row()
                        .child(button(
                            "save-csv",
                            if en {
                                "Save CSV as…"
                            } else {
                                "另存 CSV…"
                            },
                            cx,
                            |w, _, cx| {
                                if let Some(text) = w.current().and_then(|d| d.output.clone()) {
                                    w.save(Export::Csv(text), cx);
                                }
                            },
                        ))
                        .child(button(
                            "close-preview",
                            if en { "Close snapshot" } else { "关闭快照" },
                            cx,
                            |w, _, _| {
                                if let Some(d) = w.current_mut() {
                                    d.output = None;
                                }
                            },
                        )),
                )
                .child(label(output.lines().take(6).collect::<Vec<_>>().join("\n"))),
        );
    }
    // Separate the draft scroll from the per-document chart viewport. Reveal once
    // on commit, accounting for optional rows and an open CSV snapshot above it.
    root = root.track_scroll(&d.chart_scroll);
    if let Some(index) = d.reveal_chart.take() {
        let prior = 2
            + usize::from(d.playback_tools || d.running)
            + usize::from(d.notice.is_some())
            + usize::from(w.pane.error.is_some())
            + usize::from(d.output.is_some());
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
        assert!(chart_header_control("chart-1-zoom"));
        assert!(chart_header_control("chart-2-remove"));
        assert!(!chart_header_control("chart-2-apply-swap"));
    }

    #[test]
    fn csv_parameter_spans_reflow_without_changing_order() {
        assert_eq!(csv_field_spans(200.), [12; 4]);
        assert_eq!(csv_field_spans(400.), [6; 4]);
        assert_eq!(csv_field_spans(800.), [3, 3, 2, 4]);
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
                "time,IR\n1",
                "第 3 行：需要 2 列，实际 1 列",
                "Row 3: expected 2 columns, found 1",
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
