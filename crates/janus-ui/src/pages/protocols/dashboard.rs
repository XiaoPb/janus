//! Display-only cards scoped to one protocol tab. Never submit a device command.
use super::*;
use crate::ui::grid::{Columns, Grid};
use gpui_kit::base::Selectable;
use gpui_kit::{PathBuilder, canvas, point};
use janus_services::dashboard::{Feed, Field as Key, Group, Value, group};
use std::collections::VecDeque;
#[path = "dashboard_template.rs"]
mod template;

const LIMIT: usize = 16;
const PAGE: usize = 8;
const TRACE: usize = 128;
const CARD_MIN: f32 = FIELD_MAX_WIDTH;
const TRACE_HEIGHT: f32 = control::FORM * 3.;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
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
    fn key(&self) -> Key<'_> {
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
    fn label(&self) -> String {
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
struct Card {
    group: Group,
    source: Source,
    kind: Kind,
    span: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Latest,
    Trend,
    Table,
    Bits,
}
impl Card {
    fn label(&self) -> String {
        let key = self.source.label();
        match self.group {
            Group::Rpc(Some(id)) => format!("RPC {id} · {key}"),
            Group::Gh { function, .. } => format!("F{function} · {key}"),
            Group::Rpc(None) => format!("RPC · {key}"),
            Group::Generic => key,
        }
    }
    fn next(&self) -> Kind {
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
            Kind::Table => Kind::Latest,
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
    Left(usize),
    Right(usize),
    Cycle(usize),
    Undo,
}
#[derive(Default)]
struct Layout {
    cards: Vec<Card>,
    undo: VecDeque<Vec<Card>>,
}
impl Layout {
    fn apply(&mut self, edit: Edit) {
        let mut next = self.cards.clone();
        let n = next.len();
        match edit {
            Edit::Replace(cards) if (1..=LIMIT).contains(&cards.len()) => next = cards,
            Edit::Undo => {
                if let Some(old) = self.undo.pop_back() {
                    self.cards = old
                }
                return;
            }
            Edit::Add(card) if n < LIMIT => next.push(card),
            Edit::Copy(i) if i < n && n < LIMIT => next.insert(i + 1, next[i].clone()),
            Edit::Remove(i) if i < n => {
                next.remove(i);
            }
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
        if self.undo.len() == 32 {
            self.undo.pop_front();
        }
        self.undo
            .push_back(std::mem::replace(&mut self.cards, next));
    }
}
#[derive(Default)]
pub(super) struct Board {
    pending: Option<std::rc::Rc<()>>,
    template_error: bool,
    feed: Option<Feed>,
    layout: Layout,
    paused: bool,
    editing: bool,
    page: usize,
    choices: Vec<Card>,
    width: std::rc::Rc<std::cell::Cell<f32>>,
}
fn choices(feed: &Feed) -> Vec<Card> {
    let mut seen = Vec::new();
    let mut result = vec![];
    for r in feed.rows().rev() {
        let g = group(r);
        if seen.iter().any(|s| same_stream(*s, g)) {
            continue;
        }
        seen.push(g);
        let mut add = |source| {
            if result.len() < 1024 {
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
fn same_stream(a: Group, b: Group) -> bool {
    match (a, b) {
        (Group::Gh { function: x, .. }, Group::Gh { function: y, .. }) => x == y,
        _ => a == b,
    }
}
impl Board {
    fn refresh(&mut self, service: &janus_services::AppService) -> bool {
        let Some(feed) = self.feed.as_mut() else {
            return false;
        };
        let before = feed.rows().next_back().map(|r| r.seq);
        if !feed.refresh(service) {
            *self = Self::default();
            return true;
        }
        if before == feed.rows().next_back().map(|r| r.seq) {
            return false;
        }
        if self.editing {
            self.choices = choices(feed);
            self.page = self.page.min(self.choices.len().saturating_sub(1) / PAGE)
        }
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
fn button(
    tab: &Tab,
    id: String,
    label: String,
    action: Action,
    cx: &mut Context<JanusApp>,
) -> Button {
    let lease = tab.lease.clone();
    let tab_id = tab.id;
    regular_button(Button::new(format!("dashboard-{tab_id}-{id}")))
        .label(label)
        .disabled(tab.board.pending.is_some())
        .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
            if !lease.valid(app) {
                return;
            }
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
                Action::Template(save) => template::choose(tab, save, cx),
                Action::Toggle => {
                    if b.feed.is_some() {
                        b.feed = None;
                        b.choices.clear();
                        b.paused = false
                    } else if let Some(feed) = Feed::attach(&app.service, lease.binding) {
                        b.editing = b.layout.cards.is_empty();
                        b.choices = choices(&feed);
                        b.page = 0;
                        b.feed = Some(feed)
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
                    if let Some(f) = &b.feed {
                        b.editing = !b.editing;
                        b.choices = choices(f);
                        b.page = 0
                    }
                }
                Action::Page(p) => b.page = p,
                Action::Change(e) => b.layout.apply(e),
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
fn value_view(card: &Card, feed: &Feed, t: Tokens) -> Div {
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
pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = &tab.board;
    let mut btn = |id: &str, text: &str, a| button(tab, id.to_owned(), text.to_owned(), a, cx);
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
    for (i, card) in b.layout.cards.iter().enumerate() {
        let span = [8, 12, 24]
            .into_iter()
            .find(|s| *s >= card.span && grid.span(*s) >= CARD_MIN)
            .unwrap_or(24);
        let mut view = stack()
            .w(px(grid.span(span)))
            .flex_none()
            .gap(px(space::SM))
            .child(hint(card.label(), t))
            .child(value_view(card, feed, t));
        if b.editing {
            let kind = match card.next() {
                Kind::Latest => w("最新值", "Latest"),
                Kind::Bits => w("位图", "Bits"),
                Kind::Table => w("表格", "Table"),
                Kind::Trend => w("趋势", "Trend"),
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
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first() {
                let width = f32::from(bounds.size.width);
                if (measured.replace(width) - width).abs() >= 0.5 {
                    window.refresh()
                }
            }
        })
}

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
