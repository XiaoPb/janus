//! Display-only cards scoped to one protocol tab. Never submit a device command.
use super::*;
use crate::ui::grid::{Columns, Grid};
use gpui_kit::base::Selectable;
use gpui_kit::{
    AnyWindowHandle, InteractiveElement, IntoElement, PathBuilder, Render,
    StatefulInteractiveElement, canvas, point, relative,
};
use janus_services::dashboard::{Feed, Field as Key, Group, Value, group};
use std::{cell::Cell, collections::VecDeque, rc::Rc};
#[path = "reference.rs"]
mod reference;
pub(crate) use reference::Projection;
#[path = "dashboard_template.rs"]
pub(crate) mod template;

const LIMIT: usize = 16;
const PAGE: usize = 8;
const TRACE: usize = 128;
const CARD_MIN: f32 = FIELD_MAX_WIDTH;
const TRACE_HEIGHT: f32 = control::FORM * 3.;
const SPANS: [usize; 3] = [8, 12, 24];

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    Signal(String),
    Text(String),
    Meta(String),
    Frame,
    Time,
    Slot,
    Flag(usize),
    Algo(usize),
    Agc(usize),
}
impl Source {
    pub(crate) fn key(&self) -> Key<'_> {
        match self {
            Self::Signal(s) => Key::Signal(s),
            Self::Text(s) => Key::Text(s),
            Self::Meta(s) => Key::Metadata(s),
            Self::Frame => Key::Frame,
            Self::Time => Key::DeviceTime,
            Self::Slot => Key::Slot,
            Self::Flag(i) => Key::Flag(*i),
            Self::Algo(i) => Key::Algorithm(*i),
            Self::Agc(i) => Key::Agc(*i),
        }
    }
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Signal(s) => s.clone(),
            Self::Text(s) => format!("text.{s}"),
            Self::Meta(s) => format!("meta.{s}"),
            Self::Frame => "frame".into(),
            Self::Time => "timestamp".into(),
            Self::Slot => "slot_cfg".into(),
            Self::Flag(i) => format!("flags[{i}]"),
            Self::Algo(i) => format!("algo[{i}]"),
            Self::Agc(i) => format!("agc[{i}]"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Card {
    pub(crate) group: Group,
    pub(crate) source: Source,
    pub(crate) kind: Kind,
    pub(crate) span: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Latest,
    Trend,
    Table,
    Bits,
    Stats,
    Gauge,
    Heatmap,
    // Independent online workspace only; never part of the v1 cycle.
    Xy,
    Spectrum,
    NumberRows,
    Compass,
    Orientation3,
    Motion6,
    Bar,
    FixedGauge,
    LedPanel,
    Histogram,
    Waterfall,
    Radar,
    Sparkline,
    Terminal,
    GpsTrack,
    Trajectory3d,
}
impl Kind {
    // Legacy one-field board kinds only.
    pub(crate) const COUNT: usize = 7;
    pub(crate) fn independent(self) -> bool {
        matches!(
            self,
            Self::Xy
                | Self::Spectrum
                | Self::NumberRows
                | Self::Compass
                | Self::Orientation3
                | Self::Motion6
                | Self::Bar
                | Self::FixedGauge
                | Self::LedPanel
                | Self::Histogram
                | Self::Waterfall
                | Self::Radar
                | Self::Sparkline
                | Self::Terminal
                | Self::GpsTrack
                | Self::Trajectory3d
        )
    }
}
/// Preserve exact UUID identity in the selector even if a future service
/// reuses a characteristic name. Only registered pairs get friendly names.
pub(crate) fn gatt_group_label(service: u16, characteristic: u16, english: bool) -> String {
    use janus_services::ble_gatt::{characteristic_info, uuid16};
    let ids = format!("{service:04X}/{characteristic:04X}");
    let Some(info) = characteristic_info(uuid16(service), uuid16(characteristic)) else {
        return ids;
    };
    let labels = if english {
        None
    } else {
        match (service, characteristic) {
            (0x180f, 0x2a19) => Some(("电池", "电量")),
            (0x180d, 0x2a37) => Some(("心率", "心率测量")),
            (0x180d, 0x2a38) => Some(("心率", "传感位置")),
            (0x180a, 0x2a23) => Some(("设备信息", "系统标识")),
            (0x180a, 0x2a24) => Some(("设备信息", "型号")),
            (0x180a, 0x2a25) => Some(("设备信息", "序列号")),
            (0x180a, 0x2a26) => Some(("设备信息", "固件版本")),
            (0x180a, 0x2a27) => Some(("设备信息", "硬件版本")),
            (0x180a, 0x2a28) => Some(("设备信息", "软件版本")),
            (0x180a, 0x2a29) => Some(("设备信息", "制造商")),
            (0x180a, 0x2a50) => Some(("设备信息", "即插即用标识")),
            (0x1809, 0x2a1c) => Some(("健康体温", "体温测量")),
            (0x1809, 0x2a1d) => Some(("健康体温", "温度类型")),
            (0x1809, 0x2a1e) => Some(("健康体温", "中间温度")),
            (0x1809, 0x2a21) => Some(("健康体温", "测量间隔")),
            (0x1822, 0x2a5e) => Some(("脉搏血氧", "点测")),
            (0x1822, 0x2a5f) => Some(("脉搏血氧", "连续测量")),
            (0x1810, 0x2a35) => Some(("血压", "血压测量")),
            (0x1810, 0x2a36) => Some(("血压", "袖带压力")),
            (0x1810, 0x2a49) => Some(("血压", "功能标识")),
            (0x181a, 0x2a6d) => Some(("环境传感", "气压")),
            (0x181a, 0x2a6e) => Some(("环境传感", "温度")),
            (0x181a, 0x2a6f) => Some(("环境传感", "湿度")),
            (0x181d, 0x2a9d) => Some(("体重秤", "体重测量")),
            (0x181d, 0x2a9e) => Some(("体重秤", "功能标识")),
            (0x1814, 0x2a53) => Some(("跑步速度和步频", "跑步测量")),
            (0x1814, 0x2a54) => Some(("跑步速度和步频", "功能标识")),
            (0x1816, 0x2a5b) => Some(("骑行速度和踏频", "骑行测量")),
            (0x1816, 0x2a5c) => Some(("骑行速度和踏频", "功能标识")),
            (0x1805, 0x2a2b) => Some(("当前时间", "当前时间")),
            (0x1808, 0x2a18) => Some(("血糖", "血糖测量")),
            (0x1808, 0x2a34) => Some(("血糖", "测量上下文")),
            (0x1808, 0x2a51) => Some(("血糖", "功能标识")),
            (0x1822, 0x2a60) => Some(("脉搏血氧", "功能标识")),
            _ => None,
        }
    };
    let (service_name, characteristic_name) =
        labels.unwrap_or((info.service_name, info.characteristic_name));
    format!("{service_name} · {characteristic_name} ({ids})")
}
pub(crate) fn gatt_field_label(service: u16, characteristic: u16, source: &Source) -> String {
    use janus_services::ble_gatt::{characteristic_info, uuid16};
    let prefix = format!("gatt.{service:04x}.{characteristic:04x}.");
    let field = match source {
        Source::Signal(s) | Source::Text(s) | Source::Meta(s) => s.strip_prefix(&prefix),
        _ => None,
    };
    let key = field.map_or_else(|| source.label(), str::to_owned);
    let name = characteristic_info(uuid16(service), uuid16(characteristic)).map_or_else(
        || format!("{service:04X}/{characteristic:04X}"),
        |info| info.characteristic_name.to_owned(),
    );
    format!("{name} · {key}")
}
impl Card {
    pub(crate) fn label(&self) -> String {
        let key = self.source.label();
        match self.group {
            Group::Rpc(Some(id)) => format!("RPC {id} · {key}"),
            Group::Gh { function, .. } => format!("F{function} · {key}"),
            Group::Rpc(None) => format!("RPC · {key}"),
            Group::Generic => key,
            Group::Gatt {
                service,
                characteristic,
            } => gatt_field_label(service, characteristic, &self.source),
        }
    }
    pub(crate) fn next(&self) -> Kind {
        match self.kind {
            Kind::Latest if matches!(self.source, Source::Text(_) | Source::Agc(_)) => Kind::Table,
            Kind::Latest => Kind::Trend,
            Kind::Trend
                if matches!(
                    self.source,
                    Source::Flag(_) | Source::Slot | Source::Algo(_) | Source::Frame
                ) =>
            {
                Kind::Bits
            }
            Kind::Trend | Kind::Bits => Kind::Table,
            Kind::Table if matches!(self.source, Source::Text(_) | Source::Agc(_)) => Kind::Latest,
            Kind::Table => Kind::Stats,
            Kind::Stats => Kind::Gauge,
            Kind::Gauge if self.source.channels().is_some() => Kind::Heatmap,
            Kind::Gauge
            | Kind::Heatmap
            | Kind::Xy
            | Kind::Spectrum
            | Kind::NumberRows
            | Kind::Compass
            | Kind::Orientation3
            | Kind::Motion6
            | Kind::Bar
            | Kind::FixedGauge
            | Kind::LedPanel
            | Kind::Histogram
            | Kind::Waterfall
            | Kind::Radar
            | Kind::Sparkline
            | Kind::GpsTrack
            | Kind::Trajectory3d
            | Kind::Terminal => Kind::Latest,
        }
    }
}
#[derive(Clone)]
enum Edit {
    Replace(Vec<Card>),
    Add(Card),
    Copy(usize),
    Remove(usize),
    Resize(usize),
    SetSpan(usize, usize),
    Move(usize, usize),
    Left(usize),
    Right(usize),
    Cycle(usize),
    Undo,
}
#[derive(Default)]
struct Layout {
    cards: Vec<Card>,
    undo: VecDeque<Vec<Card>>,
    // A drag belongs to exactly one editable snapshot, even across undo/rebind.
    revision: Rc<()>,
}
impl Layout {
    fn invalidate_drag(&mut self) {
        self.revision = Rc::new(())
    }
    fn apply(&mut self, edit: Edit) {
        let mut next = self.cards.clone();
        let n = next.len();
        match edit {
            Edit::Replace(cards) if (1..=LIMIT).contains(&cards.len()) => next = cards,
            Edit::Undo => {
                if let Some(old) = self.undo.pop_back() {
                    self.cards = old;
                    self.invalidate_drag();
                }
                return;
            }
            Edit::Add(card) if n < LIMIT => next.push(card),
            Edit::Copy(i) if i < n && n < LIMIT => next.insert(i + 1, next[i].clone()),
            Edit::Remove(i) if i < n => {
                next.remove(i);
            }
            Edit::Move(from, to) if from < n && to < n && from != to => {
                let moved = next.remove(from);
                next.insert(to, moved);
            }
            Edit::SetSpan(i, span) if i < n && SPANS.contains(&span) => next[i].span = span,
            Edit::Resize(i) if i < n => {
                next[i].span = match next[i].span {
                    8 => 12,
                    12 => 24,
                    _ => 8,
                }
            }
            Edit::Left(i) if i > 0 && i < n => next.swap(i, i - 1),
            Edit::Right(i) if i < n.saturating_sub(1) => next.swap(i, i + 1),
            Edit::Cycle(i) if i < n => next[i].kind = next[i].next(),
            _ => return,
        }
        if next == self.cards {
            return;
        }
        self.invalidate_drag();
        if self.undo.len() == 32 {
            self.undo.pop_front();
        }
        self.undo
            .push_back(std::mem::replace(&mut self.cards, next));
    }
}
#[derive(Default)]
pub(super) struct Board {
    reference: reference::State,
    pending: Option<Rc<()>>,
    template_error: bool,
    persistence: Option<template::Persistence>,
    persistence_initialized: bool,
    persistence_error: bool,
    feed: Option<Feed>,
    layout: Layout,
    paused: bool,
    editing: bool,
    page: usize,
    choices: Vec<Card>,
    width: Rc<Cell<f32>>,
}
fn choices(feed: &Feed) -> Vec<Card> {
    collect_choices(feed, false)
}
pub(crate) fn collect_choices(feed: &Feed, include_sparse: bool) -> Vec<Card> {
    collect_after(feed, include_sparse, None)
}
pub(crate) fn collect_after(feed: &Feed, include_sparse: bool, since: Option<u64>) -> Vec<Card> {
    let mut seen = Vec::new();
    let mut result = vec![];
    for r in feed.rows().rev() {
        if since.is_some_and(|seq| r.seq <= seq) {
            break;
        }
        let g = group(r);
        // GATT optional fields (e.g. distinct RR intervals) can be absent on
        // the newest notification without retiring the existing field.
        let include_sparse = include_sparse || matches!(g, Group::Gatt { .. });
        if seen
            .iter()
            .any(|s| same_stream(*s, g) && (!include_sparse || *s != g))
        {
            continue;
        }
        if !seen.contains(&g) {
            seen.push(g);
        }
        let mut add = |source| {
            if result.len() < 1024
                && (!include_sparse
                    || !result
                        .iter()
                        .any(|c: &Card| c.group == g && c.source == source))
            {
                result.push(Card {
                    group: g,
                    source,
                    kind: Kind::Latest,
                    span: 8,
                })
            }
        };
        if let Some(s) = r.rpc.as_ref() {
            add(Source::Frame);
            if s.timestamp.is_some() {
                add(Source::Time)
            }
            if s.slot_cfg.is_some() {
                add(Source::Slot)
            }
            for i in 0..s.flags.len() {
                add(Source::Flag(i))
            }
            for i in 0..s.algo.len() {
                add(Source::Algo(i))
            }
            for i in 0..s.agc_info.len() {
                add(Source::Agc(i))
            }
        } else if let Some(s) = r.gh {
            add(Source::Frame);
            if s.slot_cfg.is_some() {
                add(Source::Slot)
            }
        }
        for (k, _) in &r.fields {
            add(Source::Signal(k.clone()))
        }
        for (k, _) in &r.text {
            add(Source::Text(k.clone()))
        }
        for (k, _) in &r.metadata {
            add(Source::Meta(k.clone()))
        }
        if result.len() >= 1024 {
            break;
        }
    }
    result.sort_by_cached_key(Card::label);
    result
}
pub(crate) fn same_stream(a: Group, b: Group) -> bool {
    match (a, b) {
        (Group::Gh { function: x, .. }, Group::Gh { function: y, .. }) => x == y,
        _ => a == b,
    }
}
impl Board {
    fn open_persistence(&mut self, root: Option<&std::path::Path>, protocol: &'static str) {
        if self.persistence_initialized {
            return;
        }
        self.persistence_initialized = true;
        if let Some(root) = root {
            match template::Persistence::open(root, protocol) {
                Ok(store) => self.persistence = Some(store),
                Err(()) => self.persistence_error = true,
            }
        }
    }
    fn restore(&mut self) {
        if self.layout.cards.is_empty()
            && let Some(cards) = self
                .persistence
                .as_mut()
                .and_then(|p| p.restore(&self.choices))
        {
            // A restart/rebind is not an edit or an undoable user action.
            self.layout.cards = cards;
            self.layout.invalidate_drag();
            self.editing = self.layout.cards.is_empty();
        }
    }
    fn edit(&mut self, edit: Edit) {
        let before = self.layout.revision.clone();
        self.layout.apply(edit);
        if !Rc::ptr_eq(&before, &self.layout.revision)
            && let Some(store) = self.persistence.as_mut()
        {
            self.persistence_error = store.save(&self.layout.cards).is_err();
        }
    }
    fn refresh(&mut self, service: &janus_services::AppService) -> bool {
        let Some(feed) = self.feed.as_mut() else {
            return false;
        };
        let before = feed.rows().next_back().map(|r| r.seq);
        if !feed.refresh(service) {
            *self = Self::default();
            return true;
        }
        let comparison_changed = !self.paused && self.reference.refresh(service);
        if before == feed.rows().next_back().map(|r| r.seq) {
            return comparison_changed;
        }
        if self.editing
            || self
                .persistence
                .as_ref()
                .is_some_and(template::Persistence::pending)
        {
            self.choices = choices(feed);
            self.page = self.page.min(self.choices.len().saturating_sub(1) / PAGE)
        }
        self.restore();
        true
    }
}
impl JanusApp {
    pub(crate) fn poll_dashboard(&mut self) -> bool {
        let desk = &mut self.protocol_panel.live.desk;
        let Some(id) = desk.active else { return false };
        desk.lookup(id)
            .is_some_and(|tab| tab.board.refresh(&self.service))
    }
}
#[derive(Clone)]
enum Action {
    Template(bool),
    Toggle,
    Pause,
    Editor,
    Page(usize),
    Change(Edit),
}
fn button(tab: &Tab, id: String, label: String, action: Action, cx: &Context<JanusApp>) -> Button {
    let lease = tab.lease.clone();
    let tab_id = tab.id;
    regular_button(Button::new(format!("dashboard-{tab_id}-{id}")))
        .label(label)
        .disabled(tab.board.pending.is_some())
        .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
            if !lease.valid(app) {
                return;
            }
            let root = (!app.is_mock())
                .then(|| app.preferences.dashboard_layout_root())
                .flatten();
            let desk = &mut app.protocol_panel.live.desk;
            if desk.active != Some(tab_id) {
                return;
            }
            let Some(tab) = desk.lookup(tab_id).filter(|t| t.lease == lease) else {
                return;
            };
            let b = &mut tab.board;
            if b.pending.is_some() {
                return;
            }
            match action.clone() {
                Action::Template(save) => {
                    b.layout.invalidate_drag();
                    template::choose(tab, save, cx)
                }
                Action::Toggle => {
                    b.layout.invalidate_drag();
                    if b.feed.is_some() {
                        b.feed = None;
                        b.reference = Default::default();
                        b.choices.clear();
                        b.paused = false
                    } else if let Some(feed) = Feed::attach(&app.service, lease.binding) {
                        b.editing = b.layout.cards.is_empty();
                        b.choices = choices(&feed);
                        b.page = 0;
                        b.feed = Some(feed);
                        b.open_persistence(root.as_deref(), lease.binding.protocol.id);
                        b.restore()
                    }
                }
                Action::Pause => {
                    if let Some(f) = b.feed.as_mut() {
                        b.paused = !b.paused;
                        f.set_paused(b.paused);
                        b.refresh(&app.service);
                    }
                }
                Action::Editor => {
                    b.layout.invalidate_drag();
                    if let Some(f) = &b.feed {
                        b.editing = !b.editing;
                        b.choices = choices(f);
                        b.page = 0
                    }
                }
                Action::Page(p) => b.page = p,
                Action::Change(e) => b.edit(e),
            }
            cx.notify()
        }))
}

fn display(v: Option<Value<'_>>) -> String {
    match v {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Text(s)) => s.chars().take(256).collect(),
        Some(Value::Unsigned(n)) => n.to_string(),
        Some(Value::Signed(n)) => n.to_string(),
        Some(Value::Words(a, b)) => format!("{a:08X} {b:08X}"),
        None => "—".into(),
    }
}
#[derive(Debug, PartialEq)]
pub(crate) struct Stats {
    pub(crate) records: usize,
    pub(crate) valid: usize,
    pub(crate) values: Option<StatsValues>,
}
#[derive(Debug, PartialEq)]
pub(crate) struct StatsValues {
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) mean: f64,
    pub(crate) std_dev: f64,
}
pub(crate) fn numeric(value: Option<Value<'_>>) -> Option<f64> {
    match value? {
        Value::Number(n) if n.is_finite() => Some(n),
        Value::Signed(n) => Some(n as f64),
        Value::Unsigned(n) => Some(n as f64),
        _ => None,
    }
}
pub(crate) fn summarize(points: impl Iterator<Item = Option<f64>>) -> Stats {
    let mut tail = VecDeque::with_capacity(TRACE);
    for value in points {
        if tail.len() == TRACE {
            tail.pop_front();
        }
        tail.push_back(value.filter(|v| v.is_finite()));
    }
    let records = tail.len();
    let mut valid = 0;
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for n in tail.iter().flatten().copied() {
        valid += 1;
        low = low.min(n);
        high = high.max(n);
    }
    let values = if valid == 0 {
        None
    } else {
        // Normalize before Welford: neither opposite MAX magnitudes nor
        // squaring very large inputs may produce NaN/Inf. The population
        // variance of values in [-1, 1] is bounded by 1.
        let scale = low.abs().max(high.abs());
        let (mean, std_dev) = if scale == 0. {
            (0., 0.)
        } else {
            let mut mean = 0.;
            let mut m2 = 0.;
            for (i, n) in tail.iter().flatten().copied().enumerate() {
                let x = n / scale;
                let delta = x - mean;
                mean += delta / (i + 1) as f64;
                m2 += delta * (x - mean);
            }
            (
                (mean.clamp(-1., 1.) * scale).clamp(low, high),
                (m2 / valid as f64).clamp(0., 1.).sqrt() * scale,
            )
        };
        Some(StatsValues {
            min: low,
            max: high,
            mean,
            std_dev,
        })
    };
    Stats {
        records,
        valid,
        values,
    }
}

// This gauge is deliberately relative to observed samples, not a rated
// device range, threshold, percentage measurement, or production judgment.
#[derive(Debug, PartialEq)]
pub(crate) struct Gauge {
    pub(crate) stats: Stats,
    pub(crate) latest: Option<f64>,
    pub(crate) position: Option<f32>,
}

pub(crate) fn gauge(points: impl Iterator<Item = Option<f64>>) -> Gauge {
    let mut latest = None;
    let stats = summarize(points.inspect(|value| latest = value.filter(|n| n.is_finite())));
    let position = latest
        .zip(stats.values.as_ref())
        .and_then(|(value, range)| normalized(value, range.min, range.max));
    Gauge {
        stats,
        latest,
        position,
    }
}

pub(crate) fn normalized(value: f64, min: f64, max: f64) -> Option<f32> {
    let width = max - min;
    if width == 0. {
        return None;
    }
    // Halve opposite extremes before subtracting to avoid overflow.
    let fraction = if width.is_finite() {
        (value - min) / width
    } else {
        (value * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
    };
    Some(fraction.clamp(0., 1.) as f32)
}

const CHANNELS: usize = 32;

pub(crate) fn channel(key: &str) -> Option<(&str, usize)> {
    let (family, index) = key.strip_suffix(']')?.rsplit_once('[')?;
    let number: usize = index.parse().ok()?;
    (!family.is_empty()
        && number < CHANNELS
        && index.bytes().all(|b| b.is_ascii_digit())
        && (index.len() == 1 || !index.starts_with('0')))
    .then_some((family, number))
}

impl Source {
    pub(crate) fn channels(&self) -> Option<(&str, usize)> {
        match self {
            Self::Signal(key) => channel(key),
            Self::Algo(index) if *index < CHANNELS => Some(("algo", *index)),
            _ => None,
        }
    }
}

struct Heatmap {
    records: usize,
    range: Option<(f64, f64)>,
    channels: Vec<(Option<f64>, usize)>,
}

impl Heatmap {
    fn collect(
        anchor: usize,
        rows: impl Iterator<Item = impl Iterator<Item = (usize, f64)>>,
    ) -> Self {
        let mut map = Self {
            records: 0,
            range: None,
            channels: vec![(None, 0); anchor + 1],
        };
        for fields in rows.take(TRACE) {
            let mut seen = [false; CHANNELS];
            for (index, value) in fields {
                if index >= CHANNELS || seen[index] {
                    continue;
                }
                seen[index] = true;
                if index >= map.channels.len() {
                    map.channels.resize(index + 1, (None, 0));
                }
                if !value.is_finite() {
                    continue;
                }
                let cell = &mut map.channels[index];
                if map.records == 0 {
                    cell.0 = Some(value);
                }
                cell.1 += 1;
                map.range = Some(match map.range {
                    Some((min, max)) => (min.min(value), max.max(value)),
                    None => (value, value),
                });
            }
            map.records += 1;
        }
        map
    }
}

fn heat_color(t: Tokens, position: Option<f32>) -> u32 {
    position.map_or(t.line, |p| {
        crate::ui::mix_rgb(t.accent_soft, t.accent, (p * 100.) as u32)
    })
}

fn heatmap_view(card: &Card, feed: &Feed, t: Tokens, language: Language) -> Div {
    let Some((family, anchor)) = card.source.channels() else {
        return div().child(plain("—"));
    };
    let rows = feed.rows().rev().filter(|r| group(r) == card.group);
    let map = if matches!(card.source, Source::Algo(_)) {
        Heatmap::collect(
            anchor,
            rows.map(|r| {
                r.rpc
                    .iter()
                    .flat_map(|s| s.algo.iter().copied().map(f64::from).enumerate())
            }),
        )
    } else {
        Heatmap::collect(
            anchor,
            rows.map(|r| {
                r.fields.iter().filter_map(|(key, value)| {
                    let (name, index) = channel(key)?;
                    (name == family).then_some((index, *value))
                })
            }),
        )
    };
    let w = |z, e| wf(language, z, e);
    let mut body = stack().child(hint(
        format!(
            "{} {} · {} · {}",
            w("最近", "Last"),
            TRACE,
            w("观测范围", "Observed range"),
            map.range.map_or_else(
                || "—".into(),
                |(min, max)| format!("{} – {}", stat_display(Some(min)), stat_display(Some(max)))
            )
        ),
        t,
    ));
    for (index, (value, valid)) in map.channels.into_iter().enumerate() {
        let position = value
            .zip(map.range)
            .map(|(value, (min, max))| normalized(value, min, max).unwrap_or(0.5));
        body = body.child(
            row()
                .flex_wrap()
                .child(div().size(px(space::MD)).bg(rgb(heat_color(t, position))))
                .child(hint(format!("{family}[{index}]"), t))
                .child(plain(stat_display(value)))
                .child(hint(
                    format!("{} {valid}/{}", w("有效", "Valid"), map.records),
                    t,
                )),
        );
    }
    body
}

fn stat_display(value: Option<f64>) -> String {
    let Some(n) = value else { return "—".into() };
    if n == 0. {
        "0".into()
    } else if !(0.001..1_000_000.).contains(&n.abs()) {
        format!("{n:.4e}")
    } else {
        format!("{n:.5}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}
pub(crate) fn value_view(card: &Card, feed: &Feed, t: Tokens, language: Language) -> Div {
    let mut body = stack().w_full().overflow_hidden();
    let current = feed
        .rows()
        .rev()
        .map(group)
        .find(|g| same_stream(*g, card.group));
    if current != Some(card.group) {
        return body.child(plain("—"));
    }
    let points = feed.points(card.group, card.source.key());
    match card.kind {
        // XY requires two synchronized fields and is not a legacy card.
        Kind::Xy
        | Kind::Spectrum
        | Kind::NumberRows
        | Kind::Compass
        | Kind::Orientation3
        | Kind::Motion6
        | Kind::Bar
        | Kind::FixedGauge
        | Kind::LedPanel
        | Kind::Histogram
        | Kind::Waterfall
        | Kind::Radar
        | Kind::Sparkline
        | Kind::GpsTrack
        | Kind::Trajectory3d
        | Kind::Terminal => body.child(plain("—")),
        Kind::Heatmap => heatmap_view(card, feed, t, language),
        Kind::Latest => body.child(plain(display(points.last().and_then(|p| p.value))).text_base()),
        Kind::Bits => {
            let bits = match points.last().and_then(|p| p.value) {
                Some(Value::Unsigned(n)) => format!("{n:032b}"),
                Some(Value::Signed(n)) => format!("{n:032b}"),
                _ => "—".into(),
            };
            body.child(plain(bits))
        }
        Kind::Table => {
            let mut tail = VecDeque::new();
            for p in points {
                if tail.len() == 5 {
                    tail.pop_front();
                }
                tail.push_back(p)
            }
            for p in tail {
                body = body.child(
                    row()
                        .child(hint(p.seq.to_string(), t))
                        .child(plain(display(p.value))),
                )
            }
            body
        }
        Kind::Stats => {
            let stats = summarize(points.map(|p| numeric(p.value)));
            let values = stats.values.as_ref();
            let w = |z, e| wf(language, z, e);
            body = body.child(hint(
                format!(
                    "{} {}/{} ({} {})",
                    w("有效", "Valid"),
                    stats.valid,
                    stats.records,
                    w("最多", "Last"),
                    TRACE
                ),
                t,
            ));
            for (label, value) in [
                (w("最小值", "Min"), values.map(|v| v.min)),
                (w("最大值", "Max"), values.map(|v| v.max)),
                (w("均值", "Mean"), values.map(|v| v.mean)),
                (w("标准差", "Std dev"), values.map(|v| v.std_dev)),
            ] {
                body = body.child(
                    row()
                        .justify_between()
                        .child(hint(label, t))
                        .child(plain(stat_display(value))),
                );
            }
            body
        }
        Kind::Gauge => {
            let observed = gauge(points.map(|p| numeric(p.value)));
            let w = |z, e| wf(language, z, e);
            let values = observed.stats.values.as_ref();
            body = body
                .child(plain(stat_display(observed.latest)).text_base())
                .child(hint(
                    format!(
                        "{} · {} {} · {} {}/{}",
                        w("观测范围", "Observed range"),
                        w("最近", "Last"),
                        TRACE,
                        w("有效", "Valid"),
                        observed.stats.valid,
                        observed.stats.records,
                    ),
                    t,
                ));
            if let Some(position) = observed.position {
                body = body.child(
                    div().w_full().bg(rgb(t.line)).child(
                        div()
                            .w(relative(position))
                            .h(px(space::SM))
                            .bg(rgb(t.accent)),
                    ),
                );
            } else if observed.latest.is_some() {
                body = body.child(hint(w("观测值恒定", "Constant observed value"), t));
            } else {
                body = body.child(hint(w("当前缺测", "Current sample missing"), t));
            }
            body.child(
                row()
                    .justify_between()
                    .child(hint(stat_display(values.map(|v| v.min)), t))
                    .child(hint(stat_display(values.map(|v| v.max)), t)),
            )
        }
        Kind::Trend => {
            let mut data = VecDeque::new();
            for p in points {
                if data.len() == TRACE {
                    data.pop_front();
                }
                let y = match p.value {
                    Some(Value::Number(n)) => Some(n),
                    Some(Value::Signed(n)) => Some(n as f64),
                    Some(Value::Unsigned(n)) => Some(n as f64),
                    _ => None,
                };
                data.push_back((p.gap_before, y));
            }
            let (lo, hi) = data
                .iter()
                .filter_map(|(_, v)| *v)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                    (a.min(v), b.max(v))
                });
            if !lo.is_finite() {
                return body.child(plain("—"));
            }
            body.child(plain(display(
                data.back().and_then(|p| p.1).map(Value::Number),
            )))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        let mut path = PathBuilder::stroke(px(space::HAIRLINE));
                        let mut connected = false;
                        for (i, (gap, v)) in data.iter().enumerate() {
                            let Some(v) = v else {
                                connected = false;
                                continue;
                            };
                            let x = i as f32 / data.len().saturating_sub(1).max(1) as f32;
                            let y = if hi == lo {
                                0.5
                            } else {
                                ((hi - v) / (hi - lo)) as f32
                            };
                            let pos = point(
                                bounds.origin.x + bounds.size.width * x,
                                bounds.origin.y + bounds.size.height * y,
                            );
                            if connected && !gap {
                                path.line_to(pos)
                            } else {
                                path.move_to(pos)
                            }
                            connected = true;
                        }
                        if let Ok(p) = path.build() {
                            win.paint_path(p, rgb(t.accent))
                        }
                    },
                )
                .w_full()
                .h(px(TRACE_HEIGHT)),
            )
        }
    }
}
fn rendered_span(grid: Grid, span: usize) -> usize {
    SPANS
        .into_iter()
        .find(|s| *s >= span && grid.span(*s) >= CARD_MIN)
        .unwrap_or(24)
}

#[derive(Clone, Copy)]
struct ResizeAnchor {
    grid: Grid,
    span: usize,
    x: f32,
    left: bool,
}
impl ResizeAnchor {
    fn release(self, width: f32, x: f32) -> Option<usize> {
        if !x.is_finite() || !width.is_finite() || (width - self.grid.width()).abs() >= 0.5 {
            return None;
        }
        let next = self.snap(x);
        (next != self.span).then_some(next)
    }
    fn snap(self, x: f32) -> usize {
        let delta = if self.left { self.x - x } else { x - self.x };
        let wanted = self.grid.span(self.span) + delta;
        SPANS
            .into_iter()
            .filter(|s| self.grid.span(*s) >= CARD_MIN)
            .min_by(|a, b| {
                let distance = |s| (self.grid.span(s) - wanted).abs();
                distance(*a).total_cmp(&distance(*b))
            })
            .unwrap_or(24)
    }
}

struct Drag {
    revision: Rc<()>,
    index: usize,
    origin: Cell<Option<AnyWindowHandle>>,
}
impl Drag {
    fn new(tab: &Tab, index: usize) -> Self {
        Self {
            revision: tab.board.layout.revision.clone(),
            index,
            origin: Cell::new(None),
        }
    }
    fn target<'a>(&self, app: &'a mut JanusApp, window: &Window, id: u64) -> Option<&'a mut Board> {
        if self.origin.get() != Some(window.window_handle()) || app.route != Route::Protocols {
            return None;
        }
        let current = app.protocol_panel.live.desk.current()?;
        if current.id != id || !current.lease.valid(app) {
            return None;
        }
        let b = &mut app.protocol_panel.live.desk.lookup(id)?.board;
        (b.editing
            && b.pending.is_none()
            && b.feed.as_ref().is_some_and(|f| !f.closed())
            && Rc::ptr_eq(&self.revision, &b.layout.revision)
            && self.index < b.layout.cards.len())
        .then_some(b)
    }
}
struct Resize {
    drag: Drag,
    anchor: Cell<Option<ResizeAnchor>>,
}
struct Preview {
    text: String,
    t: Tokens,
    anchor: Option<ResizeAnchor>,
}
impl Render for Preview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut preview = stack()
            .w(px(CARD_MIN))
            .bg(rgb(self.t.surface))
            .border_1()
            .border_color(rgb(self.t.accent))
            .rounded(crate::ui::design::corner::MD)
            .p(px(space::SM))
            .child(
                plain(self.text.clone())
                    .truncate()
                    .text_color(rgb(self.t.ink)),
            );
        if let Some(anchor) = self.anchor {
            let span = anchor.snap(window.mouse_position().x.into());
            preview = preview.child(
                div().w_full().bg(rgb(self.t.line)).child(
                    div()
                        .w(relative(span as f32 / 24.))
                        .h(px(space::XS))
                        .bg(rgb(self.t.accent)),
                ),
            );
        }
        preview
    }
}
fn card_header(tab: &Tab, index: usize, grid: Grid, span: usize, t: Tokens) -> Div {
    let text = tab.board.layout.cards[index].label();
    if !tab.board.editing || tab.board.pending.is_some() {
        return hint(text, t);
    }
    let id = tab.id;
    let label = text.clone();
    let title = hint(text.clone(), t)
        .id(format!("card-move-{id}-{index}"))
        .debug_selector(|| format!("card-move-{index}"))
        .truncate()
        .flex_1()
        .min_w_0()
        .cursor_move()
        .hover(move |s| s.text_color(rgb(t.accent)))
        .on_drag(Drag::new(tab, index), move |drag, _, window, cx| {
            drag.origin.set(Some(window.window_handle()));
            cx.new(|_| Preview {
                text: label.clone(),
                t,
                anchor: None,
            })
        });
    let grip = |left: bool| {
        let label = text.clone();
        div()
            .id(format!("card-size-{id}-{index}-{left}"))
            .debug_selector(|| format!("card-size-{index}-{left}"))
            .cursor_col_resize()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(control::ICON_COMPACT))
            .hover(move |s| s.bg(rgb(t.surface_hover)))
            .child(
                div()
                    .w(px(space::XXS))
                    .h(px(control::INLINE_ICON))
                    .bg(rgb(t.ink_muted)),
            )
            .on_drag(
                Resize {
                    drag: Drag::new(tab, index),
                    anchor: Cell::new(None),
                },
                move |resize, offset, window, cx| {
                    let x = f32::from(window.mouse_position().x - offset.x)
                        + control::ICON_COMPACT / 2.;
                    resize.drag.origin.set(Some(window.window_handle()));
                    resize.anchor.set(Some(ResizeAnchor {
                        grid,
                        x,
                        span,
                        left,
                    }));
                    cx.new(|_| Preview {
                        text: label.clone(),
                        t,
                        anchor: resize.anchor.get(),
                    })
                },
            )
    };
    if rendered_span(grid, 8) == 24 {
        return row().child(title);
    }
    row().child(grip(true)).child(title).child(grip(false))
}
pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = &tab.board;
    let btn = |id: &str, text: &str, a| button(tab, id.to_owned(), text.to_owned(), a, cx);
    let mut bar = row()
        .flex_wrap()
        .w_full()
        .child(btn("open", w("仪表盘", "Dashboard"), Action::Toggle).selected(b.feed.is_some()));
    let Some(feed) = &b.feed else { return bar };
    bar = bar
        .child(btn(
            "pause",
            if b.paused {
                w("继续", "Resume")
            } else {
                w("暂停", "Pause")
            },
            Action::Pause,
        ))
        .child(btn(
            "edit",
            if b.editing {
                w("完成", "Done")
            } else {
                w("编辑", "Edit")
            },
            Action::Editor,
        ));
    let mut root = panel(t);
    if b.editing {
        bar = bar
            .child(btn(
                "import",
                w("导入模板", "Import template"),
                Action::Template(false),
            ))
            .child(
                btn(
                    "export",
                    w("导出模板", "Export template"),
                    Action::Template(true),
                )
                .disabled(b.layout.cards.is_empty() || b.pending.is_some()),
            );
        if b.template_error {
            bar = bar.child(
                plain(w(
                    "模板读写失败或字段不匹配",
                    "Template file error or incompatible fields",
                ))
                .text_color(rgb(t.warn)),
            )
        }
        bar = bar.child(
            btn("undo", w("撤销", "Undo"), Action::Change(Edit::Undo))
                .disabled(b.layout.undo.is_empty()),
        );
        if b.page > 0 {
            bar = bar.child(btn("prev", "‹", Action::Page(b.page - 1)))
        }
        if (b.page + 1) * PAGE < b.choices.len() {
            bar = bar.child(btn("next", "›", Action::Page(b.page + 1)))
        }
    }
    if b.persistence_error {
        bar = bar.child(
            plain(w(
                "布局保存失败或已被其他标签修改",
                "Layout could not be saved or was edited in another tab",
            ))
            .text_color(rgb(t.warn)),
        );
    } else if b
        .persistence
        .as_ref()
        .is_some_and(template::Persistence::pending)
    {
        bar = bar.child(hint(
            w(
                "等待匹配已保存布局的字段",
                "Waiting for saved layout fields",
            ),
            t,
        ));
    }
    root = root.child(bar);
    if b.editing {
        let mut fields = row().flex_wrap();
        for (i, c) in b.choices.iter().enumerate().skip(b.page * PAGE).take(PAGE) {
            fields = fields.child(
                btn(
                    &format!("add-{i}"),
                    &format!("+ {}", c.label()),
                    Action::Change(Edit::Add(c.clone())),
                )
                .disabled(b.layout.cards.len() >= LIMIT),
            );
        }
        root = root.child(fields)
    }
    let grid = Grid::new(b.width.get(), Columns::TwentyFour);
    let mut cards = row().w_full().gap(px(grid.gutter())).flex_wrap();
    let id = tab.id;
    let editable = b.editing && b.pending.is_none();
    if editable {
        cards = cards.on_drop(JanusApp::window_listener(
            cx,
            move |app, resize: &Resize, window, cx| {
                let Some(b) = resize.drag.target(app, window, id) else {
                    return;
                };
                let Some(anchor) = resize.anchor.get() else {
                    return;
                };
                if let Some(span) = anchor.release(b.width.get(), window.mouse_position().x.into())
                {
                    b.edit(Edit::SetSpan(resize.drag.index, span));
                    cx.notify()
                }
            },
        ));
    }
    for (i, card) in b.layout.cards.iter().enumerate() {
        let span = rendered_span(grid, card.span);
        let mut view = stack()
            .w(px(grid.span(span)))
            .flex_none()
            .gap(px(space::SM))
            .child(card_header(tab, i, grid, span, t))
            .child(value_view(card, feed, t, app.language));
        if editable {
            let revision = b.layout.revision.clone();
            view = view
                .drag_over(move |style, drag: &Drag, window, _| {
                    if i != drag.index
                        && drag.origin.get() == Some(window.window_handle())
                        && Rc::ptr_eq(&revision, &drag.revision)
                    {
                        style.bg(rgb(t.surface_hover))
                    } else {
                        style
                    }
                })
                .on_drop(JanusApp::window_listener(
                    cx,
                    move |app, drag: &Drag, window, cx| {
                        if let Some(b) = drag.target(app, window, id) {
                            b.edit(Edit::Move(drag.index, i));
                            cx.notify()
                        }
                    },
                ));
        }
        if b.editing {
            let kind = match card.next() {
                Kind::Latest => w("最新值", "Latest"),
                Kind::Bits => w("位图", "Bits"),
                Kind::Table => w("表格", "Table"),
                Kind::Trend => w("趋势", "Trend"),
                Kind::Stats => w("统计", "Statistics"),
                Kind::Gauge => w("观测范围", "Observed range"),
                Kind::Heatmap => w("热力图", "Heatmap"),
                Kind::Xy
                | Kind::Spectrum
                | Kind::NumberRows
                | Kind::Compass
                | Kind::Orientation3
                | Kind::Motion6
                | Kind::Bar
                | Kind::FixedGauge
                | Kind::LedPanel
                | Kind::Histogram
                | Kind::Waterfall
                | Kind::Radar
                | Kind::Sparkline
                | Kind::GpsTrack
                | Kind::Trajectory3d
                | Kind::Terminal => w("最新值", "Latest"),
            };
            let mut tools = row().flex_wrap();
            for (j, (label, e, disabled)) in [
                (kind, Edit::Cycle(i), false),
                (w("宽度", "Width"), Edit::Resize(i), false),
                ("←", Edit::Left(i), i == 0),
                ("→", Edit::Right(i), i + 1 == b.layout.cards.len()),
                (
                    w("复制", "Duplicate"),
                    Edit::Copy(i),
                    b.layout.cards.len() >= LIMIT,
                ),
                (w("删除", "Delete"), Edit::Remove(i), false),
            ]
            .into_iter()
            .enumerate()
            {
                tools = tools
                    .child(btn(&format!("{i}-{j}"), label, Action::Change(e)).disabled(disabled))
            }
            view = view.child(tools)
        }
        cards = cards.child(view)
    }
    let measured = b.width.clone();
    root.child(cards)
        .child(reference::render(app, tab, t, cx))
        .when_some(reference::task(app, tab, t), |root, task| root.child(task))
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first() {
                let width = f32::from(bounds.size.width);
                if (measured.replace(width) - width).abs() >= 0.5 {
                    window.refresh()
                }
            }
        })
}

#[cfg(all(test, feature = "fixture-driver", debug_assertions))]
#[path = "dashboard/gesture_tests.rs"]
mod gesture_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn card(i: usize) -> Card {
        Card {
            group: Group::Rpc(Some(6)),
            source: Source::Flag(i),
            kind: Kind::Latest,
            span: 8,
        }
    }
    #[test]
    fn heatmap_keeps_missing_channels_and_bounds_the_window() {
        let rows = (0..130)
            .map(|i| {
                let mut fields = vec![("raw[0]".to_string(), i as f64)];
                if i != 0 {
                    fields.push(("raw[2]".into(), if i == 129 { f64::NAN } else { 0. }));
                }
                fields.push(("ipd[1]".into(), -100.));
                fields
            })
            .collect::<Vec<_>>();
        let map = Heatmap::collect(
            0,
            rows.iter().rev().map(|r| {
                r.iter().filter_map(|(k, v)| {
                    let (name, index) = channel(k)?;
                    (name == "raw").then_some((index, *v))
                })
            }),
        );
        assert_eq!(map.records, TRACE);
        assert_eq!(map.range, Some((0., 129.)));
        assert_eq!(map.channels.len(), 3);
        assert_eq!(map.channels[0], (Some(129.), TRACE));
        assert_eq!(map.channels[1], (None, 0));
        assert_eq!(map.channels[2], (None, TRACE - 1));
        for theme in [Tokens::LIGHT, Tokens::DARK] {
            assert_ne!(heat_color(theme, None), heat_color(theme, Some(0.)));
            assert_ne!(heat_color(theme, Some(0.)), heat_color(theme, Some(1.)));
        }
    }

    #[test]
    fn observed_gauge_uses_recent_window_and_latest_missing_is_not_stale() {
        let current = gauge((0..200).map(|i| Some(i as f64)).chain([Some(150.)]));
        assert_eq!((current.stats.valid, current.stats.records), (TRACE, TRACE));
        assert_eq!(current.latest, Some(150.));
        assert_eq!(
            current.position,
            Some((150. - 73.) as f32 / (199. - 73.) as f32)
        );
        let missing = gauge([Some(1.), Some(2.), None].into_iter());
        assert_eq!(missing.stats.valid, 2);
        assert_eq!(missing.latest, None);
        assert_eq!(missing.position, None);
        assert_eq!(gauge([Some(1.), Some(f64::NAN)].into_iter()).position, None);
    }

    #[test]
    fn observed_gauge_handles_constant_extreme_and_tiny_ranges() {
        for (samples, expected) in [
            (vec![Some(2.), Some(2.)], None),
            (vec![Some(-f64::MAX), Some(f64::MAX), Some(0.)], Some(0.5)),
            (vec![Some(-f64::MAX), Some(f64::MAX)], Some(1.)),
            (vec![Some(f64::MAX), Some(-f64::MAX)], Some(0.)),
            (vec![Some(0.), Some(f64::from_bits(1))], Some(1.)),
            (vec![None, Some(f64::INFINITY)], None),
        ] {
            assert_eq!(gauge(samples.into_iter()).position, expected);
        }
    }

    #[test]
    fn stats_are_bounded_and_exclude_missing_or_nonfinite_records() {
        let stats = summarize((0..200).map(|i| Some(i as f64)));
        assert_eq!((stats.valid, stats.records), (TRACE, TRACE));
        let values = stats.values.unwrap();
        assert_eq!((values.min, values.max), (72., 199.));
        assert!((values.mean - 135.5).abs() < 1e-10);
        assert!((values.std_dev - ((128_f64.powi(2) - 1.) / 12.).sqrt()).abs() < 1e-10);
        let mixed = summarize(
            [
                None,
                Some(f64::INFINITY),
                Some(f64::NAN),
                Some(1.),
                Some(3.),
            ]
            .into_iter(),
        );
        assert_eq!((mixed.valid, mixed.records), (2, 5));
        assert_eq!(
            mixed.values.unwrap(),
            StatsValues {
                min: 1.,
                max: 3.,
                mean: 2.,
                std_dev: 1.
            }
        );
        let empty = summarize([None, Some(f64::NAN)].into_iter());
        assert_eq!(
            empty,
            Stats {
                records: 2,
                valid: 0,
                values: None
            }
        );
        assert_eq!(stat_display(None), "—");
        assert_eq!(numeric(Some(Value::Text("2"))), None);
        assert_eq!(numeric(Some(Value::Words(1, 2))), None);
    }

    #[test]
    fn stats_remain_finite_for_opposite_extremes_and_identical_values() {
        let values = summarize([Some(-f64::MAX), Some(f64::MAX)].into_iter())
            .values
            .unwrap();
        assert_eq!(
            values,
            StatsValues {
                min: -f64::MAX,
                max: f64::MAX,
                mean: 0.,
                std_dev: f64::MAX
            }
        );
        assert_eq!(
            summarize([Some(0.), Some(0.)].into_iter())
                .values
                .unwrap()
                .std_dev,
            0.
        );
        assert_eq!(
            summarize([Some(f64::MAX)].into_iter())
                .values
                .unwrap()
                .std_dev,
            0.
        );
        assert!(stat_display(Some(f64::MAX)).contains("e"));
    }

    #[test]
    fn dashboard_never_gets_a_file_root_in_memory_only_preferences() {
        assert!(
            crate::pages::settings::Preferences::fixture()
                .dashboard_layout_root()
                .is_none()
        );
    }

    #[test]
    fn pending_restore_is_cancelled_by_explicit_board_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut original = template::Persistence::open(dir.path(), "gh-rpc").unwrap();
        original.save(&[card(1)]).unwrap();
        let mut board = Board::default();
        board.open_persistence(Some(dir.path()), "gh-rpc");
        assert!(board.persistence.as_ref().unwrap().pending());
        board.choices = vec![card(2)];
        board.restore();
        assert!(board.layout.cards.is_empty());
        board.edit(Edit::Add(card(2)));
        assert!(!board.persistence.as_ref().unwrap().pending());
        board.choices = vec![card(1), card(2)];
        board.restore();
        assert_eq!(board.layout.cards, [card(2)]);
        let mut next = Board::default();
        next.open_persistence(Some(dir.path()), "gh-rpc");
        next.choices = board.choices.clone();
        next.restore();
        assert_eq!(next.layout.cards, [card(2)]);
        assert!(next.layout.undo.is_empty());
    }

    #[test]
    fn dragging_moves_without_swapping_and_invalidates_old_gestures() {
        let mut layout = Layout {
            cards: (0..4).map(card).collect(),
            ..Default::default()
        };
        let before = layout.revision.clone();
        layout.apply(Edit::Move(0, 2));
        assert_eq!(layout.cards, [card(1), card(2), card(0), card(3)]);
        assert_eq!(layout.undo.len(), 1);
        assert!(!Rc::ptr_eq(&layout.revision, &before));
        let stale = layout.revision.clone();
        layout.apply(Edit::Move(3, 0));
        assert_eq!(layout.cards, [card(3), card(1), card(2), card(0)]);
        layout.apply(Edit::Undo);
        assert_eq!(layout.cards, [card(1), card(2), card(0), card(3)]);
        assert!(!Rc::ptr_eq(&layout.revision, &stale));
        layout.apply(Edit::Undo);
        assert_eq!(layout.cards, [card(0), card(1), card(2), card(3)]);
        for ignored in [
            Edit::Move(1, 1),
            Edit::Move(4, 0),
            Edit::Move(0, usize::MAX),
            Edit::SetSpan(1, 10),
            Edit::SetSpan(1, 8),
        ] {
            layout.apply(ignored);
        }
        assert!(layout.undo.is_empty());
        assert!(!Rc::ptr_eq(&layout.revision, &before));
    }
    #[test]
    fn dragging_snaps_from_either_edge_and_only_release_records_undo() {
        let grid = Grid::new(1200., Columns::TwentyFour);
        let mut layout = Layout {
            cards: vec![card(1)],
            ..Default::default()
        };
        let right = ResizeAnchor {
            grid,
            span: 8,
            x: grid.span(8),
            left: false,
        };
        let left = ResizeAnchor {
            x: grid.width() - grid.span(8),
            left: true,
            ..right
        };
        for span in SPANS {
            assert_eq!(right.snap(grid.span(span)), span);
            assert_eq!(left.snap(grid.width() - grid.span(span)), span);
        }
        assert!(layout.undo.is_empty());
        assert_eq!(right.release(800., 1100.), None);
        assert_eq!(right.release(grid.width(), right.x), None);
        let next = left.release(grid.width(), 0.).unwrap();
        layout.apply(Edit::SetSpan(0, next));
        assert_eq!(layout.cards[0].span, 24);
        assert_eq!(layout.undo.len(), 1);
        layout.apply(Edit::Undo);
        assert_eq!(layout.cards[0].span, 8);
        let grid = Grid::new(750., Columns::TwentyFour);
        assert_eq!(rendered_span(grid, 8), 12);
        let narrow = ResizeAnchor {
            grid,
            x: grid.span(12),
            span: 12,
            left: false,
        };
        assert_eq!(narrow.release(grid.width(), 0.), None);
        assert_eq!(narrow.release(grid.width(), grid.width()), Some(24));
        assert_eq!(rendered_span(Grid::new(460., Columns::TwentyFour), 8), 24);
    }
    #[test]
    fn layout_edits_bound_history_and_preserve_source() {
        let mut l = Layout::default();
        l.apply(Edit::Add(card(0)));
        l.apply(Edit::Add(card(1)));
        l.apply(Edit::Left(1));
        assert_eq!(l.cards, [card(1), card(0)]);
        l.apply(Edit::Copy(0));
        l.apply(Edit::Resize(0));
        l.apply(Edit::Cycle(0));
        l.apply(Edit::Cycle(0));
        assert_eq!(l.cards[0].kind, Kind::Bits);
        assert_eq!(l.cards[0].span, 12);
        assert_eq!(l.cards[1], card(1));
        l.apply(Edit::Remove(0));
        l.apply(Edit::Undo);
        assert_eq!(l.cards[0].kind, Kind::Bits);
        for _ in 0..100 {
            l.apply(Edit::Copy(0));
            l.apply(Edit::Resize(0))
        }
        assert_eq!(l.cards.len(), LIMIT);
        assert_eq!(l.undo.len(), 32);
        l.apply(Edit::Right(usize::MAX));
        l.apply(Edit::Left(usize::MAX));
        assert_eq!(l.cards.len(), LIMIT);
    }
    #[test]
    fn revision_replaces_stream_without_reusing_field_values() {
        let a = Group::Gh {
            function: 3,
            revision: 1,
        };
        let b = Group::Gh {
            function: 3,
            revision: 2,
        };
        assert!(same_stream(a, b));
        assert_ne!(a, b);
        assert!(!same_stream(
            a,
            Group::Gh {
                function: 4,
                revision: 1
            }
        ));
        assert!(!same_stream(Group::Rpc(None), Group::Rpc(Some(0))));
        assert_eq!(
            display(Some(Value::Unsigned(u64::MAX))),
            u64::MAX.to_string()
        );
        assert_ne!(display(None), display(Some(Value::Number(0.))));
        let mut text = card(0);
        text.source = Source::Text("state".into());
        assert_eq!(text.next(), Kind::Table);
    }
}
