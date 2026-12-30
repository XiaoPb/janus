//! Shared Plot drawing adapter for bounded, already-decoded dashboard signals.
use super::super::export::Trace;
use super::*;
use std::{cell::RefCell, time::Instant};
type Range = (i64, i64);
type Scales = Vec<(u32, Option<YProjection>, bool)>;
type FocusAndWidth = (gpui_kit::FocusHandle, Rc<Cell<usize>>);
const MAX_SNAPSHOTS: usize = 8;
// A separate cap on retained immutable sample payloads (not process RSS).
const SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
const QUANTUM: i64 = 1_000_000;
const HISTORY_LIMIT: usize = 32;

pub(crate) struct Signal {
    pub name: String,
    pub group: Option<u8>,
    pub points: Vec<(Instant, Option<f64>, bool)>,
}
struct Input {
    data: Dataset,
    breaks: Vec<usize>,
    group: Option<u8>,
}

fn data(origin: Instant, s: Signal) -> Option<Input> {
    let mut x = Vec::with_capacity(s.points.len());
    let mut values = Vec::with_capacity(s.points.len());
    let mut breaks = Vec::new();
    for (time, v, gap) in s.points {
        let ns = if time >= origin {
            i128::try_from(time.duration_since(origin).as_nanos()).ok()?
        } else {
            -i128::try_from(origin.duration_since(time).as_nanos()).ok()?
        };
        let t = i64::try_from(ns).ok()?;
        t.checked_add(QUANTUM)?;
        // Never silently discard a regressive sample. Identical timestamps are legal.
        if x.last().is_some_and(|prev| *prev > t) {
            return None;
        }
        if gap {
            breaks.push(x.len());
        }
        x.push(t);
        values.push(v.filter(|v| v.is_finite()));
    }
    Some(Input {
        group: s.group,
        breaks,
        data: Dataset {
            axis: Axis::Time {
                unix: false,
                quantum: QUANTUM,
            },
            source_x: None,
            blank_cells: values.iter().filter(|v| v.is_none()).count(),
            na_cells: 0,
            x,
            names: vec![s.name],
            values: vec![values],
        },
    })
}

fn available(inputs: &[Input]) -> Option<Range> {
    let (lo, hi) = inputs
        .iter()
        .filter(|s| !s.data.x.is_empty())
        .map(|s| s.data.extent())
        .reduce(|(a, b), (x, y)| (a.min(x), b.max(y)))?;
    (hi.checked_sub(lo)? > 0).then_some((lo, hi))
}

// A cursor strictly inside an explicitly broken interval is not a measurement.
pub(super) fn sample(
    data: &Dataset,
    breaks: &[usize],
    col: usize,
    x: i64,
    delta: i64,
) -> Option<(i64, Option<f64>)> {
    if data.x.is_empty() {
        return None;
    }
    let target = x.checked_sub(delta)?;
    let next = data.x.partition_point(|&v| v < target);
    if next > 0
        && next < data.x.len()
        && data.x[next] != target
        && (breaks.binary_search(&next).is_ok()
            || data.values[col][next - 1].is_none()
            || data.values[col][next].is_none())
    {
        return None;
    }
    let i = data.nearest(x, delta)?;
    Some((data.x[i], data.values[col][i]))
}

pub(super) fn project_snapshot(
    data: &Dataset,
    snapshot: &DashboardSnapshot,
    c: &Chart,
    t: Tokens,
    overview: bool,
) -> Vec<Trace> {
    let range = if overview { snapshot.extent } else { c.range };
    let windows = c
        .lines
        .iter()
        .filter(|l| l.visible)
        .map(|l| {
            (
                l,
                data.window_with_breaks(l.col, range, l.delta, &snapshot.breaks[l.col]),
            )
        })
        .collect::<Vec<_>>();
    project_windows(c, t, overview, range, windows.iter().map(|(l, w)| (*l, w)))
}

fn payload(d: &Document) -> usize {
    let Some(snapshot) = d.dashboard_snapshot.as_ref() else {
        return 0;
    };
    d.data.x.capacity() * size_of::<i64>()
        + d.data
            .values
            .iter()
            .map(|v| v.capacity() * size_of::<Option<f64>>())
            .sum::<usize>()
        + d.data.names.iter().map(String::capacity).sum::<usize>()
        + snapshot
            .breaks
            .iter()
            .map(|v| v.capacity() * size_of::<usize>())
            .sum::<usize>()
}

fn snapshot_cost(inputs: &[Input], range: Range) -> (usize, usize) {
    let mut clocks = Vec::with_capacity(inputs.len());
    let mut bytes = 0;
    for input in inputs {
        let data = &input.data;
        let start = data.x.partition_point(|&v| v < range.0);
        let end = data.x.partition_point(|&v| v < range.1);
        if start == end {
            continue;
        }
        let x = &data.x[start..end];
        if !clocks.contains(&x) {
            bytes += size_of_val(x);
            clocks.push(x);
        }
        bytes += data.names[0].len() + size_of_val(&data.values[0][start..end]);
        let gaps = input.breaks.partition_point(|&v| v < end)
            - input.breaks.partition_point(|&v| v < start);
        bytes += gaps * size_of::<usize>();
    }
    (clocks.len(), bytes)
}

impl CsvTabs {
    fn snapshot_capacity(&self, n: usize, bytes: usize) -> bool {
        let mut used = 0;
        let mut count = 0;
        for (_, d) in self
            .documents
            .values()
            .filter(|(_, d)| d.dashboard_snapshot.is_some())
        {
            count += 1;
            used += payload(d);
        }
        n > 0
            && n <= MAX_SNAPSHOTS.saturating_sub(count)
            && bytes <= SNAPSHOT_BYTES.saturating_sub(used)
            && self.next.checked_add(n).is_some()
    }
    // Publish all timelines together. This path does not consume file quota or
    // register a path, live source, device waveform, or MCP candidate.
    fn insert_snapshots(&mut self, docs: Vec<Document>) -> Option<usize> {
        if docs.iter().any(|d| d.dashboard_snapshot.is_none())
            || !self.snapshot_capacity(docs.len(), docs.iter().map(payload).sum())
        {
            return None;
        }
        let first = self.next;
        self.next += docs.len();
        for (id, d) in (first..self.next).zip(docs) {
            self.documents.insert(id, (d.data.names.join(" · "), d));
        }
        Some(first)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Camera {
    range: Option<Range>,
    brush: Option<Range>,
    scale: f64,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            range: None,
            brush: None,
            scale: 1.,
        }
    }
}
#[derive(Clone, Copy)]
struct Drag {
    mode: zoom::Mode,
    start: i64,
    start_x: Pixels,
    view: Range,
    domain: Range,
    extent: Range,
    preview: Option<Range>,
}
#[derive(Default)]
struct View {
    camera: Camera,
    cursor: Option<(i64, Option<f32>)>,
    down: Option<Drag>,
    history: Vec<Camera>,
    redo: Vec<Camera>,
    wheel: Option<Instant>,
    hidden: [bool; MAX_TRACES],
    box_zoom: bool,
}
impl View {
    fn commit(&mut self, next: Camera, wheel: Option<Instant>) {
        self.down = None;
        if next == self.camera {
            return;
        }
        let merge = wheel.zip(self.wheel).is_some_and(|(now, prev)| {
            now.saturating_duration_since(prev) < Duration::from_millis(250)
        });
        if !merge {
            if self.history.len() == HISTORY_LIMIT {
                self.history.remove(0);
            }
            self.history.push(self.camera);
        }
        self.camera = next;
        self.redo.clear();
        self.wheel = wheel;
        self.cursor = None;
    }
    fn undo(&mut self) {
        self.down = None;
        self.wheel = None;
        self.cursor = None;
        if let Some(previous) = self.history.pop() {
            self.redo.push(self.camera);
            self.camera = previous
        }
    }
    fn redo(&mut self) {
        self.down = None;
        self.wheel = None;
        self.cursor = None;
        if let Some(next) = self.redo.pop() {
            self.history.push(self.camera);
            self.camera = next;
        }
    }
    fn preview(&self, extent: Range) -> (Range, Option<Range>) {
        let range = self.camera.range.unwrap_or(extent);
        if let Some(drag) = self.down {
            match drag.mode {
                zoom::Mode::ZoomPlot | zoom::Mode::SelectPlot | zoom::Mode::SelectOverview => {
                    (drag.view, drag.preview)
                }
                _ => (drag.preview.unwrap_or(drag.view), None),
            }
        } else {
            (range, self.camera.brush)
        }
    }
    fn finish(&mut self, x: i64) {
        let Some(d) = self.down.take() else { return };
        if let Some(r) = d.target(x) {
            let mut next = self.camera;
            if d.mode == zoom::Mode::SelectPlot {
                next.range = Some(d.view);
                next.brush = Some(r)
            } else {
                if r == d.view {
                    return;
                }
                next.range = Some(r);
                next.brush = None
            }
            self.commit(next, None)
        }
    }
}
impl Drag {
    fn position(self, bounds: Bounds<Pixels>, x: Pixels) -> Option<i64> {
        if f32::from(x - self.start_x).abs() < space::XS {
            Some(self.start)
        } else {
            chart_x(bounds, x, self.domain)
        }
    }
    fn target(self, x: i64) -> Option<Range> {
        zoom::target(
            self.mode,
            self.view,
            self.start,
            x,
            x != self.start,
            self.extent,
            QUANTUM,
        )
    }
    fn overview(self) -> bool {
        matches!(
            self.mode,
            zoom::Mode::StartOverview
                | zoom::Mode::EndOverview
                | zoom::Mode::MoveOverview
                | zoom::Mode::SelectOverview
        )
    }
}
pub(crate) struct Views {
    origin: Instant,
    items: BTreeMap<u32, View>,
    generation: Rc<()>,
    handles: RefCell<BTreeMap<u32, FocusAndWidth>>,
}
impl Default for Views {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            items: Default::default(),
            generation: Rc::new(()),
            handles: Default::default(),
        }
    }
}
impl Views {
    #[cfg(test)]
    pub(crate) fn seed_dashboard_view_for_test(&mut self, id: u32) {
        let view = self.items.entry(id).or_default();
        view.commit(
            Camera {
                range: Some((100, 400)),
                brush: Some((180, 260)),
                scale: 1.5,
            },
            None,
        );
        view.hidden[1] = true;
    }

    #[cfg(test)]
    pub(crate) fn dashboard_view_for_test(
        &self,
        id: u32,
    ) -> Option<(Option<(i64, i64)>, Option<(i64, i64)>, f64, bool, usize)> {
        self.items.get(&id).map(|v| {
            (
                v.camera.range,
                v.camera.brush,
                v.camera.scale,
                v.hidden[1],
                v.history.len(),
            )
        })
    }
    pub(crate) fn retain_views(&mut self, keep: impl Fn(u32) -> bool) {
        self.items.retain(|&id, v| {
            v.down = None;
            v.cursor = None;
            v.wheel = None;
            keep(id)
        });
        self.handles.get_mut().retain(|&id, _| keep(id));
        self.generation = Rc::new(())
    }
}
#[derive(Clone)]
struct Owner {
    generation: Rc<()>,
    id: u32,
}
impl Owner {
    fn valid(&self, a: &JanusApp) -> bool {
        a.route == crate::Route::Dashboard
            && Rc::ptr_eq(&a.dashboard.charts.generation, &self.generation)
    }
    fn view<'a>(&self, a: &'a mut JanusApp) -> Option<&'a mut View> {
        self.valid(a)
            .then(|| a.dashboard.charts.items.entry(self.id).or_default())
    }
}

// Group by exact X only. Padding asynchronous devices with blanks would
// create false breaks, and matching by ordinal would change sample times.
fn documents(inputs: &[Input], chart: &Chart) -> Vec<Document> {
    let range = chart.range;
    let mut batches: Vec<(Dataset, Vec<Vec<usize>>, Vec<Line>)> = vec![];
    for (input, line) in inputs.iter().zip(&chart.lines) {
        let s = &input.data;
        let start = s.x.partition_point(|&v| v < range.0);
        let end = s.x.partition_point(|&v| v < range.1);
        if start == end {
            continue;
        }
        let x = &s.x[start..end];
        let index = batches
            .iter()
            .position(|(d, _, _)| d.x == x)
            .unwrap_or_else(|| {
                batches.push((
                    Dataset {
                        axis: s.axis.clone(),
                        source_x: None,
                        blank_cells: 0,
                        na_cells: 0,
                        x: x.to_vec(),
                        names: vec![],
                        values: vec![],
                    },
                    vec![],
                    vec![],
                ));
                batches.len() - 1
            });
        let (dataset, breaks, lines) = &mut batches[index];
        let values = s.values[0][start..end].to_vec();
        dataset.blank_cells += values.iter().filter(|v| v.is_none()).count();
        dataset.names.push(s.names[0].clone());
        dataset.values.push(values);
        let first = input.breaks.partition_point(|&v| v < start);
        let last = input.breaks.partition_point(|&v| v < end);
        breaks.push(
            input.breaks[first..last]
                .iter()
                .map(|&k| k - start)
                .collect(),
        );
        let mut l = line.clone();
        l.col = lines.len();
        lines.push(l);
    }
    batches
        .into_iter()
        .map(|(data, breaks, lines)| {
            let mut doc = Document::build(data);
            doc.dashboard_snapshot = Some(DashboardSnapshot {
                extent: range,
                breaks,
            });
            let c = &mut doc.charts[0];
            c.lines = lines;
            c.range = range;
            c.selection = chart.selection;
            c.scale = chart.scale;
            doc
        })
        .collect()
}

fn open(app: &mut JanusApp, inputs: &[Input], chart: &Chart) {
    let w = &mut app.plot_workspace;
    if w.pane.pending || w.pane.confirming_csv {
        return;
    }
    let mut docs = documents(inputs, chart);
    for doc in &mut docs {
        w.defaults.apply(doc)
    }
    if let Some(id) = w.csv.insert_snapshots(docs) {
        w.select_tab(id);
        app.goto(crate::Route::Plot)
    }
}

fn interaction(
    owner: Owner,
    range: Range,
    extent: Range,
    overview: bool,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: &gpui_kit::FocusHandle,
    cx: &Context<JanusApp>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let down = bounds.clone();
    let track = bounds.clone();
    let up = bounds.clone();
    let id = owner.id;
    let key = owner.clone();
    let press = owner.clone();
    let motion = owner.clone();
    let release = owner.clone();
    let leave = owner.clone();
    let outside = owner.clone();
    let handle = focus.clone();
    let domain = if overview { extent } else { range };
    let plot = div()
        .id((
            if overview {
                "board-overview"
            } else {
                "board-chart"
            },
            id as u64,
        ))
        .relative()
        .w_full()
        .overflow_hidden();
    let plot = if overview {
        plot
    } else {
        plot.track_focus(focus)
            .on_key_down(cx.listener(move |a, e: &KeyDownEvent, _, cx| {
                let Some(v) = key.view(a) else { return };
                let mods = e.keystroke.modifiers;
                match e.keystroke.key.as_str() {
                    "escape" if v.down.is_some() => {
                        v.down = None;
                    }
                    "z" if mods.control || mods.platform => {
                        if mods.shift {
                            v.redo()
                        } else {
                            v.undo()
                        }
                    }
                    "left" | "right" => {
                        let direction = if e.keystroke.key == "left" { -1 } else { 1 };
                        if let Some(next) =
                            nudge_range(range, extent, direction, mods.shift, mods.alt, QUANTUM)
                            && next != range
                        {
                            v.commit(
                                Camera {
                                    range: Some(next),
                                    brush: None,
                                    ..v.camera
                                },
                                None,
                            )
                        }
                    }
                    "up" | "down" => {
                        let scale = (v.camera.scale
                            * if e.keystroke.key == "up" { 1.25 } else { 0.8 })
                        .clamp(0.125, 32.);
                        v.commit(Camera { scale, ..v.camera }, None)
                    }
                    "home" => v.commit(Camera::default(), None),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify()
            }))
    };
    plot.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |a, e: &MouseDownEvent, window, cx| {
            let Some(b) = down.get() else { return };
            let Some(start) = chart_x(b, e.position.x, domain) else {
                return;
            };
            let Some(v) = press.view(a) else { return };
            window.focus(&handle, cx);
            v.cursor = None;
            v.wheel = None;
            if e.click_count >= 2 {
                v.commit(Camera::default(), None)
            } else {
                let mode = if overview {
                    let width = f32::from(b.size.width);
                    let project = |x: i64| {
                        width * ((x - extent.0) as f64 / (extent.1 - extent.0) as f64) as f32
                    };
                    zoom::hit_overview(
                        f32::from(e.position.x - b.origin.x),
                        project(range.0),
                        project(range.1),
                        space::SM,
                    )
                } else if e.modifiers.shift {
                    zoom::Mode::SelectPlot
                } else if v.box_zoom && !e.modifiers.alt {
                    zoom::Mode::ZoomPlot
                } else {
                    zoom::Mode::PanPlot
                };
                v.down = Some(Drag {
                    mode,
                    start,
                    start_x: e.position.x,
                    view: range,
                    domain,
                    extent,
                    preview: None,
                });
            }
            cx.stop_propagation();
            cx.notify()
        }),
    )
    .on_mouse_move(cx.listener(move |a, e: &gpui_kit::MouseMoveEvent, _, cx| {
        let Some(b) = track.get() else { return };
        let Some(v) = motion.view(a) else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            v.down = None
        }
        if let Some(d) = v.down.as_mut() {
            if d.overview() != overview {
                return;
            }
            let Some(x) = d.position(b, e.position.x) else {
                return;
            };
            let next = d.target(x);
            if d.preview == next {
                return;
            }
            d.preview = next;
        } else {
            if overview || e.pressed_button.is_some() {
                return;
            }
            let Some(x) = chart_x(b, e.position.x, range) else {
                return;
            };
            let y = (f32::from(e.position.y - b.origin.y) / f32::from(b.size.height).max(1.))
                .clamp(0., 1.);
            let cursor = Some((x.min(range.1 - 1), Some(y)));
            if v.cursor == cursor {
                return;
            }
            v.cursor = cursor;
        }
        cx.notify()
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(move |a, e: &MouseUpEvent, _, cx| {
            let Some(v) = release.view(a) else { return };
            let Some(d) = v.down.filter(|d| d.overview() == overview) else {
                return;
            };
            if let Some(x) = up.get().and_then(|b| d.position(b, e.position.x)) {
                v.finish(x)
            } else {
                v.down = None
            }
            cx.stop_propagation();
            cx.notify()
        }),
    )
    .on_mouse_up_out(
        MouseButton::Left,
        cx.listener(move |a, _: &MouseUpEvent, _, cx| {
            if outside.valid(a)
                && let Some(v) = a.dashboard.charts.items.get_mut(&id)
                && v.down.is_some_and(|d| d.overview() == overview)
            {
                v.down = None;
                cx.notify()
            }
        }),
    )
    .on_hover(cx.listener(move |a, over: &bool, _, cx| {
        if !*over
            && !overview
            && leave.valid(a)
            && let Some(v) = a.dashboard.charts.items.get_mut(&id)
            && v.cursor.take().is_some()
        {
            cx.notify()
        }
    }))
    .on_scroll(cx.listener(move |a, e: &gpui_kit::ScrollEvent, _, cx| {
        if overview || !(e.modifiers.control || e.modifiers.platform) {
            return;
        }
        let Some(x) = bounds.get().and_then(|b| chart_x(b, e.position.x, range)) else {
            return;
        };
        let delta = f32::from(e.delta.pixel_delta(px(space::MD)).y);
        if delta == 0. {
            return;
        }
        let Some(v) = owner.view(a) else { return };
        if v.down.is_some() {
            return;
        }
        let mut next = v.camera;
        if e.modifiers.shift {
            next.scale = (next.scale * if delta > 0. { 1.25 } else { 0.8 }).clamp(0.125, 32.);
            v.commit(next, None)
        } else {
            let updated = wheel_range(range, extent, x, delta > 0.);
            if updated != range {
                next.range = Some(updated);
                next.brush = None;
                v.commit(next, Some(Instant::now()))
            }
        }
        cx.stop_propagation();
        cx.notify()
    }))
}

// Keep original bounds and statistics. Only the draw list is decimated.
// A break inside a bucket starts a new run before taking extrema.
fn compact(window: &mut WindowData, range: Range, buckets: usize) {
    if window.points.len() <= buckets * 4 {
        return;
    }
    let bucket =
        |x: i64| ((x - range.0) as i128 * buckets as i128 / (range.1 - range.0) as i128) as usize;
    let mut out = Vec::with_capacity(buckets * 4);
    let mut start = 0;
    while start < window.points.len() {
        let k = bucket(window.points[start].0);
        let mut end = start + 1;
        let mut min = start;
        let mut max = start;
        while let Some(&(x, y, false)) = window.points.get(end) {
            if bucket(x) != k {
                break;
            }
            if y < window.points[min].1 {
                min = end
            }
            if y > window.points[max].1 {
                max = end
            }
            end += 1;
        }
        let mut extrema = [start, min, max, end - 1];
        extrema.sort_unstable();
        let mut previous = None;
        for i in extrema {
            if previous != Some(i) {
                out.push(window.points[i]);
                previous = Some(i)
            }
        }
        start = end;
    }
    window.points = out;
}

fn project_inputs(
    inputs: &[Input],
    c: &Chart,
    t: Tokens,
    range: Range,
    overview: bool,
    buckets: usize,
) -> (Vec<Trace>, Scales) {
    let windows = c
        .lines
        .iter()
        .filter(|l| l.visible)
        .map(|l| {
            let s = &inputs[l.col];
            let mut win = s.data.window_with_breaks(0, range, 0, &s.breaks);
            compact(&mut win, range, buckets);
            (l, win)
        })
        .collect::<Vec<_>>();
    let scales = y_axes_from_bounds(
        c,
        t,
        windows
            .iter()
            .map(|(l, w)| (l.col, (w.stats.n > 0).then_some((w.stats.min, w.stats.max)))),
    );
    let traces = project_windows(c, t, overview, range, windows.iter().map(|(l, w)| (*l, w)));
    (traces, scales)
}

struct LegendItem {
    value: String,
    time: String,
    delta: String,
    exact: String,
}

// Widths depend on the card and static series configuration only. Leave
// room for a compact signed exponent, then optional cursor/brush columns.
#[derive(Debug, PartialEq)]
struct LegendSlots {
    name: f32,
    value: f32,
    time: f32,
    delta: f32,
}

impl LegendSlots {
    fn new(width: f32, count: usize, caption: &str) -> Self {
        let n = count.max(1) as f32;
        let slot = ((width - space::XS * (n - 1.)) / n).max(0.);
        let digit = AXIS_TEXT_SIZE * 0.64;
        let caption_width = caption
            .chars()
            .map(|c| if c.is_ascii() { digit } else { AXIS_TEXT_SIZE })
            .sum::<f32>()
            + space::SM;
        let name = caption_width.min(slot * 0.45);
        let value = (digit * 13. + space::XS).min(slot - name);
        let extra = (slot - name - value).max(0.);
        // Below a useful minimum, the complete reading remains on hover.
        let (time, delta) = if extra >= digit * 16. {
            (
                (extra * 0.5).min(digit * 17.),
                (extra * 0.5).min(digit * 18.),
            )
        } else {
            (0., 0.)
        };
        Self {
            name,
            value,
            time,
            delta,
        }
    }

    fn width(&self) -> f32 {
        self.name + self.value + self.time + self.delta
    }
}

/// Keep the value visible when a field name is unusually long. The full name
/// and unrounded values live in the tooltip, not a second sample query.
fn legend_name(name: &str) -> String {
    compact_trace_name(name, 36)
}

fn legend_time(exact: &str) -> String {
    // Dashboard x is relative host time. Only remove insignificant trailing
    // zeroes; the remaining decimals preserve the full nanosecond precision.
    if let Some(seconds) = exact.strip_suffix(" s")
        && seconds.contains('.')
    {
        return format!("{} s", seconds.trim_end_matches('0').trim_end_matches('.'));
    }
    exact.to_owned()
}

fn legend_item(s: &Input, range: Range, cursor: Option<i64>, brush: Option<Range>) -> LegendItem {
    use crate::pages::dashboard::compact_number;
    let d = &s.data;
    let at = |x| sample(d, &s.breaks, 0, x, 0).filter(|(t, _)| (range.0..range.1).contains(t));
    let point = match cursor {
        Some(x) => at(x),
        None => {
            d.x.partition_point(|&v| v < range.1)
                .checked_sub(1)
                .filter(|&i| d.x[i] >= range.0)
                .map(|i| (d.x[i], d.values[0][i]))
        }
    };
    let value = point.and_then(|(_, v)| v);
    let compact = |v: Option<f64>| v.map(compact_number).unwrap_or_else(|| "—".into());
    let exact = |v: Option<f64>| v.map(|n| format!("{n:?}")).unwrap_or_else(|| "—".into());
    let mut label = LegendItem {
        value: compact(value),
        time: String::new(),
        delta: String::new(),
        exact: format!("{} {}", d.names[0], exact(value)),
    };
    if let Some((x, _)) = point
        && cursor.is_some()
    {
        let time = d.axis.display(x);
        label.time = legend_time(&time);
        label.exact.push_str(&format!(" · {time}"));
    }
    if let Some((left, right)) = brush {
        let dy = at(left)
            .and_then(|(_, a)| Some(at(right.min(range.1 - 1))?.1? - a?))
            .filter(|v| v.is_finite());
        label.delta = format!("ΔY {}", compact(dy));
        label.exact.push_str(&format!(" · ΔY {}", exact(dy)));
    }
    label
}

pub(crate) fn render(
    app: &JanusApp,
    id: u32,
    signals: Vec<Signal>,
    content_width: f32,
    height: f32,
    transparent: bool,
    t: Tokens,
    cx: &Context<JanusApp>,
) -> gpui_kit::Div {
    let views = &app.dashboard.charts;
    if !(1..=MAX_TRACES).contains(&signals.len()) {
        return div().child("—");
    }
    let Some(inputs) = signals
        .into_iter()
        .map(|s| data(views.origin, s))
        .collect::<Option<Vec<_>>>()
    else {
        return div().child("—");
    };
    let Some(extent) = available(&inputs) else {
        return div().child("—");
    };
    let owner = Owner {
        generation: views.generation.clone(),
        id,
    };
    let default = View::default();
    let v = views.items.get(&id).unwrap_or(&default);
    let (range, brush) = v.preview(extent);
    let en = app.language == janus_services::Language::English;
    let reset_owner = owner.clone();
    let reset = plot_icon_button(
        &format!("board-reset-{id}"),
        IconId::Latest,
        if en { "Reset" } else { "重置" },
    )
    .on_click(cx.listener(move |a, _, _, cx| {
        if let Some(v) = reset_owner.view(a) {
            v.commit(Camera::default(), None);
            cx.notify()
        }
    }));
    if range.0 < extent.0 || range.1 > extent.1 {
        return div()
            .flex()
            .items_center()
            .child(if en {
                "History expired"
            } else {
                "历史范围已失效"
            })
            .child(reset);
    }
    let (focus, width) = views
        .handles
        .borrow_mut()
        .entry(id)
        .or_insert_with(|| (cx.focus_handle(), Rc::new(Cell::new(512))))
        .clone();
    let first = &inputs.iter().find(|s| !s.data.x.is_empty()).unwrap().data;
    let mut c = Chart::new(first, 0..inputs.len());
    for (l, s) in c.lines.iter_mut().zip(&inputs) {
        l.y_group = s.group.map(usize::from);
        l.visible = !v.hidden[l.col]
    }
    c.range = range;
    c.scale = v.camera.scale;
    c.selection = v.camera.brush;
    let legend_height = AXIS_LINE_HEIGHT + space::XS;
    let show_overview = height - legend_height >= control::FORM * 6.;
    let overview_height = if show_overview {
        OVERVIEW_HEIGHT + space::XS
    } else {
        0.
    };
    let header = TOOLBAR_HEIGHT + space::XS;
    c.height =
        (height - AXIS_LINE_HEIGHT - header - overview_height - legend_height).max(space::SM);
    let (traces, scales) = project_inputs(&inputs, &c, t, range, false, width.get());
    let mut left = div().flex().flex_none();
    let mut right = div().flex().flex_none();
    for (i, &(color, axis, _)) in scales.iter().enumerate().rev() {
        if i % 2 == 0 {
            left = left.child(scale_labels(axis, &c, color, true, false))
        }
    }
    for (i, &(color, axis, _)) in scales.iter().enumerate() {
        if i % 2 == 1 {
            right = right.child(scale_labels(axis, &c, color, false, false))
        }
    }
    let ticks = x_ticks(&first.axis, range);
    let mut labels = div()
        .relative()
        .w_full()
        .h(px(AXIS_LINE_HEIGHT))
        .text_size(px(AXIS_TEXT_SIZE))
        .text_color(rgb(t.ink_muted));
    for (i, &(x, _)) in ticks.iter().enumerate() {
        let (offset, width) = tick_slot(&ticks, i);
        labels = labels.child(
            div()
                .absolute()
                .left(relative(offset))
                .w(relative(width))
                .truncate()
                .when(i > 0 && i + 1 < ticks.len(), |d| d.text_center())
                .when(i + 1 == ticks.len(), |d| d.text_right())
                .child(tick_label(&first.axis, x)),
        )
    }
    let bounds = Rc::new(Cell::new(None));
    let paint = bounds.clone();
    let art = projected_art(
        traces,
        ticks,
        range,
        range,
        brush,
        t,
        false,
        move |b, _, _| {
            width.set((f32::from(b.size.width) as usize).clamp(1, 4096));
            paint.set(Some(b))
        },
    );
    let high = app
        .preferences
        .appearance_for(crate::Route::Dashboard)
        .contrast;
    // Like Plot's inline legend, reserve a normal-flow strip above the
    // chart frame: neither a long label nor cursor text can cover the trace.
    let mut legend = div()
        .w_full()
        .min_w_0()
        .h(px(legend_height))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .gap(px(space::XS))
        .text_size(px(AXIS_TEXT_SIZE))
        .when(!transparent || high, |d| {
            d.bg(if high {
                rgb(t.surface)
            } else {
                chart_readout_background(t)
            })
        });
    for (i, s) in inputs.iter().enumerate() {
        let text = legend_item(s, range, v.cursor.map(|(x, _)| x), brush);
        let toggle = owner.clone();
        let color = if v.hidden[i] {
            t.ink_muted
        } else {
            channel_color(&t, c.lines[i].color)
        };
        let name = legend_name(&s.data.names[0]);
        let slots = LegendSlots::new(content_width, inputs.len(), &name);
        let cell = |width, label: String| {
            div()
                .w(px(width))
                .min_w_0()
                .flex_none()
                .truncate()
                .child(label)
        };
        legend = legend.child(
            div()
                .id(SharedString::from(format!("board-legend-{id}-{i}")))
                .flex()
                .items_center()
                .flex_none()
                .min_w_0()
                .w(px(slots.width()))
                .overflow_hidden()
                .cursor_pointer()
                .text_color(rgb(color))
                .child(cell(slots.name, name))
                .child(cell(slots.value, text.value).text_right())
                .when(slots.time > 0., |d| {
                    d.child(cell(slots.time, text.time).text_right())
                        .child(cell(slots.delta, text.delta).text_right())
                })
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(text.exact.clone()).build(window, cx)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |a, _: &MouseDownEvent, _, cx| {
                        if let Some(v) = toggle.view(a) {
                            v.hidden[i] = !v.hidden[i];
                            v.down = None;
                            cx.stop_propagation();
                            cx.notify()
                        }
                    }),
                ),
        )
    }
    let plot = interaction(owner.clone(), range, extent, false, bounds, &focus, cx)
        .debug_selector(move || format!("board-plot-{id}"))
        .h(px(c.height))
        .bg(crate::theme::glass::fill(
            t,
            t.surface,
            crate::theme::glass::Layer::Chart,
        ))
        .child(art)
        .child(
            div()
                .absolute()
                .inset_0()
                .child(zoom_overlay(false, range, range, brush, v.cursor, t)),
        );
    let mut center = div()
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(plot)
        .child(labels);
    if show_overview {
        let (traces, _) = project_inputs(&inputs, &c, t, extent, true, 256);
        let bounds = Rc::new(Cell::new(None));
        let paint = bounds.clone();
        let art = projected_art(
            traces,
            x_ticks(&first.axis, extent),
            extent,
            range,
            None,
            t,
            true,
            move |b, _, _| paint.set(Some(b)),
        );
        center = center.child(
            interaction(owner.clone(), range, extent, true, bounds, &focus, cx)
                .mt(px(space::XS))
                .h(px(OVERVIEW_HEIGHT))
                .child(art)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(zoom_overlay(true, extent, range, None, None, t)),
                ),
        );
    }
    let switch = owner.clone();
    let zoom = tinted_plot_icon_button(
        &format!("board-zoom-{id}"),
        IconId::Zoom,
        if en { "Box zoom" } else { "框选" },
        v.box_zoom.then_some(t.accent),
    )
    .selected(v.box_zoom)
    .on_click(cx.listener(move |a, _, _, cx| {
        if let Some(v) = switch.view(a) {
            v.box_zoom = !v.box_zoom;
            v.down = None;
            cx.notify()
        }
    }));
    let title = if en {
        "Open in Plot"
    } else {
        "在绘图中打开"
    };
    let (n, bytes) = snapshot_cost(&inputs, range);
    let can_open = v.down.is_none()
        && app.plot_workspace.csv.snapshot_capacity(n, bytes)
        && !app.plot_workspace.pane.pending
        && !app.plot_workspace.pane.confirming_csv;
    let button = plot_icon_button(&format!("board-open-plot-{id}"), IconId::Plot, title)
        .disabled(!can_open)
        .on_click(cx.listener(move |a, _, _, cx| {
            if owner.valid(a) && can_open {
                open(a, &inputs, &c);
                cx.notify()
            }
        }));
    let mut controls = div()
        .absolute()
        .bottom(px(space::XS))
        .left_0()
        .right_0()
        .flex()
        .items_center()
        .justify_end();
    if let Some(r) = brush {
        controls = controls.child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(METRIC_TEXT_SIZE))
                .child(selection_caption(
                    &Axis::Time {
                        unix: false,
                        quantum: QUANTUM,
                    },
                    r,
                    en,
                )),
        )
    }
    let toolbar = div()
        .absolute()
        .left_0()
        .right_0()
        .h(px(header))
        .child(controls.child(zoom).child(reset).child(button));
    div().size_full().flex().flex_col().child(legend).child(
        div()
            .relative()
            .w_full()
            .flex()
            .pt(px(header))
            .child(left)
            .child(center.child(toolbar.top(px(-header))))
            .child(right),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_legend_keeps_normal_names_and_bounds_long_names() {
        assert_eq!(
            legend_name("ALGO4 · HRV confidence Y1"),
            "ALGO4 · HRV confidence Y1"
        );
        let long = legend_name(&"超长字段".repeat(70));
        assert_eq!(long.chars().count(), 36);
        assert!(long.ends_with('…'));
    }
    #[test]
    fn layout_edit_retains_only_compatible_chart_cameras() {
        let mut views = Views::default();
        let old = views.generation.clone();
        let v = views.items.entry(7).or_default();
        v.hidden[1] = true;
        v.cursor = Some((5, None));
        v.history.push(v.camera);
        views.items.entry(8).or_default();
        views.retain_views(|id| id == 7);
        assert!(!Rc::ptr_eq(&old, &views.generation));
        assert!(!views.items.contains_key(&8));
        let v = &views.items[&7];
        assert!(v.hidden[1] && v.cursor.is_none());
        assert_eq!(v.history.len(), 1);
    }
    fn signal(ns: &[u64], gap: usize, name: &str) -> Input {
        let t = Instant::now();
        data(
            t,
            Signal {
                name: name.into(),
                group: Some(1),
                points: ns
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (t + Duration::from_nanos(*n), Some(i as f64), i == gap))
                    .collect(),
            },
        )
        .unwrap()
    }
    #[test]
    fn same_time_gaps_are_not_missing_rows_and_different_clocks_are_independent() {
        let inputs = [
            signal(&[0, 10, 10, 20], 1, "A [mV]"),
            signal(&[0, 10, 10, 20], 2, "B"),
            signal(&[0, 15, 20], 1, "C"),
        ];
        let mut c = Chart::new(&inputs[0].data, 0..3);
        c.lines[0].y_group = Some(1);
        c.lines[1].y_group = Some(1);
        c.lines[1].visible = false;
        c.range = (1, 20);
        c.scale = 2.;
        c.selection = Some((4, 18));
        let docs = documents(&inputs, &c);
        assert_eq!(docs.len(), 2);
        assert_eq!(
            snapshot_cost(&inputs, c.range),
            (2, docs.iter().map(payload).sum())
        );
        let d = &docs[0];
        assert!(
            d.dashboard_snapshot.is_some()
                && !d.uart
                && d.original_file.is_none()
                && d.source.is_none()
        );
        assert_eq!(d.data.x, vec![10, 10]);
        assert_eq!(d.data.names, ["A [mV]", "B"]);
        assert_eq!(d.data.values[0], vec![Some(1.), Some(2.)]);
        assert_eq!(d.data.blank_cells, 0);
        assert_eq!(d.extent(), c.range);
        assert_eq!(d.charts[0].selection, c.selection);
        assert_eq!(d.charts[0].scale, 2.);
        assert!(!d.charts[0].lines[1].visible);
        assert_eq!(d.charts[0].lines[0].y_group, Some(1));
        let snap = d.dashboard_snapshot.as_ref().unwrap();
        assert_eq!(snap.breaks, [vec![0], vec![1]]);
        assert_eq!(
            d.data
                .window_with_breaks(1, d.extent(), 0, &snap.breaks[1])
                .points,
            [(10, 1., true), (10, 2., true)]
        );
        assert_eq!(docs[1].data.x, [15]);
        assert_eq!(docs[1].charts[0].lines[0].color, c.lines[2].color);
        assert_eq!(docs[1].charts[0].lines[0].col, 0);
        let board = project_inputs(&inputs, &c, Tokens::LIGHT, c.range, false, 256).0;
        let plot = project_snapshot(&d.data, snap, &d.charts[0], Tokens::LIGHT, false);
        assert_eq!(board[0].points, plot[0].points);
    }
    #[test]
    fn refusal_is_atomic_and_never_charges_csv() {
        let inputs = [signal(&[0, 10], 1, "A"), signal(&[0, 15], 1, "B")];
        let c = Chart::new(&inputs[0].data, 0..2);
        let mut tabs = CsvTabs::default();
        assert!(!tabs.snapshot_capacity(1, SNAPSHOT_BYTES + 1));
        for _ in 0..MAX_CSV_TABS {
            tabs.insert("a.csv".into(), inputs[0].data.clone()).unwrap();
        }
        for _ in 0..MAX_SNAPSHOTS / 2 {
            tabs.insert_snapshots(documents(&inputs, &c)).unwrap();
        }
        assert_eq!(tabs.file_count(), MAX_CSV_TABS);
        let next = tabs.next;
        tabs.close(next - 1);
        assert!(tabs.snapshot_capacity(1, 0));
        assert!(tabs.insert_snapshots(documents(&inputs, &c)).is_none());
        assert_eq!(tabs.next, next);
        assert!(!tabs.documents.contains_key(&next));
        tabs.close(next - 2);
        assert!(tabs.snapshot_capacity(2, 0));
        tabs.next = usize::MAX - 1;
        assert!(tabs.insert_snapshots(documents(&inputs, &c)).is_none());
    }
    #[test]
    fn exact_sample_readout_refuses_gaps_but_keeps_both_endpoints() {
        let s = signal(&[0, 10, 20], 1, "A");
        assert_eq!(sample(&s.data, &s.breaks, 0, 5, 0), None);
        assert_eq!(sample(&s.data, &s.breaks, 0, 10, 0), Some((10, Some(1.))));
        assert_eq!(sample(&s.data, &s.breaks, 0, 0, 0), Some((0, Some(0.))));
        assert_eq!(legend_item(&s, (0, 20), None, None).value, "1");
        assert!(legend_item(&s, (0, 20), None, None).exact.ends_with("1.0"));
        assert!(legend_item(&s, (0, 20), Some(5), None).value.ends_with("—"));
        assert!(
            legend_item(&s, (0, 20), Some(12), None)
                .time
                .ends_with("0.00000001 s")
        );
        assert!(
            legend_item(&s, (0, 20), Some(12), None)
                .exact
                .ends_with("0.000000010 s")
        );
        assert_eq!(available(&[signal(&[], 0, "empty")]), None);
    }
    #[test]
    fn legend_slots_do_not_follow_live_cursor_or_brush_text() {
        let mut s = signal(&[0, 10, 20], usize::MAX, "温度 · CH1");
        for n in 1..=MAX_TRACES {
            for width in [0., 140., 380., 900., 1800.] {
                let measure =
                    |input: &Input| LegendSlots::new(width, n, &legend_name(&input.data.names[0]));
                let slots = measure(&s);
                let gaps = (n - 1) as f32 * space::XS;
                assert!(slots.width() * n as f32 <= (width - gaps).max(0.) + 0.01);
                for y in [
                    None,
                    Some(0.),
                    Some(-1.),
                    Some(1e-12),
                    Some(1e20),
                    Some(u64::MAX as f64),
                ] {
                    s.data.values[0][2] = y;
                    for (cursor, brush) in
                        [(None, None), (Some(20), None), (Some(20), Some((0, 20)))]
                    {
                        let readout = legend_item(&s, (0, 30), cursor, brush);
                        assert_eq!(readout.time.is_empty(), cursor.is_none());
                        assert_eq!(readout.delta.is_empty(), brush.is_none());
                        assert_eq!(measure(&s), slots);
                    }
                }
            }
        }
    }
    #[test]
    fn compact_legend_preserves_exact_name_value_and_brush() {
        let name = "超长字段".repeat(12);
        let mut s = signal(&[0, 10_000_000, 20_000_000], usize::MAX, &name);
        s.data.values[0] = vec![
            Some(1.234567891),
            Some(0.0000123456789),
            Some(123456789.12345),
        ];
        let latest = legend_item(&s, (0, 30_000_000), None, None);
        assert!(legend_name(&name).ends_with('…'));
        assert_eq!(latest.value, "1.23457e8");
        assert!(latest.exact.contains(&name));
        assert!(latest.exact.ends_with("123456789.12345"));
        let item = legend_item(&s, (0, 30_000_000), Some(10_000_000), Some((0, 20_000_000)));
        assert_eq!(item.value, "1.23457e-5");
        assert_eq!(item.time, "0.01 s");
        assert_eq!(item.delta, "ΔY 1.23457e8");
        assert!(item.exact.contains("1.23456789e-5 · 0.010000000 s"));
        let delta = 123456789.12345_f64 - 1.234567891_f64;
        assert!(item.exact.ends_with(&format!("ΔY {delta:?}")));
        s.breaks = vec![1];
        let gap = legend_item(
            &s,
            (0, 30_000_000),
            Some(5_000_000),
            Some((5_000_000, 20_000_000)),
        );
        assert_eq!(gap.value, "—");
        assert_eq!(gap.delta, "ΔY —");
        assert!(gap.exact.ends_with("— · ΔY —"));
    }
    #[test]
    fn decimation_preserves_extrema_breaks_and_exact_statistics() {
        let mut s = signal(&(0..100).collect::<Vec<_>>(), 40, "A");
        s.data.values[0][25] = Some(1000.);
        let mut window = s.data.window_with_breaks(0, (0, 100), 0, &s.breaks);
        compact(&mut window, (0, 100), 2);
        assert_eq!(window.stats.n, 100);
        assert_eq!(window.stats.max, 1000.);
        assert!(window.points.contains(&(25, 1000., false)));
        assert!(window.points.contains(&(40, 40., true)));
        assert!(window.points.windows(2).all(|v| v[0].0 < v[1].0));
    }
    #[test]
    fn preview_never_mutates_view_and_wheel_burst_undo_goes_back_to_follow() {
        let mut v = View::default();
        let now = Instant::now();
        for (time, hi) in [(0, 90), (50, 80)] {
            v.commit(
                Camera {
                    range: Some((0, hi)),
                    ..Default::default()
                },
                Some(now + Duration::from_millis(time)),
            );
        }
        assert_eq!(v.history.len(), 1);
        v.undo();
        assert_eq!(v.camera, Camera::default());
        let all = (0, 100 * QUANTUM);
        v.down = Some(Drag {
            mode: zoom::Mode::SelectPlot,
            start: QUANTUM,
            start_x: px(0.),
            view: all,
            domain: all,
            extent: all,
            preview: Some((QUANTUM, 5 * QUANTUM)),
        });
        assert_eq!(v.preview(all).1, Some((QUANTUM, 5 * QUANTUM)));
        assert_eq!(v.camera, Camera::default());
        v.finish(5 * QUANTUM);
        assert_eq!(v.camera.brush, Some((QUANTUM, 5 * QUANTUM)));
        assert_eq!(v.history.len(), 1);
        v.undo();
        assert_eq!(v.camera, Camera::default());
        v.redo();
        assert_eq!(v.camera.brush, Some((QUANTUM, 5 * QUANTUM)));
    }
    #[test]
    fn signed_times_and_bad_order_are_handled_before_building_a_chart() {
        let t = Instant::now();
        let later = t + Duration::from_millis(1);
        let build = |times: [Instant; 2]| {
            data(
                later,
                Signal {
                    name: "temperature [°C]".into(),
                    group: None,
                    points: times
                        .into_iter()
                        .map(|instant| (instant, Some(f64::NAN), false))
                        .collect(),
                },
            )
        };
        assert!(build([later, t]).is_none());
        let a = build([t, later]).unwrap();
        assert_eq!(a.data.x, [-QUANTUM, 0]);
        assert_eq!(a.data.values[0], [None, None]);
        assert_eq!(a.data.blank_cells, 2);
        assert_eq!(snapshot_cost(&[a], (1, QUANTUM)), (0, 0));
    }
    #[test]
    fn keyboard_moves_the_correct_edge_and_preserves_the_opposite_edge() {
        let range = (20, 60);
        let extent = (0, 100);
        assert_eq!(
            nudge_range(range, extent, 1, false, false, 1),
            Some((22, 62))
        );
        assert_eq!(
            nudge_range(range, extent, -1, true, false, 1),
            Some((18, 60))
        );
        assert_eq!(
            nudge_range(range, extent, 1, false, true, 1),
            Some((20, 62))
        );
    }
}
