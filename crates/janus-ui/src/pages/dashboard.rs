//! Online read-only dashboard. Device and protocol ownership stays in AppService.
use gpui_kit::InteractiveElement;
mod acquisition;
mod appearance;
mod layout;
mod model;
mod orientation_model;
mod presets;
mod sources;
pub(crate) use sources::shortcut;
mod controls;
mod families;
mod invalid;
mod invalid_rules;
use invalid_rules::{InvalidFilters, RuleSet};
mod query;
mod replay;
mod state;
mod storage;
mod tabs;
mod widgets;
pub(crate) use widgets::compact_number;
mod canvas;
#[cfg(all(test, feature = "fixture-driver", debug_assertions))]
mod integration;
#[cfg(all(test, feature = "fixture-driver", debug_assertions))]
mod native;
use super::protocols::board_fields as fields;
use crate::{
    JanusApp,
    ui::{
        self, Tokens,
        design::{control, space},
    },
};
use fields::{Card, Kind};
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::{
    AnyElement, Context, Div, IntoElement, ParentElement, Styled, Window,
    base::{Disableable, Selectable},
    component::button::Button,
    div,
    prelude::FluentBuilder,
    px, rgb,
};
use janus_services::Language;
use model::*;
use std::{collections::HashMap, path::PathBuf};
use uuid::Uuid;

const PANEL: f32 = 240.;
const KEEP_CANVAS: f32 = 640.;

#[derive(Default)]
pub(crate) struct Workspace {
    doc: Board,
    polling: acquisition::Polling,
    others: Vec<Board>,
    saved: HashMap<Uuid, Vec<u8>>,
    // Small menu metadata from successful persisted snapshots, not live drafts.
    saved_names: HashMap<Uuid, String>,
    tabs: tabs::OpenTabs,
    root: Option<PathBuf>,
    initialized: bool,
    busy: bool,
    failed: bool,
    hub: sources::Hub,
    recording: Option<replay::Runtime>,
    recording_setup: Option<replay::Setup>,
    parked: HashMap<Uuid, HashMap<u32, sources::Parked>>,
    pending_add: Option<sources::Pending>,
    enlarged: Option<u32>,
    detail_scroll: gpui_kit::ScrollHandle,
    paused: bool,
    slot: Option<u32>,
    next_slot: u32,
    selected: Option<u32>,
    layout_properties: bool,
    section: u32,
    revision: u64,
    undo: Vec<Board>,
    redo: Vec<Board>,
    dirty: bool,
    drafts: std::collections::BTreeSet<Uuid>,
    queue: std::collections::BTreeSet<Uuid>,
    asking: bool,
    allow_close: bool,
    auto_at: Option<std::time::Instant>,
    editing: bool,
    left: bool,
    right: bool,
    last_right: bool,
    drag: Option<canvas::Drag>,
    candidate: Option<Card>,
    candidate_group: Option<janus_services::dashboard::Group>,
    pub(crate) charts: super::plot::board::Views,
    projections: HashMap<u32, fields::Projection>,
    board_scroll: gpui_kit::ScrollHandle,
    grids: canvas::GridCache,
    spectra: std::cell::RefCell<widgets::SpectrumCache>,
    motion: std::cell::RefCell<widgets::MotionCache>,
    terminal_views: std::cell::RefCell<HashMap<u32, TerminalView>>,
    trajectory_views: HashMap<u32, widgets::TrajectoryView>,
    cadence: state::Cadence,
    focus: Option<gpui_kit::FocusHandle>,
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    probe: Option<native::Probe>,
    error: Option<Problem>,
}
#[derive(Default)]
struct TerminalView {
    scroll: gpui_kit::ScrollHandle,
    mark: (u64, u64),
    following: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    Invalid,
    Unavailable,
    Conflict,
    Recording,
    RecordingChanged,
}

impl Workspace {
    pub(crate) fn has_unsaved(&self) -> bool {
        self.busy || self.dirty || !self.drafts.is_empty()
    }
    fn mark_pending(&mut self) {
        if self.dirty {
            let id = self.doc.board_id;
            self.drafts.insert(id);
            if self.saved.contains_key(&id) && self.auto_at.is_some() {
                self.queue.insert(id);
            }
        }
    }
    pub(crate) fn cancel_trajectory_drag(&mut self) -> bool {
        let mut changed = false;
        for view in self.trajectory_views.values_mut() {
            changed |= view.end_drag();
        }
        changed
    }
    pub(crate) fn trajectory_pointer(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        held_left: bool,
    ) {
        for view in self.trajectory_views.values_mut() {
            view.cancel_if_outside(position, held_left);
        }
    }
    pub(crate) fn cancel_drag(&mut self) -> bool {
        // Do not short-circuit: cancel both independent gestures.
        self.drag.take().is_some() | self.cancel_trajectory_drag()
    }
    pub(crate) fn finish_edit(&mut self) {
        self.cancel_drag();
        self.enlarged = None;
        self.pending_add = None;
        self.candidate = None;
        self.candidate_group = None;
        self.editing = false;
        self.layout_properties = false;
        self.left = false;
        self.right = false;
    }
    fn select_widget(&mut self, id: u32) {
        self.selected = Some(id);
        self.layout_properties = false;
    }
    fn widget_properties(&self) -> bool {
        !self.layout_properties && self.selected.is_some_and(|id| self.doc.get(id).is_some())
    }
    fn toggle(&mut self, right: bool) {
        if !self.editing {
            return;
        }
        self.drag = None;
        self.last_right = right;
        if right {
            self.right = !self.right
        } else {
            self.left = !self.left
        }
    }
    fn panels(&self, width: f32) -> (bool, bool, bool) {
        let n = u8::from(self.left) + u8::from(self.right);
        if !self.editing || n == 0 {
            return (false, false, false);
        }
        if width - (PANEL + space::SM) * f32::from(n) >= KEEP_CANVAS {
            return (self.left, self.right, false);
        }
        let r = self.right && (!self.left || self.last_right);
        (!r, r, true)
    }
    pub(crate) fn status(&self, en: bool) -> String {
        if let Some(e) = self.error {
            return match e {
                Problem::Invalid => word(en, "布局无效", "Invalid layout"),
                Problem::Unavailable => word(en, "来源失效", "Source unavailable"),
                Problem::Conflict => word(en, "保存冲突", "Save conflict"),
                Problem::Recording => word(
                    en,
                    "无法打开录制文件或字段不匹配",
                    "Recording could not be opened or fields do not match",
                ),
                Problem::RecordingChanged => word(
                    en,
                    "录制文件已变化，请重新打开",
                    "Recording changed; reopen the file",
                ),
            }
            .into();
        }
        if self.failed {
            return word(
                en,
                "布局保存失败或已被其他标签修改",
                "Layout could not be saved or was edited in another tab",
            )
            .into();
        }
        if let Some(recording) = &self.recording {
            return recording.status(en).into();
        }
        let mut unavailable = 0;
        let mut disconnected = 0;
        for slot in &self.doc.slots {
            match self.hub.slots.get(&slot.id) {
                Some(live) if live.disconnected => disconnected += 1,
                Some(live) if !live.invalid => (),
                _ => unavailable += 1,
            }
        }
        if unavailable > 0 || disconnected > 0 {
            let mut status = Vec::with_capacity(2);
            if unavailable > 0 {
                status.push(format!(
                    "{} · {unavailable}",
                    word(en, "来源失效", "Source unavailable")
                ));
            }
            if disconnected > 0 {
                status.push(format!(
                    "{} · {disconnected}",
                    word(en, "已断开", "Disconnected")
                ));
            }
            return status.join(" · ");
        }
        for slot in &self.doc.slots {
            if let Some(live) = self.hub.slots.get(&slot.id) {
                // A slot used exclusively by terminals does not consume the
                // protocol decoder's records. Keep real parser diagnostics
                // for mixed sources and any section-level numeric predicate.
                let terminal_only = self
                    .doc
                    .widgets
                    .iter()
                    .any(|c| c.kind == Kind::Terminal && c.terminal_slot == Some(slot.id))
                    && !self
                        .doc
                        .widgets
                        .iter()
                        .any(|c| c.kind != Kind::Terminal && c.uses(slot.id))
                    && !self
                        .doc
                        .sections
                        .iter()
                        .any(|s| s.rule.as_ref().is_some_and(|r| r.key.slot == slot.id));
                let problem = if terminal_only {
                    live.terminal_warning(en, false)
                } else {
                    live.warning(en)
                };
                if let Some(problem) = problem {
                    return format!("{} · {problem}", slot.label);
                }
            }
        }
        self.doc.label(en)
    }
}
fn word(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}
fn action(
    id: impl Into<String>,
    label: impl Into<String>,
    cx: &Context<JanusApp>,
    f: impl Fn(&mut Workspace) + 'static,
) -> Button {
    ui::regular_button(Button::new(format!("board-{}", id.into())))
        .label(label.into())
        .on_click(cx.listener(move |app, _, _, cx| {
            f(&mut app.dashboard);
            cx.notify()
        }))
}
fn row() -> Div {
    div().flex().items_center().gap(px(space::SM))
}
fn stack() -> Div {
    div().flex().flex_col().min_h_0().gap(px(space::SM))
}
pub(crate) fn render(
    app: &JanusApp,
    window: &Window,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let en = app.language == Language::English;
    let tr = |z, e| word(en, z, e);
    let b = &app.dashboard;
    let width = (super::workspace_width(app, window) - 2. * space::MD).max(1.);
    let (l, r, overlay) = b.panels(width);
    let bar = controls::toolbar(app, window, l, r, cx);
    let center = canvas::render(
        app,
        window,
        t,
        width
            - if overlay {
                0.
            } else {
                (l as u8 + r as u8) as f32 * (PANEL + space::SM)
            },
        cx,
    );
    let mut panel = |right: bool| {
        let body = if right {
            let content_id = if b.widget_properties() {
                format!("board-right-component-{}", b.selected.unwrap_or_default())
            } else {
                format!("board-right-layout-{}", b.section)
            };
            stack()
                .flex_1()
                .min_h_0()
                .id("board-right")
                .child(controls::property_tabs(app, cx))
                .child(
                    // The scroll viewport owns the available height, not the
                    // form itself. A natural-height child prevents nested
                    // property groups from flex-shrinking/overlapping when
                    // the selected widget exposes more settings than fit.
                    stack()
                        .id(content_id)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(controls::properties(app, t, cx).flex_none().w_full()),
                )
                .into_any_element()
        } else {
            controls::sources_panel(app, t, cx)
                .id("board-left")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .into_any_element()
        };
        ui::card(
            &t,
            Some(
                if right {
                    tr("属性", "Properties")
                } else {
                    tr("数据源", "Sources")
                }
                .into(),
            ),
            body,
        )
        .w(px(PANEL.min(width)))
        .h_full()
        .flex_none()
    };
    let main = row()
        .relative()
        .flex_1()
        .min_h_0()
        .when(l && !overlay, |d| d.child(panel(false)))
        .child(center)
        .when(r && !overlay, |d| d.child(panel(true)))
        .when(overlay, |d| {
            d.child(
                panel(r)
                    .absolute()
                    .top_0()
                    .when(r, |x| x.right_0())
                    .when(l, |x| x.left_0())
                    .occlude(),
            )
        });
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    let (bar, main) = if let Some(p) = &b.probe {
        (p.observe(true, bar), p.observe(false, main))
    } else {
        (bar, main)
    };
    stack()
        .size_full()
        .p(px(space::MD))
        .text_color(rgb(t.ink))
        .child(bar)
        .children(replay::toolbar(app, cx))
        .child(acquisition::toolbar(app, cx))
        .child(main)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_keeps_unsaved_sections_and_queues_saved_layouts() {
        let mut w = Workspace::default();
        let mut b = w.doc.clone();
        b.sections[0].title = "Power".into();
        assert!(w.commit(b.clone()));
        w.open(Board::default());
        assert_eq!(w.others[0], b);
        assert!(w.has_unsaved());
        assert!(!w.dirty);
        let i = w
            .others
            .iter()
            .position(|v| v.board_id == b.board_id)
            .unwrap();
        let old = w.others.remove(i);
        w.open(old);
        assert!(w.dirty);
        w.saved.insert(b.board_id, serde_json::to_vec(&b).unwrap());
        b.sections[0].collapsed = true;
        assert!(w.commit(b.clone()));
        w.open(Board::default());
        assert!(w.queue.contains(&b.board_id));
        assert!(w.drafts.contains(&b.board_id));
        let i = w
            .others
            .iter()
            .position(|v| v.board_id == b.board_id)
            .unwrap();
        let old = w.others.remove(i);
        w.open(old);
        assert!(w.auto_at.is_some());
        assert!(w.queue.is_empty());
        assert!(w.doc.sections[0].collapsed);
    }
    #[test]
    fn property_tabs_follow_selection_without_changing_layout_or_opening_panels() {
        let mut w = Workspace::default();
        assert!(!w.widget_properties());
        w.doc.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "Source".into(),
            max_age_ms: None,
        });
        let id = w.doc.append(
            1,
            1,
            &Card {
                group: janus_services::dashboard::Group::Generic,
                source: fields::Source::Signal("CH1".into()),
                kind: Kind::Latest,
                span: 8,
            },
        );
        let before = w.doc.clone();
        w.editing = true;
        w.select_widget(id);
        assert!(w.widget_properties());
        assert!(!w.left && !w.right);
        w.layout_properties = true;
        assert!(!w.widget_properties());
        assert_eq!(w.selected, Some(id));
        w.select_widget(id);
        assert!(w.widget_properties());
        w.finish_edit();
        assert!(!w.layout_properties);
        assert!(!w.left && !w.right);
        assert_eq!(w.doc, before);
        w.selected = None;
        assert!(!w.widget_properties());
    }
    #[test]
    fn panels_never_consume_browse_space() {
        let mut b = Workspace::default();
        b.toggle(false);
        assert_eq!(b.panels(1440.), (false, false, false));
        b.editing = true;
        assert_eq!(b.panels(1440.), (false, false, false));
        b.toggle(false);
        b.toggle(true);
        assert_eq!(b.panels(1342.), (true, true, false));
        assert_eq!(b.panels(782.), (false, true, true));
        assert_eq!(b.panels(1342.), (true, true, false));
        b.finish_edit();
        b.editing = true;
        assert_eq!(b.panels(1342.), (false, false, false));
    }
}
