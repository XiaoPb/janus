//! Typed µProtocol sources. Identity never depends on user-visible labels.
use super::*;
use gpui_kit::base::Disableable;
use janus_services::{GhBatch, GhGroup, StreamBinding};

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
fn title(g: &GhGroup, en: bool) -> String {
    let function = g
        .name
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{} {}", if en { "Function" } else { "功能" }, g.function_id));
    format!("{function} · #{}", g.binding.device_id)
}

pub(super) struct FunctionTab {
    group: GhGroup,
    pub(super) doc: Document,
    cursor: u64,
    lost: u64,
    #[cfg(debug_assertions)]
    first: Option<(std::time::Instant, u64)>,
}
const MAX_SAMPLES: usize = 2048;
const MAX_TABS: usize = 16;

fn empty(g: &GhGroup) -> Dataset {
    Dataset {
        axis: Axis::Samples {
            breaks: Default::default(),
        },
        x: vec![],
        names: g.fields.clone(),
        values: vec![vec![]; g.fields.len()],
        blank_cells: 0,
        na_cells: 0,
    }
}

/// Keep one X per actual decoded record, even for sparse or non-finite fields.
/// Breaks do not add artificial samples to the axis, stats or exported CSV.
fn append(d: &mut Dataset, g: &GhGroup, batch: GhBatch, after: u64) -> bool {
    let mut changed = false;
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
        if !changed {
            for name in &g.fields {
                if !d.names.contains(name) {
                    d.names.push(name.clone());
                    d.values.push(vec![None; d.x.len()]);
                }
            }
        }
        if (f.discontinuity || f.ordinal != prev + 1 || (!changed && batch.dropped > 0))
            && let Axis::Samples { breaks } = &mut d.axis
        {
            breaks.insert(x);
        }
        let index = d.x.len();
        d.x.push(x);
        for col in &mut d.values {
            col.push(None);
        }
        for (name, v) in &r.fields {
            if v.is_finite()
                && let Some(i) = d.names.iter().position(|n| n == name)
            {
                d.values[i][index] = Some(*v);
            }
        }
        changed = true;
        prev = f.ordinal;
    }
    if d.x.len() > MAX_SAMPLES {
        let trim = d.x.len() - MAX_SAMPLES + MAX_SAMPLES / 8;
        d.x.drain(..trim);
        for col in &mut d.values {
            col.drain(..trim);
        }
        if let Axis::Samples { breaks } = &mut d.axis {
            *breaks = breaks.split_off(&d.x[0]);
        }
    }
    changed
}

impl FunctionTab {
    fn create(g: GhGroup, batch: GhBatch, defaults: Defaults) -> Option<Self> {
        let mut d = empty(&g);
        let cursor = batch.cursor;
        let lost = batch.dropped;
        if g.fields.is_empty() || !append(&mut d, &g, batch, 0) {
            return None;
        }
        let mut doc = Document::build(d);
        doc.uart = true;
        defaults.apply(&mut doc);
        doc.latest();
        Some(Self {
            group: g,
            doc,
            cursor,
            lost,
            #[cfg(debug_assertions)]
            first: None,
        })
    }
    pub(super) fn title(&self, en: bool) -> String {
        title(&self.group, en)
    }
    pub(super) fn description(&self, en: bool) -> String {
        let g = &self.group;
        let n = self.doc.data.names.len();
        let lost = self.lost;
        if en {
            format!(
                "{} · ID {} · {n} channels · Sample index · {lost} dropped",
                self.title(en),
                g.function_id
            )
        } else {
            format!(
                "{} · ID {} · {n} 通道 · 样本序号 · 丢弃 {lost}",
                self.title(en),
                g.function_id
            )
        }
    }
    fn freeze(&mut self) {
        self.doc.stale = true;
        self.doc.follow = false;
        self.doc.queued = None;
    }
    fn update(&mut self, g: GhGroup, b: GhBatch, defaults: Defaults) {
        if !same(&self.group, &g) || self.doc.stale {
            return;
        }
        if !format_matches(&self.group, &g) {
            if let Some(mut replacement) = Self::create(g, b, defaults) {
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
        self.lost = self.lost.saturating_add(b.dropped);
        let d = &mut self.doc;
        let target = if d.paused {
            d.queued.get_or_insert_with(|| d.data.clone())
        } else {
            &mut d.data
        };
        if append(target, &g, b, after)
            && !d.paused
            && (d.follow || d.charts.iter().any(|chart| chart.range.1 <= d.data.x[0]))
        {
            d.latest();
        }
        self.group = g;
    }
}

impl PlotWorkspace {
    fn function_id(&self, g: &GhGroup) -> Option<usize> {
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
impl JanusApp {
    fn open_functions(&mut self, b: StreamBinding, desired: Option<&GhGroup>) {
        if !self.binding_open(b) {
            return;
        }
        let Ok(groups) = self.service.gh_groups(b) else {
            return;
        };
        let mut focus = None;
        for g in groups {
            if desired.is_some_and(|v| !same(v, &g)) {
                continue;
            }
            let w = &mut self.plot_workspace;
            let id = w.function_id(&g).or_else(|| {
                let batch = self.service.gh_records(&g, 0).ok()?;
                w.add_function(g, batch)
            });
            focus = focus.or(id);
        }
        if let Some(id) = focus {
            self.goto(crate::Route::Plot);
            self.plot_workspace.select_tab(id);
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
                Ok(batch) => tab.update(g.clone(), batch, w.defaults),
                Err(_) => tab.freeze(),
            }
        }
    }
    pub(crate) fn function_buttons(
        &self,
        b: StreamBinding,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> gpui_kit::Div {
        let groups = self.service.gh_groups(b).unwrap_or_default();
        let mut out = toolbar().flex_wrap();
        if groups.is_empty() {
            return out.child(if en {
                "Waiting for numeric channels"
            } else {
                "等待功能通道数据"
            });
        }
        let full = self.plot_workspace.functions.len() >= MAX_TABS;
        if groups.len() > 1 {
            out = out.child(
                Button::new(format!("gh-all-{}", b.device_id))
                    .primary()
                    .disabled(full)
                    .label(if en {
                        "Open all functions"
                    } else {
                        "打开全部功能"
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_functions(b, None);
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
            out = out.child(
                Button::new(format!("gh-{}-{}", b.device_id, g.function_id))
                    .outline()
                    .disabled(blocked)
                    .label(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.open_functions(b, Some(&g));
                        cx.notify();
                    })),
            );
        }
        if full {
            out = out.child(if en {
                "Close a function tab to open another."
            } else {
                "请先关闭一个功能标签。"
            })
        }
        out
    }
}
