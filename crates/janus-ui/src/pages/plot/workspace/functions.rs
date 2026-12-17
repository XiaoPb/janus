//! Typed µProtocol sources. Identity never depends on user-visible labels.
use super::hardware::{PlotCaption, capture_device_caption};
use super::*;
use gpui_kit::base::Disableable;
use janus_services::{GH_DEFAULT_FPS, GH_FRAME_ID, GhBatch, GhGroup, StreamBinding};

const FPS_FIELD_WIDTH: f32 = 78.;

#[cfg(any(test, debug_assertions))]
#[path = "function_probe.rs"]
mod probe;

fn same(a: &GhGroup, b: &GhGroup) -> bool {
    a.binding == b.binding
        && a.session == b.session
        && a.route == b.route
        && a.function_id == b.function_id
}
fn format_matches(a: &GhGroup, b: &GhGroup) -> bool {
    a.channel_mask == b.channel_mask && a.revision == b.revision
}
pub(super) fn title(g: &GhGroup, en: bool) -> String {
    g.name
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{} {}", if en { "Function" } else { "功能" }, g.function_id))
}

pub(super) struct FunctionTab {
    device: Option<PlotCaption>,
    group: GhGroup,
    pub(super) doc: Document,
    cursor: u64,
    received: u64,
    #[cfg(debug_assertions)]
    first: Option<(std::time::Instant, u64)>,
}
const MAX_SAMPLES: usize = 2048;
pub(super) const MAX_TABS: usize = 16;

fn empty(g: &GhGroup) -> Dataset {
    let names = g.columns();
    Dataset {
        axis: Axis::Frames {
            function_id: g.function_id,
            fps: GH_DEFAULT_FPS,
            breaks: Default::default(),
        },
        x: vec![],
        values: vec![vec![]; names.len()],
        names,
        blank_cells: 0,
        na_cells: 0,
    }
}

/// Keep one X per actual decoded record, even for sparse or non-finite fields.
/// Breaks do not add artificial samples to the axis, stats or exported CSV.
fn append(d: &mut Dataset, g: &GhGroup, batch: GhBatch, after: u64) -> usize {
    let mut accepted = 0;
    let mut prev = after;
    for r in batch.records {
        let Some(f) = r.gh else { continue };
        if r.route != g.route
            || f.function_id != g.function_id
            || f.channel_mask != g.channel_mask
            || f.revision != g.revision
            || f.ordinal <= prev
            || f.ordinal > batch.cursor
        {
            continue;
        }
        let Ok(x) = i64::try_from(f.ordinal) else {
            continue;
        };
        if accepted == 0 {
            for name in g.columns() {
                if !d.names.contains(&name) {
                    d.names.push(name);
                    d.values.push(vec![None; d.x.len()]);
                }
            }
        }
        if (f.discontinuity || f.ordinal != prev + 1 || (accepted == 0 && batch.dropped > 0))
            && let Axis::Frames { breaks, .. } = &mut d.axis
        {
            breaks.insert(x);
        }
        let index = d.x.len();
        d.x.push(x);
        for col in &mut d.values {
            col.push(None);
        }
        if let Some(i) = d.names.iter().position(|key| key == GH_FRAME_ID) {
            d.values[i][index] = Some(f64::from(f.frame_id));
        }
        for (name, v) in r.fields.iter().chain(r.metadata.iter()) {
            if name != GH_FRAME_ID
                && v.is_finite()
                && let Some(i) = d.names.iter().position(|n| n == name)
            {
                d.values[i][index] = Some(*v);
            }
        }
        accepted += 1;
        prev = f.ordinal;
    }
    if d.x.len() > MAX_SAMPLES {
        let trim = d.x.len() - MAX_SAMPLES;
        d.x.drain(..trim);
        for col in &mut d.values {
            col.drain(..trim);
        }
        if let Axis::Frames { breaks, .. } = &mut d.axis {
            *breaks = breaks.split_off(&d.x[0]);
        }
    }
    accepted
}

/// Reserve real column keys before the first frame containing optional data.
/// Missing samples remain None, never zero. append() fills them later without
/// changing the user's channel/offset choices or disturbing a paused snapshot.
fn default_charts(doc: &mut Document, id: u8) {
    let data = &mut doc.data;
    let mut index = |suffix: &str| {
        let key = format!("f{id}.{suffix}");
        data.names
            .iter()
            .position(|n| n == &key)
            .unwrap_or_else(|| {
                let next = data.names.len();
                data.names.push(key);
                data.values.push(vec![None; data.x.len()]);
                next
            })
    };
    let raw = ["raw[0]", "raw[1]", "raw[2]", "raw[3]"].map(&mut index);
    let acc = ["gs[x]", "gs[y]", "gs[z]"].map(&mut index);
    let algo = ["algo[0]", "algo[1]", "algo[2]", "algo[3]", "algo[4]"].map(index);
    doc.charts = vec![
        Chart::new(data, raw.into_iter()),
        Chart::new(data, acc.into_iter()).numbered(2),
        Chart::live_algorithm(data, algo).numbered(3),
    ];
    for chart in &mut doc.charts {
        for (i, trace) in chart.lines.iter_mut().enumerate() {
            trace.color = i;
        }
    }
}

impl FunctionTab {
    fn create(g: GhGroup, batch: GhBatch, defaults: Defaults) -> Option<Self> {
        let mut d = empty(&g);
        let cursor = batch.cursor;
        let received = append(&mut d, &g, batch, 0) as u64;
        if g.fields.is_empty() || received == 0 {
            return None;
        }
        let mut doc = Document::build(d);
        default_charts(&mut doc, g.function_id);
        doc.uart = true;
        defaults.apply(&mut doc);
        doc.latest();
        Some(Self {
            device: None,
            group: g,
            doc,
            cursor,
            received,
            #[cfg(debug_assertions)]
            first: None,
        })
    }
    pub(super) fn fps(&self) -> f64 {
        match self.doc.data.axis {
            Axis::Frames { fps, .. } => fps,
            _ => GH_DEFAULT_FPS,
        }
    }
    pub(super) fn set_fps(&mut self, text: &str) {
        let rate = text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && (0.001..=1_000_000.).contains(v))
            .unwrap_or(GH_DEFAULT_FPS);
        let d = &mut self.doc;
        for data in std::iter::once(&mut d.data).chain(d.queued.iter_mut()) {
            if let Axis::Frames { fps, .. } = &mut data.axis {
                *fps = rate;
            }
        }
        if !d.paused && d.follow {
            d.latest();
        }
    }
    pub(super) fn title(&self, en: bool) -> String {
        let name = title(&self.group, en);
        if let Some(device) = &self.device {
            format!("{name} · {}", device.render(en))
        } else {
            name
        }
    }
    pub(super) fn description(&self, en: bool) -> String {
        let n = self.group.fields.len();
        let data = &self.doc.data;
        let frame = data.x.last().copied().unwrap_or_default();
        let id = data
            .names
            .iter()
            .position(|s| s == GH_FRAME_ID)
            .and_then(|i| data.values[i].last().copied().flatten())
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".into());
        let seconds = (frame.max(1) as f64 - 1.) / self.fps();
        // The per-function ordinal is cumulative even when the device ID wraps.
        // A paused chart retains the displayed frame while its queue keeps filling.
        let cached = self.doc.queued.as_ref().unwrap_or(data).x.len();
        // The source cursor includes history evicted before this tab opened.
        let total = self.received;
        if en {
            format!(
                "{} · {cached} cached frames · Plot received {total} frames · Frame ID {id} · {n} signals · ≈{seconds:.3} s",
                self.title(en)
            )
        } else {
            format!(
                "{} · 缓存 {cached} 帧 · 绘图已接收 {total} 帧 · Frame ID {id} · {n} 路信号 · ≈{seconds:.3} s",
                self.title(en)
            )
        }
    }
    fn freeze(&mut self) {
        if self.doc.queued.is_some() {
            // Seal the newest captured frames, even when viewing a paused range
            // at disconnect. The view is frozen only after the local cache is sealed.
            self.doc.latest();
        }
        self.doc.stale = true;
        self.doc.follow = false;
    }
    fn update(&mut self, g: GhGroup, b: GhBatch, defaults: Defaults) {
        if !same(&self.group, &g) || self.doc.stale {
            return;
        }
        if !format_matches(&self.group, &g) {
            if let Some(mut replacement) = Self::create(g, b, defaults) {
                replacement.set_fps(&self.fps().to_string());
                replacement.device.clone_from(&self.device);
                replacement.doc.saving = self.doc.saving;
                *self = replacement;
            } else {
                self.freeze();
            }
            return;
        }
        if b.cursor <= self.cursor {
            return;
        }
        let after = self.cursor;
        self.cursor = b.cursor;
        let d = &mut self.doc;
        let target = if d.paused {
            d.queued.get_or_insert_with(|| d.data.clone())
        } else {
            &mut d.data
        };
        let accepted = append(target, &g, b, after);
        self.received = self.received.saturating_add(accepted as u64);
        if accepted != 0
            && !d.paused
            && (d.follow || d.charts.iter().any(|chart| chart.range.1 <= d.data.x[0]))
        {
            d.latest();
        }
        self.group = g;
    }
}

impl PlotWorkspace {
    pub(super) fn function_id(&self, g: &GhGroup) -> Option<usize> {
        self.functions
            .iter()
            .find(|(_, f)| same(&f.group, g))
            .map(|(&id, _)| id)
    }
    fn add_function(&mut self, g: GhGroup, batch: GhBatch) -> Option<usize> {
        if let Some(id) = self.function_id(&g) {
            return Some(id);
        }
        if self.functions.len() >= MAX_TABS {
            return None;
        }
        let tab = FunctionTab::create(g, batch, self.defaults)?;
        // One monotonic ID allocator for all documents avoids collisions with CSV.
        let id = self.csv.next;
        self.csv.next = id.checked_add(1)?;
        self.functions.insert(id, tab);
        Some(id)
    }
}
pub(super) fn smoke_gh_device_caption(plot: &mut PlotWorkspace) {
    use crate::pages::protocols::TargetCaption;
    use janus_services::{ProtocolDescriptor, SessionKey, TransportType};

    let group = GhGroup {
        binding: StreamBinding {
            device_id: 6,
            generation: 1,
            transport: TransportType::Serial,
            protocol: ProtocolDescriptor {
                id: "gh-uprotocol",
                name: "GH µProtocol",
                version: 1,
                max_frame_bytes: 238,
            },
        },
        session: SessionKey {
            session_id: 6,
            epoch: 1,
        },
        route: "serial".into(),
        function_id: 15,
        name: None,
        revision: 1,
        channel_mask: 1,
        fields: vec!["f15.raw[0]".into()],
        agc_fields: vec![],
        cursor: 0,
    };
    let mut doc = Document::build(empty(&group));
    doc.uart = true;
    doc.stale = true;
    let id = plot.csv.next;
    plot.csv.next += 1;
    plot.functions.insert(
        id,
        FunctionTab {
            device: Some(PlotCaption::Device(TargetCaption::new(
                crate::Route::Uart,
                "串口诊断仪".into(),
            ))),
            group,
            doc,
            cursor: 0,
            received: 0,
            #[cfg(debug_assertions)]
            first: None,
        },
    );
    plot.select_tab(id);
    for (en, title, end) in [
        (false, "功能 15 · 串口 · 串口诊断仪", "已冻结"),
        (true, "Function 15 · Serial · 串口诊断仪", "Frozen"),
        (false, "功能 15 · 串口 · 串口诊断仪", "已冻结"),
    ] {
        assert_eq!(plot.tab_title(id, en), title);
        assert!(plot.all_tabs(en).contains(&(id as u64, title.into())));
        let doc = plot.current().unwrap();
        assert_eq!(plot.toolbar_identity(doc, en).as_deref(), Some(title));
        let status = plot.tab_status(en);
        assert!(status.starts_with(title) && status.ends_with(end));
        assert_eq!(plot.active_tab(), id);
    }
}

impl JanusApp {
    pub(super) fn attach_wave_function(
        &mut self,
        g: GhGroup,
        device: Option<PlotCaption>,
        reuse: Option<usize>,
    ) -> Option<usize> {
        let order = self.service.gh_plot_source_order(&g).ok()?;
        let w = &mut self.plot_workspace;
        let id = if let Some(id) = w.function_id(&g) {
            id
        } else {
            let batch = self.service.gh_records(&g, 0).ok()?;
            if let Some(id) = reuse {
                if w.functions.len() >= MAX_TABS {
                    return None;
                }
                w.functions
                    .insert(id, FunctionTab::create(g, batch, w.defaults)?);
                id
            } else {
                w.add_function(g, batch)?
            }
        };
        let tab = w.functions.get_mut(&id)?;
        if device.is_some() {
            tab.device = device;
        }
        tab.doc.source_order = order;
        Some(id)
    }
    #[cfg(any(test, debug_assertions))]
    fn open_functions(&mut self, b: StreamBinding, desired: Option<&GhGroup>, cx: &mut Cx<'_>) {
        let groups = self
            .service
            .gh_groups(b)
            .unwrap_or_default()
            .into_iter()
            .filter(|g| desired.is_none_or(|want| same(g, want)))
            .collect();
        self.open_plot_groups(b, groups, cx);
    }
    pub(super) fn open_plot_groups(
        &mut self,
        b: StreamBinding,
        groups: Vec<GhGroup>,
        cx: &mut Cx<'_>,
    ) {
        if !self.binding_open(b) || groups.iter().any(|g| g.binding != b) {
            return;
        }
        let device = capture_device_caption(self, b).map(PlotCaption::Device);
        let mut focus = None;
        for g in groups {
            let id = self.attach_wave_function(g, device.clone(), None);
            focus = focus.or(id);
        }
        if let Some(id) = focus {
            self.focus_plot_tab(id, cx);
        }
    }
    pub(crate) fn sync_function_tabs(&mut self) {
        let w = &mut self.plot_workspace;
        if w.functions.is_empty() || crate::synthetic_gh_plot() {
            return;
        }
        let mut sources = BTreeMap::new();
        for tab in w.functions.values_mut().filter(|t| !t.doc.stale) {
            let b = tab.group.binding;
            let groups = sources
                .entry((b.device_id, b.generation))
                .or_insert_with(|| {
                    self.service
                        .session_key(b.device_id)
                        .and_then(|k| self.service.live_session(k))
                        .filter(|s| s.state == janus_services::TransportState::Open)
                        .and_then(|_| self.service.gh_groups(b).ok())
                        .unwrap_or_default()
                });
            let Some(g) = groups.iter().find(|g| same(g, &tab.group)) else {
                tab.freeze();
                continue;
            };
            let after = if format_matches(g, &tab.group) {
                tab.cursor
            } else {
                0
            };
            if after == g.cursor {
                continue;
            }
            match self.service.gh_records(g, after) {
                Ok(batch) => {
                    tab.update(g.clone(), batch, w.defaults);
                    if let Ok(order) = self.service.gh_plot_source_order(g) {
                        tab.doc.source_order = order;
                    }
                }
                Err(_) => tab.freeze(),
            }
        }
    }
    pub(crate) fn cross_device_functions(
        &self,
        sources: Vec<(StreamBinding, String)>,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> gpui_kit::Div {
        let mut entries = vec![];
        for (binding, device) in sources {
            for group in self.service.gh_groups(binding).unwrap_or_default() {
                entries.push((group, device.clone()));
            }
        }
        let mut out = toolbar().flex_wrap();
        entries.sort_by_key(|(g, _)| (g.function_id, g.binding.device_id));
        let full = self.plot_workspace.functions.len() >= MAX_TABS;
        for (i, (g, device)) in entries.into_iter().enumerate() {
            let function = g
                .name
                .map(str::to_owned)
                .unwrap_or_else(|| format!("F{}", g.function_id));
            let label = format!(
                "{function} · {device} · {} {}",
                g.fields.len(),
                if en { "channels" } else { "通道" }
            );
            let blocked = full && self.plot_workspace.function_id(&g).is_none();
            out = out.child(
                regular_button(Button::new(format!("gh-cross-{i}")))
                    .outline()
                    .label(label)
                    .disabled(blocked)
                    .tooltip(
                        self.service
                            .gh_plot_columns(&g)
                            .unwrap_or_else(|_| g.columns())
                            .join(" · "),
                    )
                    .on_click(pane::listen(cx, move |app, _, window, cx| {
                        app.open_device_wave_window(g.binding, Some(&g), window, cx);
                        cx.notify();
                    })),
            );
        }
        out
    }
    pub(crate) fn function_buttons(
        &self,
        b: StreamBinding,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> gpui_kit::Div {
        let groups = self.service.gh_groups(b).unwrap_or_default();
        let mut out = toolbar().flex_wrap();
        let full = self.plot_workspace.functions.len() >= MAX_TABS;
        if groups.len() > 1 {
            out = out.child(
                regular_button(Button::new(format!("gh-all-{}", b.device_id)))
                    .primary()
                    .disabled(full)
                    .label(if en {
                        "Open all functions"
                    } else {
                        "打开全部功能"
                    })
                    .on_click(pane::listen(cx, move |app, _, window, cx| {
                        app.open_device_waveform_window(b, window, cx);
                        cx.notify();
                    })),
            );
        }
        for g in groups {
            let label = format!(
                "{} · {} {}",
                title(&g, en),
                g.fields.len(),
                if en { "channels" } else { "通道" }
            );
            let blocked = full && self.plot_workspace.function_id(&g).is_none();
            let tooltip = g
                .columns()
                .iter()
                .map(|k| {
                    janus_services::gh_field_label(g.function_id, k).unwrap_or_else(|| k.clone())
                })
                .collect::<Vec<_>>()
                .join(" · ");
            out = out.child(
                regular_button(Button::new(format!("gh-{}-{}", b.device_id, g.function_id)))
                    .outline()
                    .disabled(blocked)
                    .label(label)
                    .tooltip(tooltip)
                    .on_click(pane::listen(cx, move |app, _, window, cx| {
                        app.open_device_wave_window(b, Some(&g), window, cx);
                        cx.notify();
                    })),
            );
        }
        out
    }
}

pub(super) fn column_label(d: &Dataset, col: usize) -> String {
    let key = &d.names[col];
    let Axis::Frames { function_id, .. } = d.axis else {
        return key.clone();
    };
    let Some(short) = janus_services::gh_field_label(function_id, key) else {
        return key.clone();
    };
    if d.names.iter().enumerate().any(|(i, k)| {
        i != col
            && janus_services::gh_field_label(function_id, k)
                .as_deref()
                .unwrap_or(k)
                == short
    }) {
        format!("{short} #{}", col + 1)
    } else {
        short
    }
}

pub(super) fn column_hint(d: &Dataset, col: usize, en: bool) -> String {
    let key = &d.names[col];
    if let Axis::Frames { function_id, .. } = d.axis
        && key.starts_with(&format!("f{function_id}.agc["))
    {
        return format!(
            "{} · {key}",
            if en {
                "AGC register"
            } else {
                "AGC 寄存器值"
            }
        );
    }
    key.clone()
}

pub(super) fn rate_editor(
    w: &PlotWorkspace,
    f: &FunctionTab,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let tab = w.pane.active;
    let title = if en {
        "Relative time · frames/s"
    } else {
        "相对时间 · 帧/秒"
    };
    if w.pane.editing_fps == Some(tab) {
        return action_group()
            .child(title)
            .child(
                div().w(px(FPS_FIELD_WIDTH)).child(Styled::h(
                    Input::new(&w.pane.fps)
                        .aria_label(title)
                        .with_size(Size::Small),
                    px(TOOLBAR_HEIGHT),
                )),
            )
            .into_any_element();
    }
    let rate = f.fps();
    button(
        "gh-rate",
        format!("{title}  {rate}"),
        cx,
        move |w, win, cx| {
            if w.pane.active != tab {
                return;
            }
            w.pane.editing_fps = Some(tab);
            w.pane.fps.update(cx, |i, cx| {
                i.set_value(rate.to_string(), win, cx);
                i.focus(win, cx);
                i.select_all(win, cx);
            });
        },
    )
    .tooltip(if en {
        "Edit the rate used to estimate relative time"
    } else {
        "编辑相对时间换算帧率"
    })
    .into_any_element()
}

/// When all charts are removed, columns can seed a new editable chart.
pub(super) fn available(f: &FunctionTab, t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    let mut rows = toolbar().gap(px(space::SM));
    let data = &f.doc.data;
    for col in f.doc.ordered_cols() {
        let key = &data.names[col];
        let value = data.values[col]
            .last()
            .copied()
            .flatten()
            .map(concise)
            .unwrap_or_else(|| "—".into());
        let name = column_label(data, col);
        let label = if f.group.agc_fields.contains(key) {
            format!(
                "{} · {name}   {value}",
                if en { "Register" } else { "寄存器" }
            )
        } else {
            format!("{name}   {value}")
        };
        let identity = (
            f.group.binding,
            f.group.session,
            f.group.function_id,
            f.group.revision,
        );
        rows = rows.child(
            button(
                &format!("gh-add-column-{col}"),
                label,
                cx,
                move |w, _, _| {
                    if let Some(tab) = w.functions.get_mut(&w.pane.active)
                        && (
                            tab.group.binding,
                            tab.group.session,
                            tab.group.function_id,
                            tab.group.revision,
                        ) == identity
                        && col < tab.doc.data.names.len()
                        && tab.doc.begin_chart()
                    {
                        let d = &mut tab.doc;
                        if let Some(draft) = &mut d.draft {
                            draft.lines = Chart::new(&d.data, std::iter::once(col)).lines;
                        }
                    }
                },
            )
            .outline()
            .tooltip(column_hint(data, col, en)),
        );
    }
    card(t)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(if en {
            "Available columns"
        } else {
            "可选数据列"
        }))
        .child(rows)
}
