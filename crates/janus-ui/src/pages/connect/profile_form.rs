//! Choice menus never open a connection. Commit only into the originating draft.
use super::super::models::BAUD_RATES;
use super::*;
use gpui_kit::{
    App, RenderOnce, WeakEntity,
    component::{
        IndexPath,
        select::{SearchableVec, Select, SelectEvent, SelectState},
    },
};
const FIELD_MIN_WIDTH: f32 = 164.;
const MENU_MAX_HEIGHT: f32 = 244.;
const MENU_MIN_WIDTH: f32 = 112.;
#[derive(Clone)]
struct Form {
    kind: &'static str,
    row: usize,
    session: Option<(u64, u64)>,
    field: Entity<InputState>,
    busy: bool,
    advanced: bool,
    inline: bool,
    hardware: bool,
    en: bool,
}
pub(super) fn editor_controls(
    e: &Editor,
    kind: &'static str,
    row: usize,
    busy: bool,
    en: bool,
    cx: &mut Cx<'_>,
) -> Div {
    Form {
        kind,
        row,
        session: None,
        field: e.values[0].1.clone(),
        busy,
        hardware: false,
        advanced: true,
        inline: false,
        en,
    }
    .render(&e.opts, None, cx)
}
pub(super) fn session_controls(s: &Session, f: &Fields, en: bool, cx: &mut Cx<'_>) -> Div {
    session_form(s, f, en, false, cx)
}
pub(super) fn session_form(
    s: &Session,
    f: &Fields,
    en: bool,
    inline: bool,
    cx: &mut Cx<'_>,
) -> Div {
    Form {
        inline,
        kind: s.kind,
        row: s.target,
        session: Some((s.id, s.epoch)),
        field: f.config.clone(),
        busy: !s.online
            || (!inline && s.config_epoch != s.epoch)
            || f.tools.serial_pending.is_some()
            || f.tools.uart_lines.pending.is_some(),
        hardware: s.hardware && s.kind == "uart",
        advanced: f.tools.advanced || (s.hardware && s.kind == "uart"),
        en,
    }
    .render(&s.staged, None, cx)
}
// Input::h sets the multiline editor height only. Style the actual
// single-line frame, without changing the theme's text metrics.
pub(super) fn parameter_input(state: &Entity<InputState>) -> Input {
    crate::ui::regular_input(state).w_full()
}
pub(super) fn terminal_input(state: &Entity<InputState>) -> Input {
    Styled::h(
        crate::ui::input_surface(Input::new(state).small()),
        px(control::TERMINAL),
    )
    .w_full()
}

// Wrap pairs independently: a wide card never produces a third column,
// and a lone field (or a narrow window) gets the entire row.
pub(super) fn field(label: &str, control: impl IntoElement) -> Div {
    col()
        .flex_1()
        .min_w(px(FIELD_MIN_WIDTH))
        .max_w_full()
        .gap(px(space::INSET))
        .child(div().text_sm().child(label.to_owned()))
        .child(control)
}
pub(super) fn row() -> Div {
    div()
        .flex()
        .flex_wrap()
        .w_full()
        .gap(px(space::FORM_GAP))
        .items_start()
}

pub(super) fn hardware_controls(e: &Editor, en: bool, grid: Grid, cx: &mut Cx<'_>) -> Div {
    Form {
        kind: "uart",
        row: 0,
        session: None,
        field: e.values[0].1.clone(),
        busy: false,
        advanced: true,
        inline: false,
        hardware: true,
        en,
    }
    .render(&e.opts, Some(grid), cx)
}
fn ordered_options(p: &Profile, kind: &str, index: usize, advanced: bool) -> Vec<OptionKey> {
    use OptionKey::*;
    let mut keys = p.options(kind, index).to_vec();
    keys.retain(|key| advanced || matches!(key, Bits | Parity | Stop | Flow));
    keys.sort_by_key(|key| match key {
        Bits => 0,
        Stop => 1,
        Parity => 2,
        Flow => 3,
        RxFraming | Retry | Auth => 4,
        Dtr | Rts | Tls | Keepalive => 5,
    });
    keys
}

thread_local! {
    static INLINE_PROBE: std::cell::RefCell<Option<Vec<[NativeBox; 2]>>> =
        const { std::cell::RefCell::new(None) };
}

fn observe_inline_row(row: Div) -> Div {
    if !INLINE_PROBE.with(|probe| probe.borrow().is_some()) {
        return row;
    }
    row.on_children_prepainted(|bounds, _, _| {
        if let [left, right] = bounds.as_slice() {
            INLINE_PROBE.with(|probe| {
                if let Some(rows) = probe.borrow_mut().as_mut() {
                    rows.push([*left, *right]);
                }
            });
        }
    })
}

pub(super) fn smoke_inline_columns(window: &mut Window, cx: &mut App) {
    INLINE_PROBE.with(|probe| *probe.borrow_mut() = Some(Vec::new()));
    window.refresh();
    window.draw(cx).clear(cx);
    let mut rows = INLINE_PROBE.with(|probe| probe.borrow_mut().take().unwrap());
    rows.sort_by(|a, b| a[0].top().partial_cmp(&b[0].top()).unwrap());
    assert_eq!(rows.len(), 3);
    for [left, right] in &rows {
        assert!((f32::from(left.top() - right.top())).abs() <= 1.);
        assert!((f32::from(left.size.width - right.size.width)).abs() <= 1.);
        assert!(left.right() < right.left());
        assert!(left.size.width >= px(64.));
        assert!((f32::from(left.left() - rows[0][0].left())).abs() <= 1.);
        assert!((f32::from(right.left() - rows[0][1].left())).abs() <= 1.);
    }
    for pair in rows.windows(2) {
        let gap = pair[1][0].top() - pair[0][0].bottom();
        assert!((f32::from(gap) - space::SM).abs() <= 1.);
    }
}

impl Form {
    fn apply(
        &self,
        key: Option<OptionKey>,
        index: usize,
        app: &mut JanusApp,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let ui = &mut app.devices_ui;
        let (k, row) = (self.kind, self.row);
        if self.busy
            || app.searching
            || app.route.key() != k
            || ui.active_tab(k) != self.session.map(|(id, _)| id)
        {
            return;
        }
        let p = if let Some((id, epoch)) = self.session {
            let Some(s) = ui.mock.sessions.get_mut(&id) else {
                return;
            };
            if (if self.inline {
                s.panel.is_some()
                    || !ui
                        .fields
                        .get(&id)
                        .is_some_and(|f| f.sidebar.visible_width(ui.workspace_width).is_some())
            } else {
                s.panel != Some(Panel::Config) || s.config_epoch != epoch
            }) || s.epoch != epoch
                || !s.online
                || s.kind != k
                || s.target != row
            {
                return;
            }
            s.discard = false;
            s.config_error = "";
            &mut s.staged
        } else {
            if ui
                .mock
                .land
                .get(k)
                .is_none_or(|l| l.selected != row || l.pending.is_some())
            {
                return;
            }
            let Some(e) = ui.editors.get_mut(&(k, row)) else {
                return;
            };
            if e.values[0].1 != self.field {
                return;
            }
            &mut e.opts
        };
        if let Some(key) = key {
            if p.options(k, row).contains(&key) {
                p.select(key, index)
            }
        } else if matches!((k, row), ("uart", _) | ("ble", 3))
            && let Some(baud) = BAUD_RATES.get(index)
        {
            self.field
                .update(cx, |field, cx| field.set_value(baud.to_string(), w, cx));
        }
        cx.notify();
    }
    fn render(&self, p: &Profile, grid: Option<Grid>, cx: &mut Cx<'_>) -> Div {
        use OptionKey::*;
        let mut bar = col().gap(px(if self.inline {
            space::SM
        } else {
            space::FORM_GAP
        }));
        let mut fields = Vec::new();
        let mut checks = Vec::new();
        let en = self.en;
        let tr = |zh, eng| if en { eng } else { zh };
        let frame_field = |field: Div| {
            if self.inline {
                // Inline UART has two equal tracks even at the splitter's
                // minimum width; the landing form keeps its own wider minimum.
                field.min_w_0().gap(px(space::XS))
            } else {
                field
            }
        };
        if matches!((self.kind, self.row), ("uart", _) | ("ble", 3)) {
            let baud = self.field.read(cx).value().parse::<u32>().ok();
            let current = BAUD_RATES.iter().position(|&n| Some(n) == baud);
            let label = tr("波特率", "Baud rate");
            fields.push(frame_field(field(
                label,
                parameter_input(&self.field)
                    .aria_label(label)
                    .disabled(self.busy),
            )));
            let presets = tr("常用波特率", "Baud presets");
            fields.push(frame_field(field(
                presets,
                self.menu(
                    None,
                    presets,
                    BAUD_RATES.iter().map(u32::to_string).collect(),
                    current,
                    cx,
                ),
            )));
        }
        for key in ordered_options(p, self.kind, self.row, self.advanced) {
            if self.hardware && matches!(key, Dtr | Rts) {
                continue;
            }
            let (label, values, current): (&str, &[&str], usize) = match key {
                Bits => (
                    tr("数据位", "Bits"),
                    &["5", "6", "7", "8"],
                    p.bits.saturating_sub(5) as usize,
                ),
                Parity => (
                    tr("校验", "Parity"),
                    if en {
                        &["None", "Even", "Odd"]
                    } else {
                        &["无", "偶", "奇"]
                    },
                    p.parity,
                ),
                Stop => (
                    tr("停止位", "Stop"),
                    if p.bits == 5 && !self.hardware {
                        &["1", "2", "1.5"]
                    } else {
                        &["1", "2"]
                    },
                    p.stop,
                ),
                Flow => (
                    tr("流控", "Flow"),
                    if en {
                        &["None", "RTS/CTS", "XON/XOFF"]
                    } else {
                        &["无", "RTS/CTS", "XON/XOFF"]
                    },
                    p.flow,
                ),
                RxFraming => (
                    tr("接收分帧", "RX framing"),
                    if en {
                        &["Raw blocks", "Lines · LF"]
                    } else {
                        &["原始块", "按行 · LF"]
                    },
                    p.line_rx as usize,
                ),
                Retry => (
                    tr("重连", "Reconnect"),
                    if en {
                        &["Manual", "Confirm first"]
                    } else {
                        &["手动", "需确认"]
                    },
                    p.retry as usize,
                ),
                Auth => (
                    tr("身份", "Identity"),
                    if en {
                        &["Anonymous", "System credential"]
                    } else {
                        &["匿名", "系统凭据"]
                    },
                    p.auth as usize,
                ),
                Dtr => ("DTR", &[], p.dtr as usize),
                Rts => ("RTS", &[], p.rts as usize),
                Keepalive => (tr("保活", "Keepalive"), &[], p.keepalive as usize),
                Tls => ("TLS", &[], p.tls as usize),
            };
            if values.is_empty() {
                let form = self.clone();
                checks.push(
                    Checkbox::new(format!("profile-{:?}-{key:?}", self.field.entity_id()))
                        .with_size(gpui_kit::component::Size::Large)
                        .min_h(px(crate::ui::design::control::FORM))
                        .items_center()
                        .label(label)
                        .checked(current == 1)
                        .disabled(self.busy || (key == Rts && p.flow == 1))
                        .on_change(crate::JanusApp::window_listener(
                            cx,
                            move |app, checked: &bool, w, cx| {
                                form.apply(Some(key), *checked as usize, app, w, cx)
                            },
                        )),
                );
            } else {
                fields.push(frame_field(field(
                    label,
                    self.menu(
                        Some(key),
                        label,
                        values.iter().map(|v| v.to_string()).collect(),
                        Some(current),
                        cx,
                    ),
                )));
            }
        }
        let serial = matches!((self.kind, self.row), ("uart", _) | ("ble", 3));
        if serial {
            // Three fluid columns at desktop widths; wrap at the field minimum.
            // Put the two modem lines beside framing, not on a fourth row.
            if !checks.is_empty() {
                fields.push(
                    line()
                        .min_w(px(FIELD_MIN_WIDTH))
                        .flex_1()
                        .gap(px(space::FORM_GAP))
                        .min_h(px(control::FORM))
                        .children(checks),
                );
            }
            let per_row = if self.inline {
                2
            } else {
                grid.map_or(3, |g| {
                    if g.fits(&[(4, FIELD_MIN_WIDTH); 3]) {
                        3
                    } else if g.fits(&[(6, FIELD_MIN_WIDTH); 2]) {
                        2
                    } else {
                        1
                    }
                })
            };
            let mut items = fields.into_iter();
            while let Some(first) = items.next() {
                let row = row()
                    .gap(px(grid.map_or(space::FORM_GAP, Grid::gutter)))
                    .items_end()
                    .child(first)
                    .children(items.by_ref().take(per_row - 1));
                bar = bar.child(if self.inline {
                    observe_inline_row(row)
                } else {
                    row
                });
            }
        } else {
            let mut items = fields.into_iter();
            while let Some(first) = items.next() {
                bar = bar.child(row().child(first).children(items.next()));
            }
            if !checks.is_empty() {
                bar = bar.child(
                    line()
                        .gap(px(space::LG + space::XXS))
                        .min_h(px(control::FORM))
                        .children(checks),
                );
            }
        }
        bar
    }
    fn menu(
        &self,
        key: Option<OptionKey>,
        label: &str,
        values: Vec<String>,
        current: Option<usize>,
        cx: &mut Cx<'_>,
    ) -> AnyElement {
        let form = self.clone();
        ParameterSelect {
            fill: crate::theme::glass::input_fill(),
            id: format!("profile-{:?}-{key:?}", self.field.entity_id()),
            session: self
                .session
                .map(|(id, epoch)| (id, epoch, (!self.inline).then_some(Panel::Config))),
            presentation: SelectPresentation::Form,
            placeholder: None,
            busy: self.busy,
            confirm: Box::new(move |i, app, w, cx| form.apply(key, i, app, w, cx)),
            label: label.to_owned(),
            values,
            current,
            view: cx.entity().downgrade(),
        }
        .into_any_element()
    }
}

pub(super) enum SelectPresentation {
    Form,
    Compact { width: f32, height: f32 },
    SidebarEnding { width: f32, tokens: Tokens },
}

/// Typed, single-value actions only. Never route a command, a subscription
/// transaction, or an action from an obsolete session through a Select event.
#[allow(clippy::too_many_arguments)]
pub(super) fn session_select(
    s: &Session,
    panel: Option<Panel>,
    key: &str,
    label: &str,
    value: String,
    options: Vec<(String, Action)>,
    blocked: bool,
    presentation: SelectPresentation,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let (id, epoch, kind) = (s.id, s.epoch, s.kind);
    let (values, actions): (Vec<_>, Vec<_>) = options.into_iter().unzip();
    let element_id = if matches!(key, "ending" | "format") {
        format!("terminal-{id}-{key}")
    } else {
        format!("terminal-{id}-{key}-{}", panel.is_some())
    };
    ParameterSelect {
        fill: crate::theme::glass::input_fill(),
        id: element_id,
        session: Some((id, epoch, panel)),
        presentation,
        placeholder: Some(value.clone()),
        busy: blocked
            || s.panel != panel
            || (panel == Some(Panel::Config) && s.config_epoch != epoch),
        label: label.to_owned(),
        current: values.iter().position(|v| v == &value),
        values,
        view: cx.entity().downgrade(),
        confirm: Box::new(move |index, app, w, cx| {
            let ui = &mut app.devices_ui;
            if ui.active_tab(kind) != Some(id) {
                return;
            }
            let Some(s) = ui.mock.sessions.get_mut(&id) else {
                return;
            };
            let Some(&action) = actions.get(index) else {
                return;
            };
            if !can_choose(s, epoch, panel, action) {
                return;
            }
            if panel == Some(Panel::Config) && s.discard {
                s.discard = false;
                s.config_error = "";
            }
            ui.action(id, epoch, action, w, cx);
            cx.notify();
        }),
    }
    .into_any_element()
}

fn can_choose(s: &Session, epoch: u64, panel: Option<Panel>, action: Action) -> bool {
    if s.epoch != epoch || s.panel != panel {
        return false;
    }
    match (panel, action) {
        (Some(Panel::Config), _) => {
            s.online
                && s.native_ble()
                && s.config_epoch == epoch
                && can_stage(action, s.route, s.notify)
        }
        (None, Action::Format(_) | Action::Display(_)) => true,
        (None, Action::Eol(i)) => i < 4 && !s.send_hex,
        (None, Action::Peer(i)) => s.peer_connected(i) && i != s.route,
        (None | Some(Panel::Gatt), Action::Instance(i)) => {
            s.native_ble() && s.online && matches!(i, 1 | 2) && i != s.route
        }
        (None | Some(Panel::Gatt), Action::SetWrite(_)) => {
            s.native_ble() && s.online && matches!(s.route, 1 | 2)
        }
        (None | Some(Panel::Gatt), Action::SetRx(_)) => s.native_ble() && s.online && !s.notify,
        (None | Some(Panel::Subscriptions), Action::RequestQos(q))
        | (None, Action::PublishQos(q)) => !s.hardware && s.kind == "mqtt" && s.online && q <= 2,
        _ => false,
    }
}

fn can_stage(action: Action, route: usize, notify: bool) -> bool {
    match action {
        Action::StageCommand(_) => matches!(route, 1 | 2),
        Action::StageIndicate(_) => !notify,
        _ => false,
    }
}
type Confirm = Box<dyn Fn(usize, &mut JanusApp, &mut Window, &mut Cx<'_>)>;
#[derive(IntoElement)]
struct ParameterSelect {
    fill: Option<gpui_kit::Rgba>,
    id: String,
    presentation: SelectPresentation,
    placeholder: Option<String>,
    session: Option<(u64, u64, Option<Panel>)>,
    busy: bool,
    confirm: Confirm,
    label: String,
    values: Vec<String>,
    current: Option<usize>,
    view: WeakEntity<JanusApp>,
}

impl RenderOnce for ParameterSelect {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            fill,
            id,
            presentation,
            placeholder,
            session,
            busy,
            confirm,
            values,
            label,
            current,
            view,
        } = self;
        let placeholder = placeholder.unwrap_or_default();
        let selected = current.and_then(|i| values.get(i)).cloned();
        // Rebuild only when the delegate changes (locale, epoch or 5-bit stop options).
        // Do not treat a keyboard cursor or filtered row index as a committed value.
        let cache = format!("{id}-{:?}-{busy}-{:?}", session, values);
        let state = window.use_keyed_state(cache, cx, |window, cx| {
            let delegate = SearchableVec::new(values.clone());
            let state = cx.new(|cx| {
                SelectState::new(delegate, current.map(IndexPath::new), window, cx)
                    .searchable(values.len() > 8)
            });
            cx.subscribe_in(
                &state,
                window,
                move |_, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event
                        && let Some(index) = values.iter().position(|v| v == value)
                    {
                        let _ = view.update(cx, |app, cx| {
                            app.with_session_window(window, cx, |app, window, cx| {
                                confirm(index, app, window, cx)
                            });
                        });
                    }
                },
            )
            .detach();
            state
        });
        let state = state.read(cx).clone();
        if state.read(cx).selected_value() != selected.as_ref() {
            state.update(cx, |s, cx| {
                s.set_selected_index(current.map(IndexPath::new), window, cx)
            });
        }
        let mut wrapper = div().flex_none();
        let mut select = crate::ui::select_surface(Select::new(&state), fill)
            .id(id.clone())
            .w_full()
            .disabled(busy)
            .accessibility_label(label.clone())
            .placeholder(placeholder)
            .search_placeholder("")
            .empty(|_, _| div())
            .menu_max_h(px(MENU_MAX_HEIGHT));
        let compact = !matches!(presentation, SelectPresentation::Form);
        match presentation {
            SelectPresentation::Compact { width, height } => {
                wrapper = wrapper.w(px(width)).h(px(height));
                select = select
                    .h(px(height))
                    .menu_width(px(width.max(MENU_MIN_WIDTH)));
                if height < control::FORM {
                    select = select.small();
                }
            }
            SelectPresentation::Form => {
                wrapper = wrapper.w_full().h(px(control::FORM));
                select = select.h(px(control::FORM));
            }
            SelectPresentation::SidebarEnding { width, tokens } => {
                let font_color = if busy { tokens.ink_muted } else { tokens.ink };
                let corner = crate::ui::design::corner::SM;
                // Keep the real Select and its focused/open outline; only the
                // resting trigger appearance matches the ghost action cells.
                select = select
                    .h(px(control::TERMINAL))
                    .menu_width(px(width.max(MENU_MIN_WIDTH)))
                    .bg(gpui_kit::transparent_black())
                    .border_color(gpui_kit::transparent_black())
                    .rounded(corner)
                    .text_xs()
                    .pl(px(
                        space::SM + control::INLINE_ICON + space::XS - space::HAIRLINE
                    ))
                    .pr(px(space::SM - space::HAIRLINE));
                let prefix = div()
                    .absolute()
                    .left(px(space::SM))
                    .top_0()
                    .bottom_0()
                    .w(px(control::INLINE_ICON))
                    .flex()
                    .items_center()
                    .child(
                        Icon::new(IconId::WrapText)
                            .size(px(control::INLINE_ICON))
                            .text_color(rgb(font_color)),
                    );
                let cell = div()
                    .relative()
                    .w_full()
                    .h(px(control::TERMINAL))
                    .rounded(corner)
                    .when(!busy, |el| {
                        el.hover(|style| style.bg(tokens.shell_item_hover()))
                    })
                    .child(select)
                    .child(prefix);
                session_sidebar::record_eol_focus(|| {
                    gpui_kit::Focusable::focus_handle(state.read(cx), cx)
                });
                wrapper = session_sidebar::observe_eol_prefix(cell, 1);
                return wrapper
                    .id(format!("{id}-wrapper"))
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                    })
                    .into_any_element();
            }
        }
        let wrapper = wrapper.child(select);
        if compact || busy {
            return wrapper
                .id(format!("{id}-wrapper"))
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                })
                .into_any_element();
        }
        wrapper.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_select_guards_the_original_surface_and_dependencies() {
        let mut s = Session::new(1, "ble", 0);
        assert!(can_choose(&s, 1, None, Action::Instance(1)));
        assert!(!can_choose(&s, 1, None, Action::SetWrite(true)));
        assert!(!can_choose(&s, 1, None, Action::Instance(3)));
        s.route = 1;
        s.panel = Some(Panel::Gatt);
        assert!(!can_choose(&s, 1, None, Action::Instance(2)));
        assert!(can_choose(&s, 1, s.panel, Action::SetWrite(true)));
        assert!(!can_choose(&s, 2, s.panel, Action::SetWrite(true)));
        s.notify = true;
        assert!(!can_choose(&s, 1, s.panel, Action::SetRx(true)));
        assert!(!can_choose(&s, 1, s.panel, Action::Notify));
        s.panel = Some(Panel::Config);
        assert!(can_choose(&s, 1, s.panel, Action::StageCommand(true)));
        assert!(!can_choose(&s, 1, s.panel, Action::SetWrite(true)));
        s.config_epoch = 0;
        assert!(!can_choose(&s, 1, s.panel, Action::StageCommand(true)));
    }

    #[test]
    fn choices_do_not_send_subscribe_or_retarget_disconnected_peers() {
        let mut s = Session::new(2, "mqtt", 0);
        assert!(can_choose(&s, 1, None, Action::PublishQos(2)));
        assert!(!can_choose(&s, 1, None, Action::PublishQos(3)));
        assert!(!can_choose(&s, 1, None, Action::Send));
        assert!(can_choose(&s, 1, None, Action::Eol(3)));
        s.send_hex = true;
        assert!(!can_choose(&s, 1, None, Action::Eol(1)));
        assert!(can_choose(&s, 1, None, Action::Format(false)));
        s.panel = Some(Panel::Subscriptions);
        assert!(can_choose(&s, 1, s.panel, Action::RequestQos(1)));
        assert!(!can_choose(&s, 1, s.panel, Action::PublishQos(1)));
        assert!(!can_choose(&s, 1, s.panel, Action::Subscribe));
        let mut tcp = Session::new(3, "tcp", 1);
        assert!(can_choose(&tcp, 1, None, Action::Peer(1)));
        tcp.select_peer(1);
        tcp.close_selected_peer();
        assert!(!can_choose(&tcp, 1, None, Action::Peer(1)));
        assert!(can_choose(&tcp, 1, None, Action::Peer(2)));
    }

    #[test]
    fn ble_select_can_stage_only_allowed_draft_values() {
        for on in [false, true] {
            assert!(can_stage(Action::StageCommand(on), 1, false));
            assert!(can_stage(Action::StageCommand(on), 2, true));
            assert!(!can_stage(Action::StageCommand(on), 0, false));
            assert!(can_stage(Action::StageIndicate(on), 1, false));
            assert!(!can_stage(Action::StageIndicate(on), 1, true));
            assert!(!can_stage(Action::SetWrite(on), 1, false));
            assert!(!can_stage(Action::SetRx(on), 1, false));
        }
    }
    #[test]
    fn pairs_frame_fields_and_keeps_all_advanced_choices() {
        use OptionKey::*;
        for (kind, index) in [
            ("uart", 0),
            ("ble", 3),
            ("ble", 0),
            ("tcp", 0),
            ("tcp", 1),
            ("mqtt", 0),
        ] {
            let profile = Profile::sample(kind, index);
            let basic = ordered_options(&profile, kind, index, false);
            if matches!((kind, index), ("uart", _) | ("ble", 3)) {
                assert_eq!(basic, [Bits, Stop, Parity, Flow]);
            } else {
                assert!(basic.is_empty());
            }
            let all = ordered_options(&profile, kind, index, true);
            let supported = profile.options(kind, index);
            assert_eq!(all.len(), supported.len());
            assert!(supported.iter().all(|key| all.contains(key)));
            assert!(all.starts_with(&basic));
        }
    }
}
