use super::log_filter::{Logic, Matcher, Mode, Rule};
use super::{Action, Cx, Fields, Session, attach_terminal_action, col, profile_form, text};
use crate::{
    JanusApp,
    components::app_icon::{Icon, IconId},
    ui::{
        Tokens,
        design::{control, space},
    },
};
use gpui_kit::{
    AnyElement, AppContext, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
    base::input::{InputEvent, InputState},
    component::button::{Button, ButtonVariant, ButtonVariants},
    component::{Disableable, Sizable},
    div, px, relative, rgb,
};

const MAX_RULES: usize = 8;
const PANEL_WIDTH: f32 = 480.;

struct Draft {
    input: Entity<InputState>,
    mode: Mode,
    case_sensitive: bool,
}

pub(super) struct State {
    open: bool,
    epoch: Option<u64>,
    rules: Vec<Draft>,
    all: bool,
    applied: Option<(u64, Matcher)>,
    revision: u64,
    error: Option<usize>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            epoch: None,
            rules: Vec::new(),
            all: true,
            applied: None,
            revision: 0,
            error: None,
        }
    }
}
impl State {
    pub(super) fn applied(&self, epoch: u64) -> Option<&Matcher> {
        self.applied
            .as_ref()
            .filter(|(e, _)| *e == epoch)
            .map(|(_, m)| m)
    }

    pub(super) fn open(&self, epoch: u64) -> bool {
        self.open && self.epoch == Some(epoch)
    }

    pub(super) fn revision(&self, epoch: u64) -> Option<(u64, u64)> {
        self.applied(epoch)
            .is_some()
            .then_some((epoch, self.revision))
    }

    fn push(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        if self.rules.len() >= MAX_RULES {
            return;
        }
        let input = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(w, cx);
        self.rules.push(Draft {
            input,
            mode: Mode::Plain,
            case_sensitive: false,
        });
    }

    pub(super) fn show(&mut self, epoch: u64, w: &mut Window, cx: &mut Cx<'_>) {
        if self.epoch != Some(epoch) {
            *self = Self::default();
            self.epoch = Some(epoch);
        }
        if self.rules.is_empty() {
            self.push(w, cx);
        }
        if let Some(rule) = self.rules.first() {
            rule.input.read(cx).focus_handle(cx).focus(w, cx);
        }
        self.open = true;
    }

    fn clear(&mut self) {
        self.applied = None;
        self.error = None;
    }

    fn apply(&mut self, epoch: u64, encoding: super::TerminalEncoding, cx: &Cx<'_>) {
        let rules: Vec<_> = self
            .rules
            .iter()
            .map(|d| Rule {
                pattern: d.input.read(cx).value().to_string(),
                mode: d.mode,
                case_sensitive: d.case_sensitive,
            })
            .collect();
        let logic = if self.all { Logic::All } else { Logic::Any };
        match Matcher::compile(&rules, logic, |s| encoding.encode(s)) {
            Ok(m) => {
                self.error = None;
                self.revision = self.revision.saturating_add(1);
                self.applied = Some((epoch, m));
            }
            Err(error) => self.error = Some(error.rule_index),
        }
    }
}

impl State {
    pub(super) fn smoke_apply(&mut self, epoch: u64, w: &mut Window, cx: &mut Cx<'_>) {
        assert!(self.open(epoch));
        assert!(self.all);
        let first = &mut self.rules[0];
        first.mode = Mode::Regex;
        first
            .input
            .update(cx, |input, cx| input.set_value("^FILTER_OK$", w, cx));
        self.apply(epoch, super::TerminalEncoding::Utf8, cx);
        assert!(self.open(epoch));
    }
    pub(super) fn smoke_clear(&mut self, epoch: u64) {
        assert!(self.applied(epoch).is_some());
        self.clear();
        assert!(self.open(epoch));
    }
}

pub(super) fn trigger(s: &Session, f: &Fields, en: bool, cx: &mut Cx<'_>) -> Button {
    let label = if en { "Find" } else { "查找" };
    let button = Button::new("mqtt-search-trigger")
        .small()
        .h(px(control::TERMINAL))
        .ghost()
        .tooltip(label)
        .accessibility_label(label)
        .toggled(f.log_filter.open(s.epoch) || f.log_filter.applied(s.epoch).is_some())
        .child(Icon::new(IconId::Search).size(px(control::INLINE_ICON)));
    attach_terminal_action(button, s, Action::Find, false, cx)
}

pub(super) fn shortcut(key: &gpui_kit::Keystroke) -> bool {
    let m = key.modifiers;
    key.key == "f"
        && (if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        })
        && !m.alt
        && !m.shift
        && !m.function
}

// The listener already scopes the native detached window. An inline TCP peer
// additionally needs the captured selection stamp because both peers share a window.
struct Owner {
    id: u64,
    epoch: u64,
    kind: &'static str,
    inline: bool,
    stamp: Option<(u64, u64)>,
}
impl Owner {
    fn new(s: &Session) -> Self {
        Self {
            id: s.id,
            epoch: s.epoch,
            kind: s.kind,
            inline: s.hidden_tcp_peer,
            stamp: s.network.as_ref().and_then(|link| link.inline_selection),
        }
    }

    fn current(&self, app: &JanusApp, w: &Window) -> bool {
        let handle = w.window_handle();
        !app.searching
            && app.route.key() == self.kind
            && app.terminal_input_window(app.route, self.id) == Some((handle, self.stamp))
            && app.devices_ui.active_terminal_id(self.kind) == Some(self.id)
            && app
                .devices_ui
                .mock
                .sessions
                .get(&self.id)
                .is_some_and(|s| s.epoch == self.epoch && s.panel.is_none() && !s.screen_visible())
            && (!self.inline
                || self.stamp.is_some_and(|stamp| {
                    app.inline_tcp_terminal_origin_current(self.id, stamp, w.window_handle())
                }))
    }
}

pub(super) fn open_for_session(app: &mut JanusApp, w: &mut Window, cx: &mut Cx<'_>) -> bool {
    let kind = app.route.key();
    let Some(owner) = app
        .devices_ui
        .active_terminal_id(kind)
        .and_then(|id| app.devices_ui.mock.sessions.get(&id))
        .map(Owner::new)
    else {
        return false;
    };
    open_owned(app, owner, w, cx)
}

pub(super) fn open_captured(
    app: &mut JanusApp,
    id: u64,
    epoch: u64,
    w: &mut Window,
    cx: &mut Cx<'_>,
) {
    let Some(owner) = app
        .devices_ui
        .mock
        .sessions
        .get(&id)
        .filter(|s| s.epoch == epoch)
        .map(Owner::new)
    else {
        return;
    };
    open_owned(app, owner, w, cx);
}

fn open_owned(app: &mut JanusApp, owner: Owner, w: &mut Window, cx: &mut Cx<'_>) -> bool {
    if !owner.current(app, w) {
        return false;
    }
    let Some(f) = app.devices_ui.fields.get_mut(&owner.id) else {
        return false;
    };
    f.log_filter.show(owner.epoch, w, cx);
    cx.notify();
    true
}

fn control_button(
    key: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    active: bool,
    session: &Session,
    cx: &mut Cx<'_>,
    run: impl Fn(&mut State, &mut Window, &mut Cx<'_>) + 'static,
) -> Button {
    let owner = Owner::new(session);
    let b = Button::new(key)
        .small()
        .h(px(control::TERMINAL))
        .label(label);
    (if active {
        b.with_variant(ButtonVariant::Primary)
    } else {
        b.ghost()
    })
    .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
        if owner.current(app, w)
            && let Some(f) = app.devices_ui.fields.get_mut(&owner.id)
            && f.log_filter.open(owner.epoch)
        {
            run(&mut f.log_filter, w, cx);
            cx.notify();
        }
    }))
}

pub(super) fn panel(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> Option<AnyElement> {
    let state = &f.log_filter;
    if !state.open(s.epoch) || s.screen_visible() || s.panel.is_some() {
        return None;
    }
    let l = |zh, eng| if en { eng } else { zh };
    let mut rows = col().gap(px(space::XS));
    for (i, draft) in state.rules.iter().enumerate() {
        let mut options = div().flex().items_center().flex_wrap().gap(px(space::XXS));
        for (mode, label) in [
            (Mode::Plain, l("普通", "Normal")),
            (Mode::Extended, l("扩展", "Extended")),
            (Mode::Regex, l("正则", "Regex")),
        ] {
            options = options.child(control_button(
                format!("log-filter-mode-{i}-{mode:?}"),
                label,
                mode == draft.mode,
                s,
                cx,
                move |state, _, _| {
                    if let Some(d) = state.rules.get_mut(i) {
                        d.mode = mode;
                        state.error = None;
                    }
                },
            ));
        }
        options = options.child(control_button(
            format!("log-filter-case-{i}"),
            l("区分大小写", "Match case"),
            draft.case_sensitive,
            s,
            cx,
            move |state, _, _| {
                if let Some(d) = state.rules.get_mut(i) {
                    d.case_sensitive = !d.case_sensitive;
                    state.error = None;
                }
            },
        ));
        options = options.child(
            control_button(
                format!("log-filter-remove-{i}"),
                l("删除规则", "Remove rule"),
                false,
                s,
                cx,
                move |state, _, _| {
                    if state.rules.len() > 1 && i < state.rules.len() {
                        state.rules.remove(i);
                        state.error = None;
                    }
                },
            )
            .disabled(state.rules.len() < 2),
        );
        rows = rows.child(
            col()
                .gap(px(space::XXS))
                .child(
                    profile_form::terminal_input(&draft.input)
                        .aria_label(l("查找", "Find"))
                        .cleanable(true),
                )
                .child(options)
                .children(
                    (state.error == Some(i)).then(|| text(l("规则无效", "Invalid rule"), t.danger)),
                ),
        );
    }

    let id = s.id;
    let epoch = s.epoch;
    let encoding = s.effective_encoding();
    let close = l("关闭", "Close");
    let owner = Owner::new(s);
    let close_button = Button::new("log-filter-close")
        .small()
        .h(px(control::TERMINAL))
        .ghost()
        .accessibility_label(close)
        .tooltip(close)
        .child(Icon::new(IconId::Close).size(px(control::INLINE_ICON)))
        .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
            if owner.current(app, w)
                && let Some(f) = app.devices_ui.fields.get_mut(&owner.id)
                && f.log_filter.open(owner.epoch)
            {
                f.log_filter.open = false;
                if owner.kind == "mqtt" {
                    f.draft.read(cx).focus_handle(cx).focus(w, cx);
                } else {
                    f.log.editor.read(cx).focus_handle(cx).focus(w, cx);
                }
                cx.notify();
            }
        }));

    Some(
        div()
            .absolute()
            .top(px(space::XL))
            .right_0()
            .w(px(PANEL_WIDTH))
            .max_w(relative(1.))
            .max_h(relative(0.85))
            .flex()
            .flex_col()
            .p(px(space::SM))
            .child(
                col()
                    .id(("log-filter-panel", id))
                    .min_h_0()
                    .overflow_y_scroll()
                    .occlude()
                    .gap(px(space::SM))
                    .p(px(space::SM))
                    .rounded(crate::ui::design::corner::LG)
                    .border_1()
                    .border_color(rgb(t.line))
                    .bg(rgb(t.surface))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(text(l("查找", "Find"), t.ink))
                            .child(div().flex_1())
                            .child(close_button),
                    )
                    .child(rows)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(space::XXS))
                            .child(
                                control_button(
                                    "log-filter-add",
                                    l("添加规则", "Add rule"),
                                    false,
                                    s,
                                    cx,
                                    |state, w, cx| state.push(w, cx),
                                )
                                .disabled(state.rules.len() >= MAX_RULES),
                            )
                            .child(control_button(
                                "log-filter-all",
                                l("全部", "All"),
                                state.all,
                                s,
                                cx,
                                |state, _, _| state.all = true,
                            ))
                            .child(control_button(
                                "log-filter-any",
                                l("任一", "Any"),
                                !state.all,
                                s,
                                cx,
                                |state, _, _| state.all = false,
                            ))
                            .child(
                                control_button(
                                    "log-filter-clear",
                                    l("清除筛选", "Clear filter"),
                                    false,
                                    s,
                                    cx,
                                    |state, _, _| state.clear(),
                                )
                                .disabled(state.applied(epoch).is_none()),
                            )
                            .child(control_button(
                                "log-filter-apply",
                                l("应用", "Apply"),
                                true,
                                s,
                                cx,
                                move |state, _, cx| state.apply(epoch, encoding, cx),
                            )),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn find_shortcut_does_not_capture_global_search_or_text() {
        let key = gpui_kit::Keystroke::parse;
        assert_eq!(
            shortcut(&key("ctrl-f").unwrap()),
            !cfg!(target_os = "macos")
        );
        assert_eq!(shortcut(&key("cmd-f").unwrap()), cfg!(target_os = "macos"));
        assert!(!shortcut(&key("ctrl-k").unwrap()));
        assert!(!shortcut(&key("f").unwrap()));
        assert!(!shortcut(&key("ctrl-shift-f").unwrap()));
    }
}
