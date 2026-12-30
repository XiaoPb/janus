//! Read-only XYZ trajectory from explicit position fields in exact records.
//! The orbitable orthographic view shares one physical scale across all axes;
//! it neither integrates motion sensors nor guesses or converts units.
use super::*;
use gpui_kit::{
    Bounds, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    Point as GpuiPoint, ScrollEvent, canvas, component::tooltip::Tooltip, fill, point, size,
};
use janus_services::dashboard::SampleRow;
use std::{cell::Cell, rc::Rc};

const HISTORY_LIMIT: usize = 128;
const LINE_H: f32 = 20.;
const MIN_GRAPH: f32 = 88.;
const READOUT_H: f32 = 44.;

pub(super) fn units_match(units: &[&str]) -> bool {
    units.len() == 3 && units.iter().all(|u| u.trim() == units[0].trim())
}

fn same_source([x, y, z]: [&Line; 3]) -> bool {
    x.slot == y.slot
        && x.slot == z.slot
        && x.group == y.group
        && x.group == z.group
        && x.field != y.field
        && x.field != z.field
        && y.field != z.field
}
fn coordinates(row: &SampleRow<'_>) -> Option<[f64; 3]> {
    let [x, y, z] = row.values.as_slice() else {
        return None;
    };
    Some([
        fields::numeric(*x)?,
        fields::numeric(*y)?,
        fields::numeric(*z)?,
    ])
}

#[derive(Clone, Copy, Debug)]
struct Domain {
    center: [f64; 3],
    half_extent: f64,
}

impl Domain {
    fn from_points(points: impl Iterator<Item = [f64; 3]>) -> Option<Self> {
        let mut lows = [f64::INFINITY; 3];
        let mut highs = [f64::NEG_INFINITY; 3];
        for p in points {
            for i in 0..3 {
                lows[i] = lows[i].min(p[i]);
                highs[i] = highs[i].max(p[i]);
            }
        }
        if !lows.iter().chain(&highs).all(|v| v.is_finite()) {
            return None;
        }
        // Use a midpoint formula that avoids summing same-sign large numbers
        // or subtracting opposite-sign extremes. Close subnormals retain their
        // representable differences, including a constant exact coordinate.
        let center = std::array::from_fn(|i| {
            let span = highs[i] - lows[i];
            if span.is_finite() {
                lows[i] + span * 0.5
            } else {
                lows[i] * 0.5 + highs[i] * 0.5
            }
        });
        let half_extent = (0..3)
            .map(|i| {
                (highs[i] - center[i])
                    .abs()
                    .max((lows[i] - center[i]).abs())
            })
            .fold(0., f64::max);
        if !half_extent.is_finite() {
            return None;
        }
        Some(Self {
            center,
            half_extent,
        })
    }

    fn normalize(self, xyz: [f64; 3]) -> [f32; 3] {
        if self.half_extent == 0. {
            [0.; 3]
        } else {
            std::array::from_fn(|i| {
                // Only the actual finite points used to compute the domain are
                // mapped; no extrapolation or per-axis stretch is performed.
                ((xyz[i] - self.center[i]) / self.half_extent) as f32
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Position {
    xyz: [f32; 3],
    connected: bool,
    latest: bool,
}
#[derive(Debug)]
struct Trace {
    positions: Vec<Position>,
    domain: Domain,
    records: usize,
}
fn collect(rows: &[SampleRow<'_>]) -> Option<Trace> {
    let tail = &rows[rows.len().saturating_sub(HISTORY_LIMIT)..];
    let domain = Domain::from_points(tail.iter().filter_map(coordinates))?;
    let mut positions = Vec::with_capacity(tail.len());
    let mut previous_record = None;
    for (i, row) in tail.iter().enumerate() {
        let Some(xyz) = coordinates(row) else {
            previous_record = None;
            continue;
        };
        // Exact-group feeds legitimately skip global sequence numbers when
        // records for another group are interleaved. Their authoritative gap
        // flag distinguishes real loss; non-increasing sequence or backwards
        // host time must still break the path. Equal ms timestamps are valid.
        let connected = !row.gap_before
            && previous_record
                .is_some_and(|(seq, time_ms)| row.seq > seq && row.time_ms >= time_ms);
        positions.push(Position {
            xyz: domain.normalize(xyz),
            connected,
            latest: i + 1 == tail.len(),
        });
        previous_record = Some((row.seq, row.time_ms));
    }
    Some(Trace {
        positions,
        domain,
        records: tail.len(),
    })
}

// Pure view-only camera; no device settings, recorded values, or saved layout
// are altered by a drag or zoom. Orthographic projection preserves the common
// physical scale of the three coordinates at every orbit angle.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 4.;
#[derive(Clone, Copy, Debug, PartialEq)]
struct Camera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 45_f32.to_radians(),
            pitch: 35.26439_f32.to_radians(),
            zoom: 1.,
        }
    }
}
impl Camera {
    fn orbit(self, dx: f32, dy: f32) -> Self {
        if !dx.is_finite() || !dy.is_finite() {
            return self;
        }
        Self {
            yaw: (self.yaw + dx * 0.008).rem_euclid(std::f32::consts::TAU),
            pitch: (self.pitch + dy * 0.008).clamp(-85_f32.to_radians(), 85_f32.to_radians()),
            ..self
        }
    }
    fn wheel(self, delta: f32) -> Self {
        if !delta.is_finite() {
            return self;
        }
        Self {
            zoom: (self.zoom * (delta * 0.005).clamp(-1., 1.).exp()).clamp(MIN_ZOOM, MAX_ZOOM),
            ..self
        }
    }
    fn project(self, [x, y, z]: [f32; 3]) -> (f32, f32) {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        (x * cy - y * sy, (x * sy + y * cy) * sp - z * cp)
    }
    fn scale(self, width: f32, height: f32) -> f32 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let x_extent = cy.abs() + sy.abs();
        let y_extent = x_extent * sp.abs() + cp.abs();
        let pad = 2. * space::SM;
        let w = (width - pad).max(0.);
        let h = (height - pad).max(0.);
        (w / (2. * x_extent)).min(h / (2. * y_extent)) * self.zoom
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    last: GpuiPoint<Pixels>,
    bounds: Bounds<Pixels>,
}
#[derive(Default)]
pub(crate) struct View {
    camera: Camera,
    drag: Option<Drag>,
}
impl View {
    pub(crate) fn end_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }
    fn begin_drag(&mut self, bounds: Option<Bounds<Pixels>>, p: GpuiPoint<Pixels>) {
        self.drag = bounds
            .filter(|b| b.contains(&p))
            .map(|bounds| Drag { last: p, bounds });
    }
    pub(crate) fn cancel_if_outside(&mut self, p: GpuiPoint<Pixels>, held_left: bool) -> bool {
        if !held_left || self.drag.is_some_and(|d| !d.bounds.contains(&p)) {
            self.end_drag()
        } else {
            false
        }
    }
    fn move_drag(
        &mut self,
        bounds: Option<Bounds<Pixels>>,
        p: GpuiPoint<Pixels>,
        held_left: bool,
    ) -> bool {
        if self.cancel_if_outside(p, held_left) {
            return false;
        }
        let Some(d) = self.drag.as_mut() else {
            return false;
        };
        // Both measured canvas and original gesture bounds must agree. A
        // relayout/occlusion may otherwise leave a stateful div hover hitbox
        // in a different location from the graph actually on the screen.
        if bounds != Some(d.bounds) {
            self.end_drag();
            return false;
        }
        let dx = f32::from(p.x - d.last.x);
        let dy = f32::from(p.y - d.last.y);
        d.last = p;
        let next = self.camera.orbit(dx, dy);
        if self.camera == next {
            false
        } else {
            self.camera = next;
            true
        }
    }
}
#[derive(Clone, Copy)]
struct Owner {
    board: Uuid,
    revision: u64,
    id: u32,
}
fn can_interact(
    active_route: bool,
    matching_identity: bool,
    editing: bool,
    busy: bool,
    moving: bool,
) -> bool {
    active_route && matching_identity && !editing && !busy && !moving
}
impl Owner {
    fn enabled(self, workspace: &Workspace) -> bool {
        can_interact(
            true,
            workspace.doc.board_id == self.board
                && workspace.revision == self.revision
                && workspace
                    .doc
                    .get(self.id)
                    .is_some_and(|c| c.kind == Kind::Trajectory3d),
            workspace.editing,
            workspace.busy,
            workspace.drag.is_some(),
        )
    }
    fn view(self, a: &mut JanusApp) -> Option<&mut View> {
        if a.route != crate::Route::Dashboard || !self.enabled(&a.dashboard) {
            return None;
        }
        Some(a.dashboard.trajectory_views.entry(self.id).or_default())
    }
}
type GraphBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

fn interactive_graph(
    graph: impl IntoElement,
    owner: Owner,
    bounds: GraphBounds,
    cx: &mut Context<JanusApp>,
) -> Div {
    let down = bounds.clone();
    let motion = bounds.clone();
    let wheel = bounds;
    div()
        .w_full()
        .min_h_0()
        .flex_none()
        .overflow_hidden()
        .child(
            div()
                .id(("trajectory-orbit", owner.id as u64))
                .w_full()
                .overflow_hidden()
                .cursor_move()
                .child(graph)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |a, e: &MouseDownEvent, _, _| {
                        let Some(v) = owner.view(a) else { return };
                        v.begin_drag(down.get(), e.position);
                        // No propagation stopping: shell capture owns cancellation;
                        // the board is not in edit/resize mode during an orbit.
                    }),
                )
                .on_mouse_down_out(cx.listener(move |a, _: &MouseDownEvent, _, _| {
                    if let Some(v) = owner.view(a) {
                        v.end_drag();
                    }
                }))
                .on_mouse_move(cx.listener(move |a, e: &MouseMoveEvent, _, cx| {
                    let Some(v) = owner.view(a) else { return };
                    if v.move_drag(
                        motion.get(),
                        e.position,
                        e.pressed_button == Some(MouseButton::Left),
                    ) {
                        cx.notify();
                    }
                }))
                .on_hover(cx.listener(move |a, hovered: &bool, _, _| {
                    if !*hovered && let Some(v) = owner.view(a) {
                        v.end_drag();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |a, _: &MouseUpEvent, _, _| {
                        if let Some(v) = owner.view(a) {
                            v.end_drag();
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |a, _: &MouseUpEvent, _, _| {
                        if let Some(v) = owner.view(a) {
                            v.end_drag();
                        }
                    }),
                )
                .on_scroll(cx.listener(move |a, e: &ScrollEvent, _, cx| {
                    let Some(v) = owner.view(a) else { return };
                    // A wheel action is separate from a drag. If release was
                    // missed, clear it before applying any wheel or shift-scroll.
                    v.end_drag();
                    if e.modifiers.shift || !wheel.get().is_some_and(|b| b.contains(&e.position)) {
                        return;
                    }
                    let delta = e.delta.pixel_delta(px(space::MD));
                    let dy = f32::from(delta.y);
                    if !dy.is_finite() || dy == 0. || f32::from(delta.x).abs() > dy.abs() {
                        return;
                    }
                    let next = v.camera.wheel(dy);
                    if next != v.camera {
                        v.camera = next;
                        cx.notify();
                    }
                    cx.stop_propagation();
                })),
        )
}
fn graph(
    positions: Vec<Position>,
    graph_h: f32,
    t: Tokens,
    camera: Camera,
    bounds: GraphBounds,
) -> impl IntoElement {
    canvas(
        move |b, _, _| bounds.set(Some(b)),
        move |b, _, win, _| {
            let scale = camera.scale(f32::from(b.size.width), f32::from(b.size.height));
            if !scale.is_finite() || scale < 2. {
                return;
            }
            let center = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height * 0.5,
            );
            let screen = |xyz| {
                let (u, v) = camera.project(xyz);
                point(center.x + px(u * scale), center.y + px(v * scale))
            };
            // Wireframe bounding cube. Positive coordinate directions start
            // at its common minimum corner, not a fabricated world origin.
            let mut edges = PathBuilder::stroke(px(space::HAIRLINE));
            for axis in 0..3 {
                for a in [-1., 1.] {
                    for z in [-1., 1.] {
                        let mut p = [-1.; 3];
                        p[(axis + 1) % 3] = a;
                        p[(axis + 2) % 3] = z;
                        let mut q = p;
                        q[axis] = 1.;
                        edges.move_to(screen(p));
                        edges.line_to(screen(q));
                    }
                }
            }
            if let Ok(path) = edges.build() {
                win.paint_path(path, rgb(t.line));
            }
            let palette = t.channel_palette();
            for (axis, &(color, _)) in palette.iter().take(3).enumerate() {
                let mut line = PathBuilder::stroke(px(2.));
                let mut end = [-1.; 3];
                end[axis] = 1.;
                line.move_to(screen([-1.; 3]));
                line.line_to(screen(end));
                if let Ok(path) = line.build() {
                    win.paint_path(path, rgb(color));
                }
            }
            let mut trace = PathBuilder::stroke(px(2.));
            let mut has_edges = false;
            for p in &positions {
                if p.connected {
                    trace.line_to(screen(p.xyz));
                    has_edges = true;
                } else {
                    trace.move_to(screen(p.xyz));
                }
            }
            if has_edges {
                if let Ok(path) = trace.build() {
                    win.paint_path(path, rgb(t.accent));
                }
            }
            // Singletons remain visible; the current marker is never copied
            // from an earlier frame when the latest XYZ tuple is incomplete.
            for p in &positions {
                let d = if p.latest { space::SM } else { space::XXS };
                let pos = screen(p.xyz);
                win.paint_quad(fill(
                    Bounds::new(
                        point(pos.x - px(d * 0.5), pos.y - px(d * 0.5)),
                        size(px(d), px(d)),
                    ),
                    rgb(if p.latest { t.ink } else { t.accent }),
                ));
            }
        },
    )
    .w_full()
    .h(px(graph_h))
}

pub(super) fn waiting(t: Tokens, en: bool) -> Div {
    stack()
        .size_full()
        .items_center()
        .justify_center()
        .child(hint(
            word(
                en,
                "选择同一数据源的 X、Y、Z 位置字段",
                "Select X, Y and Z position fields from one source",
            ),
            t,
        ))
}

pub(crate) fn render_interactive(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    workspace: &Workspace,
    cx: &mut Context<JanusApp>,
) -> Div {
    let owner = Owner {
        board: workspace.doc.board_id,
        revision: workspace.revision,
        id: widget.id,
    };
    let camera = workspace
        .trajectory_views
        .get(&widget.id)
        .map(|v| v.camera)
        .unwrap_or_default();
    render_impl(
        rows,
        widget,
        t,
        en,
        width,
        height,
        camera,
        owner.enabled(workspace).then_some((owner, cx)),
    )
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    render_impl(rows, widget, t, en, width, height, Camera::default(), None)
}

fn render_impl(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    camera: Camera,
    interaction: Option<(Owner, &mut Context<JanusApp>)>,
) -> Div {
    let [x, y, z] = widget.series.as_slice() else {
        return waiting(t, en);
    };
    if !same_source([x, y, z]) {
        return waiting(t, en);
    }
    if !units_match(&[&x.unit, &y.unit, &z.unit]) {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(
                word(
                    en,
                    "X/Y/Z 单位必须相同或均为空",
                    "X/Y/Z units must match or all be blank",
                ),
                t,
            ));
    }
    let trace = collect(rows);
    let latest = rows.last();
    let latest_complete = latest.and_then(coordinates).is_some();
    let plot_h = (height - 2. * LINE_H - READOUT_H - 3. * space::XS).max(MIN_GRAPH);
    let counts = trace
        .as_ref()
        .map(|v| (v.positions.len(), v.records))
        .unwrap_or((0, rows.len().min(HISTORY_LIMIT)));
    let scale_text = trace.as_ref().map_or_else(
        || word(en, "无有效位置", "No valid position").into(),
        |trace| {
            if trace.domain.half_extent == 0. {
                word(en, "位置恒定", "Constant position").into()
            } else {
                let unit = x.unit.trim();
                format!(
                    "{} {}{}",
                    word(en, "统一半跨度", "Shared half-span"),
                    format::compact(trace.domain.half_extent),
                    if unit.is_empty() {
                        String::new()
                    } else {
                        format!(" {unit}")
                    }
                )
            }
        },
    );
    let status = if latest_complete {
        word(en, "当前 XYZ 完整", "Latest XYZ complete")
    } else {
        word(en, "当前 XYZ 缺测或无效", "Latest XYZ missing or invalid")
    };
    let positions = trace.map_or_else(Vec::new, |v| v.positions);
    let mut readout = row()
        .w(px(width.min(360.).max(0.)))
        .h(px(READOUT_H))
        .flex_none()
        .gap(px(space::XS));
    for (i, line) in [x, y, z].into_iter().enumerate() {
        let axis = ["X", "Y", "Z"][i];
        let name = format!("{axis} · {}", line.field.label());
        let value = latest
            .and_then(|r| r.values.get(i).copied().flatten())
            .filter(|v| fields::numeric(Some(*v)).is_some());
        readout = readout.child(
            stack()
                .h(px(READOUT_H))
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(space::XXS))
                .child(
                    div()
                        .id(("trajectory-axis", i))
                        .w_full()
                        .text_center()
                        .truncate()
                        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                        .text_color(rgb(t.channel_palette()[i].0))
                        .child(name.clone())
                        .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                )
                .child(div().w_full().min_w_0().text_center().child(format::value(
                    value,
                    ("trajectory-value", i),
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_LG,
                ))),
        );
    }
    let bounds = Rc::new(Cell::new(None));
    let chart = graph(positions, plot_h, t, camera, bounds.clone());
    let mut toolbar = row()
        .w_full()
        .h(px(LINE_H))
        .flex_none()
        .items_center()
        .gap(px(space::XS))
        .child(
            hint(word(en, "正交三维轨迹", "Orthographic 3D trace"), t)
                .flex_1()
                .min_w_0()
                .truncate(),
        );
    let graph_body = if let Some((owner, cx)) = interaction {
        let reset = word(en, "复位视角", "Reset view");
        let help = word(
            en,
            "拖动旋转 · 滚轮缩放 · Shift+滚轮滚动页面",
            "Drag to orbit · Wheel to zoom · Shift+wheel to scroll",
        );
        toolbar = toolbar
            .child(
                div()
                    .id(("trajectory-orbit-help", widget.id as u64))
                    .text_size(px(crate::theme::typography::FONT_SIZE_XS))
                    .text_color(rgb(t.ink_muted))
                    .child(format!("{:.1}×", camera.zoom))
                    .tooltip(move |w, cx| Tooltip::new(help).build(w, cx)),
            )
            .child(
                div()
                    .id(("trajectory-reset", widget.id as u64))
                    .cursor_pointer()
                    .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                    .text_color(rgb(t.accent))
                    .child(reset)
                    .tooltip(move |w, cx| Tooltip::new(help).build(w, cx))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        if let Some(view) = owner.view(a) {
                            *view = View::default();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    })),
            );
        interactive_graph(chart, owner, bounds, cx)
    } else {
        div().w_full().overflow_hidden().child(chart)
    };
    stack()
        .w_full()
        .flex_none()
        .items_center()
        .gap(px(space::XS))
        .child(toolbar)
        .child(graph_body)
        .child(readout)
        .child(
            hint(
                format!("{status} · {}/{} · {scale_text}", counts.0, counts.1),
                t,
            )
            .w_full()
            .h(px(LINE_H))
            .text_center()
            .truncate(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(seq: u64, gap: bool, xyz: [f64; 3]) -> SampleRow<'static> {
        SampleRow {
            seq,
            time_ms: seq,
            gap_before: gap,
            values: xyz.map(|v| Some(Value::Number(v))).to_vec(),
        }
    }

    #[test]
    fn orbit_and_zoom_are_finite_clamped_and_fit_the_view() {
        let initial = Camera::default();
        assert_eq!(initial.orbit(f32::NAN, 2.), initial);
        assert_eq!(initial.wheel(f32::INFINITY), initial);
        let rotated = initial.orbit(100., -50.);
        assert_ne!(rotated, initial);
        let projected = rotated.project([1., -0.25, 0.4]);
        assert!(projected.0.is_finite() && projected.1.is_finite());
        assert_ne!(projected, initial.project([1., -0.25, 0.4]));
        let mut camera = initial;
        for _ in 0..20 {
            camera = camera.orbit(f32::MAX, f32::MAX).wheel(1000.);
        }
        assert!(camera.yaw.is_finite() && camera.pitch.is_finite());
        assert_eq!(camera.pitch, 85_f32.to_radians());
        assert_eq!(camera.zoom, MAX_ZOOM);
        for _ in 0..20 {
            camera = camera.orbit(-200., -f32::MAX).wheel(-1000.);
        }
        assert_eq!(camera.pitch, -85_f32.to_radians());
        assert_eq!(camera.zoom, MIN_ZOOM);
        for angle in [-300., -50., 0., 100., 800.] {
            let c = initial.orbit(angle, angle / 2.);
            for (w, h) in [(600., 120.), (120., 600.), (320., 320.)] {
                let scale = c.scale(w, h);
                assert!(scale.is_finite() && scale > 0.);
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        for z in [-1., 1.] {
                            let (u, v) = c.project([x, y, z]);
                            assert!(u.abs() * scale <= w * 0.5);
                            assert!(v.abs() * scale <= h * 0.5);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn drag_never_reenters_after_outside_release_new_click_or_relayout() {
        let p = |x, y| point(px(x), px(y));
        let b = Bounds::new(p(40., 50.), size(px(250.), px(180.)));
        let mut view = View::default();
        let initial = view.camera;
        view.begin_drag(Some(b), p(20., 60.)); // Actual canvas excludes this hitbox region.
        assert!(!view.move_drag(Some(b), p(70., 70.), true));
        assert_eq!(view.camera, initial);
        view.begin_drag(Some(b), p(70., 70.));
        assert!(view.move_drag(Some(b), p(110., 100.), true));
        let last = view.camera;
        // Outside movement interrupts even if the OS reports the button still
        // held: a missed release can no longer resume on later re-entry.
        assert!(view.cancel_if_outside(p(310., 90.), true));
        assert!(!view.move_drag(Some(b), p(130., 110.), true));
        assert_eq!(view.camera, last);
        // A fresh outside click starts no gesture; pure movement held or not
        // must be inert until another genuine in-bounds press.
        view.begin_drag(Some(b), p(320., 120.));
        assert!(!view.move_drag(Some(b), p(140., 120.), true));
        view.begin_drag(Some(b), p(145., 120.));
        assert!(!view.move_drag(Some(b), p(150., 120.), false));
        assert!(!view.move_drag(Some(b), p(155., 120.), true));
        // A new click on a different shell control clears prior orbit state.
        view.begin_drag(Some(b), p(120., 120.));
        assert!(view.end_drag());
        assert!(!view.move_drag(Some(b), p(160., 120.), true));
        assert_eq!(view.camera, last);
        // Scrolling/resizing/layout invalidates old measured bounds.
        view.begin_drag(Some(b), p(150., 120.));
        let moved = Bounds::new(p(40., 55.), b.size);
        assert!(!view.move_drag(Some(moved), p(155., 125.), true));
        assert!(!view.move_drag(Some(b), p(160., 130.), true));
        assert_eq!(view.camera, last);
        // Legitimate fresh in-bounds press still rotates normally.
        view.begin_drag(Some(b), p(160., 130.));
        assert!(view.move_drag(Some(b), p(180., 135.), true));
        assert_ne!(view.camera, last);
    }
    #[test]
    fn interaction_requires_active_view_and_card_identity() {
        use super::super::super::fields::Source;
        assert!(can_interact(true, true, false, false, false));
        assert!(!can_interact(false, true, false, false, false));
        assert!(!can_interact(true, false, false, false, false));
        assert!(!can_interact(true, true, true, false, false));
        assert!(!can_interact(true, true, false, true, false));
        assert!(!can_interact(true, true, false, false, true));
        let mut w = Workspace::default();
        let id = w.doc.append(
            1,
            1,
            &Card {
                group: janus_services::dashboard::Group::Generic,
                source: Source::Signal("x".into()),
                kind: Kind::Trajectory3d,
                span: 12,
            },
        );
        let owner = Owner {
            board: w.doc.board_id,
            revision: w.revision,
            id,
        };
        assert!(owner.enabled(&w));
        w.trajectory_views.entry(id).or_default().camera = Camera::default().orbit(15., 20.);
        let old = w.trajectory_views.get(&id).unwrap().camera;
        assert_ne!(old, Camera::default());
        w.editing = true;
        assert!(!owner.enabled(&w));
        w.editing = false;
        assert!(owner.enabled(&w));
        assert_eq!(w.trajectory_views.get(&id).unwrap().camera, old);
        w.revision += 1;
        assert!(!owner.enabled(&w));
    }
    #[test]
    fn common_scale_does_not_distort_shorter_axis() {
        let trace = collect(&[
            sample(1, false, [0., 0., 0.]),
            sample(2, false, [4., 2., 0.]),
        ])
        .unwrap();
        assert_eq!(trace.domain.half_extent, 2.);
        assert_eq!(trace.positions[0].xyz, [-1., -0.5, 0.]);
        assert_eq!(trace.positions[1].xyz, [1., 0.5, 0.]);
        assert!(trace.positions[1].connected);
        assert!(trace.positions[1].latest);
        assert_eq!(Camera::default().project([0., 0., 0.]), (0., 0.));
        assert!(units_match(&["", "", ""]));
        assert!(units_match(&["m", "m", "m"]));
        assert!(!units_match(&["m", "cm", "m"]));
        assert!(!units_match(&["m", "", "m"]));
    }

    #[test]
    fn missing_gaps_and_sequence_breaks_never_bridge() {
        let mut missing = sample(2, false, [0., 0., 0.]);
        missing.values[0] = None;
        let mut bad = sample(8, false, [0., 0., 0.]);
        bad.values[2] = Some(Value::Text("4"));
        let rows = [
            sample(1, false, [0., 1., 2.]),
            missing,
            sample(3, false, [0., 1., 2.]),
            sample(4, true, [0., 1., 2.]),
            sample(6, false, [0., 1., 2.]),
            sample(7, false, [0., 1., 2.]),
            bad,
        ];
        let trace = collect(&rows).unwrap();
        assert_eq!(
            trace
                .positions
                .iter()
                .map(|p| p.connected)
                .collect::<Vec<_>>(),
            [false, false, false, true, true]
        );
        assert!(trace.positions.iter().all(|p| !p.latest));
    }

    #[test]
    fn exact_source_group_and_three_distinct_fields_are_required() {
        use super::super::super::fields::Source;
        use super::super::super::model::Channel;
        let x = Line {
            slot: 1,
            group: Channel::Generic,
            field: Source::Signal("x".into()),
            axis: None,
            unit: "m".into(),
        };
        let mut y = Line {
            field: Source::Signal("y".into()),
            ..x.clone()
        };
        let z = Line {
            field: Source::Signal("z".into()),
            ..x.clone()
        };
        assert!(same_source([&x, &y, &z]));
        y.slot = 2;
        assert!(!same_source([&x, &y, &z]));
        y.slot = 1;
        y.group = Channel::Rpc(Some(2));
        assert!(!same_source([&x, &y, &z]));
        y.group = Channel::Generic;
        y.field = x.field.clone();
        assert!(!same_source([&x, &y, &z]));
    }
    #[test]
    fn monotonic_filtered_group_sequences_connect_and_regressions_split() {
        let xyz = [1., 2., 3.];
        let mut equal_ms = sample(5, false, xyz);
        equal_ms.time_ms = 4;
        let mut backwards_time = sample(7, false, xyz);
        backwards_time.time_ms = 3;
        let rows = [
            sample(1, false, xyz),
            sample(4, false, xyz), // Interleaved groups can consume seq 2 and 3.
            equal_ms,              // Same millisecond is valid.
            sample(5, false, xyz), // Duplicate sequence.
            sample(4, false, xyz), // Regressed sequence.
            backwards_time,        // Sequence advanced but time regressed.
            sample(8, true, xyz),  // Explicit gap.
            sample(11, false, xyz), // Normal filtered-group sequence.
        ];
        assert_eq!(
            collect(&rows)
                .unwrap()
                .positions
                .iter()
                .map(|p| p.connected)
                .collect::<Vec<_>>(),
            [false, true, true, false, false, false, false, true],
        );
    }
    #[test]
    fn finite_extremes_constants_and_bounded_history() {
        let trace = collect(&[
            sample(1, false, [-f64::MAX, 0., f64::MIN_POSITIVE]),
            sample(2, false, [f64::MAX, f64::MAX, f64::MIN_POSITIVE]),
        ])
        .unwrap();
        assert_eq!(trace.domain.half_extent, f64::MAX);
        assert!(
            trace
                .positions
                .iter()
                .flat_map(|p| p.xyz)
                .all(|v| v.is_finite())
        );
        let n = f64::from_bits(1);
        let trace =
            collect(&[sample(1, false, [0., n, 0.]), sample(2, false, [n, n, 0.])]).unwrap();
        assert_eq!(trace.domain.half_extent, n);
        assert!(
            trace
                .positions
                .iter()
                .flat_map(|p| p.xyz)
                .all(|v| v.is_finite())
        );
        let rows = (0..256)
            .map(|i| sample(i, false, [1., 2., 3.]))
            .collect::<Vec<_>>();
        let trace = collect(&rows).unwrap();
        assert_eq!(trace.records, HISTORY_LIMIT);
        assert_eq!(trace.domain.half_extent, 0.);
        assert!(trace.positions.iter().all(|p| p.xyz == [0.; 3]));
        assert!(!trace.positions[0].connected);
        assert!(collect(&[sample(1, false, [f64::NAN, 0., 0.])]).is_none());
    }
}
