use super::*;
use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Role};

const MIN_WIDTH: f32 = 192.;
const DEFAULT_WIDTH: f32 = 240.;
const MAX_WIDTH: f32 = 384.;
const KEEP_TERMINAL: f32 = 240.;
const COLLAPSE_SLOP: f32 = space::XL;
const DIVIDER: f32 = space::SM;

pub(super) fn supported(kind: &str) -> bool {
    matches!(kind, "uart" | "ble" | "tcp" | "rtt" | "udp")
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    pointer: f32,
    start: f32,
    next: f32,
    from_open: bool,
}

#[derive(Debug)]
pub(super) struct Sidebar {
    open: bool,
    width: f32,
    drag: Option<Drag>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::initial(false)
    }
}

impl Sidebar {
    pub(super) fn initial(open: bool) -> Self {
        Self {
            open,
            width: DEFAULT_WIDTH,
            drag: None,
        }
    }

    fn max_width(workspace: f32) -> f32 {
        (workspace - KEEP_TERMINAL - DIVIDER - 2. * space::SM).min(MAX_WIDTH)
    }
    fn fits(workspace: f32) -> bool {
        Self::max_width(workspace) >= MIN_WIDTH
    }
    pub(super) fn visible_width(&self, workspace: f32) -> Option<f32> {
        (self.open && Self::fits(workspace))
            .then(|| self.width.clamp(MIN_WIDTH, Self::max_width(workspace)))
    }
    fn begin(&mut self, pointer: f32, workspace: f32) {
        if Self::fits(workspace) {
            let visible = self.visible_width(workspace);
            let start = visible.unwrap_or_default();
            self.drag = Some(Drag {
                pointer,
                start,
                next: start,
                from_open: visible.is_some(),
            });
        }
    }
    fn preview(&mut self, pointer: f32, workspace: f32) {
        if let Some(drag) = self.drag.as_mut() {
            drag.next = drag.start + pointer - drag.pointer;
            if drag.from_open && Self::fits(workspace) {
                self.width = drag.next.clamp(MIN_WIDTH, Self::max_width(workspace));
            }
        }
    }
    fn finish(&mut self, pointer: f32, workspace: f32) {
        self.preview(pointer, workspace);
        if let Some(drag) = self.drag.take() {
            if drag.from_open && drag.next <= MIN_WIDTH - COLLAPSE_SLOP {
                self.open = false;
                self.width = drag.start;
            } else if !drag.from_open && Self::fits(workspace) && drag.next >= COLLAPSE_SLOP {
                self.open = true;
                if drag.next >= MIN_WIDTH {
                    self.width = drag.next.min(Self::max_width(workspace));
                }
            }
        }
    }
    fn nudge(&mut self, wider: bool, workspace: f32) {
        if !Self::fits(workspace) {
            return;
        }
        match (self.visible_width(workspace), wider) {
            (None, true) => self.open = true,
            (Some(w), false) if w <= MIN_WIDTH => self.open = false,
            (Some(w), _) => {
                let change = if wider { space::XL } else { -space::XL };
                self.width = (w + change).clamp(MIN_WIDTH, Self::max_width(workspace));
            }
            _ => {}
        }
    }
}

fn active_panel<'a>(
    app: &'a mut JanusApp,
    kind: &str,
    id: u64,
    epoch: u64,
) -> Option<&'a mut Sidebar> {
    let ui = &mut app.devices_ui;
    if app.route.key() != kind
        || app.searching
        || ui.active_terminal_id(kind) != Some(id)
        || !ui
            .mock
            .sessions
            .get(&id)
            .is_some_and(|s| s.epoch == epoch && s.panel.is_none())
    {
        return None;
    }
    Some(&mut ui.fields.get_mut(&id)?.sidebar)
}

pub(super) fn parameters(s: &Session, f: &Fields, en: bool) -> Vec<(&'static str, String)> {
    let l = |zh, english| if en { english } else { zh };
    match s.kind {
        "uart" if f.applied_serial.is_none() && !s.hardware => vec![
            (l("串口", "Serial port"), s.name().to_owned()),
            (l("波特率", "Baud rate"), s.profile.baud.clone()),
            (l("串口参数", "Frame"), s.profile.frame_shorthand()),
        ],
        "ble" => {
            let mut rows = vec![(l("设备", "Device"), s.name().to_owned())];
            if let Some(mac) = s.network.as_ref().and_then(|link| link.sidebar_address()) {
                rows.push((l("地址", "Address"), mac.to_owned()));
            }
            if s.native_ble() {
                if let Some(route) = s.network.as_ref().and_then(|link| link.ble_route.as_ref()) {
                    rows.push(("GATT", route.clone()));
                }
            } else {
                rows.push((l("串口参数", "Frame"), s.profile.frame_shorthand()));
            }
            rows
        }
        "tcp" => {
            let mut rows = session_params::rows(s, f.applied_serial.as_ref(), en);
            if !s.network.as_ref().is_some_and(|link| link.rfc2217) {
                rows.push((l("超时 (s)", "Timeout (s)"), s.profile.seconds.clone()));
            }
            rows
        }
        _ => session_params::rows(s, f.applied_serial.as_ref(), en),
    }
}

fn caption(label: &str, t: &Tokens) -> Div {
    text(label, t.ink)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_sm()
}

#[derive(Clone, Copy)]
pub(super) struct ActionGrid {
    grid: Grid,
    per_row: usize,
}
impl ActionGrid {
    pub(super) fn new(panel_width: f32, en: bool) -> Self {
        let grid = Grid::new(
            panel_width - 2. * (space::MD + space::HAIRLINE),
            Columns::Twelve,
        );
        let min = if en { 105. } else { 88. };
        let per_row = if grid.fits(&[(6, min), (6, min)]) {
            2
        } else {
            1
        };
        Self { grid, per_row }
    }
    pub(super) fn item_width(self) -> f32 {
        self.grid.span(12 / self.per_row)
    }

    pub(super) fn render(self, items: impl IntoIterator<Item = AnyElement>) -> Div {
        let item_width = self.item_width();
        let mut grid = col().gap(px(space::XS)).w_full().min_w_0();
        let mut items = items.into_iter().peekable();
        while items.peek().is_some() {
            grid = grid.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(self.grid.gutter()))
                    .children(
                        items
                            .by_ref()
                            .take(self.per_row)
                            .map(|item| div().w(px(item_width)).min_w_0().child(item)),
                    ),
            );
        }
        grid
    }
}

pub(super) struct Sections {
    pub(super) groups: terminal_toolbar::SidebarGroups,
    pub(super) routes: Option<Div>,
    pub(super) send_tools: Vec<AnyElement>,
    pub(super) send_details: Vec<Div>,
    pub(super) protocol: Option<Div>,
    pub(super) tx: Option<AnyElement>,
    pub(super) grid: ActionGrid,
    pub(super) width: f32,
}
pub(super) struct PanelSpec<'a> {
    pub(super) session: &'a Session,
    pub(super) fields: &'a Fields,
    pub(super) tokens: &'a Tokens,
    pub(super) glass: &'a crate::theme::glass::Glass,
    pub(super) en: bool,
    pub(super) workspace: f32,
}

fn render_panel(
    sections: Sections,
    spec: &PanelSpec<'_>,
    cx: &mut Cx<'_>,
) -> impl IntoElement + use<> {
    let PanelSpec {
        session: s,
        fields: f,
        tokens: t,
        en,
        ..
    } = *spec;
    let label = |zh, english| if en { english } else { zh };
    let section = || col().min_w_0().gap(px(space::SM)).flex_shrink_0();
    let params = section()
        .child(caption(label("连接参数", "Connection parameters"), t))
        .child(session_params::sidebar(s, f, t, en, cx))
        .children(sections.tx)
        .child(sections.groups.connection);
    let receive = section()
        .border_t_1()
        .border_color(rgb(t.line))
        .pt(px(space::SM))
        .child(caption(label("接收设置", "Receive settings"), t))
        .child(sections.groups.receive)
        .children(sections.routes);
    let send = section()
        .border_t_1()
        .border_color(rgb(t.line))
        .pt(px(space::SM))
        .child(caption(label("发送设置", "Send settings"), t))
        .child(sections.grid.render(sections.send_tools))
        .children(sections.send_details);
    div()
        .id(("device-sidebar", s.id))
        .w(px(sections.width))
        .h_full()
        .flex_shrink_0()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(space::MD))
        .rounded(crate::ui::design::corner::LG)
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .when(spec.glass.translucent(), |el| {
            spec.glass.decorate(
                el,
                *t,
                crate::theme::glass::Layer::Panel,
                crate::ui::design::corner::LG,
            )
        })
        .child(
            col()
                .min_w_0()
                .min_h_full()
                .gap(px(space::MD))
                .child(params)
                .child(receive)
                .when(
                    !s.screen_visible()
                        && !s.network.as_ref().is_some_and(|link| link.ble_read_only),
                    |el| el.child(send),
                )
                .child(div().flex_1())
                .children(sections.protocol.map(|form| {
                    section()
                        .border_t_1()
                        .border_color(rgb(t.line))
                        .pt(px(space::SM))
                        .child(form)
                })),
        )
}

pub(super) fn layout(
    terminal: AnyElement,
    sections: Option<Sections>,
    spec: PanelSpec<'_>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let (kind, id, epoch) = (
        spec.session.workspace_kind(),
        spec.session.id,
        spec.session.epoch,
    );
    let t = spec.tokens;
    let expanded = sections.is_some();
    let sidebar = sections.map(|sections| render_panel(sections, &spec, cx));
    let fits = Sidebar::fits(spec.workspace);
    let label = match (expanded, spec.en) {
        (true, true) => "Resize device sidebar",
        (false, true) => "Drag to open device sidebar",
        (true, false) => "调整设备侧栏宽度",
        (false, false) => "拖动展开设备侧栏",
    };
    let hover = t.shell_item_hover();
    let divider = div()
        .id(("device-sidebar-sash", id))
        .w(px(DIVIDER))
        .flex_shrink_0()
        .tab_index(0)
        .tab_stop(fits)
        .role(Role::Splitter)
        .aria_label(label)
        .when(expanded, |e| e.relative().h_full())
        .when(!expanded, |e| {
            e.absolute()
                .left_0()
                .top(px(space::SM))
                .bottom(px(space::SM))
        })
        .when(fits, |e| e.cursor_col_resize().hover(move |d| d.bg(hover)))
        .on_key_down(JanusApp::window_listener(
            cx,
            move |app, e: &KeyDownEvent, _, cx| {
                let key = e.keystroke.key.as_str();
                if !matches!(key, "left" | "right") {
                    return;
                }
                let available = app.devices_ui.workspace_width;
                if let Some(sidebar) = active_panel(app, kind, id, epoch) {
                    sidebar.nudge(key == "right", available);
                    cx.stop_propagation();
                    cx.notify();
                }
            },
        ))
        .child(
            div()
                .absolute()
                .left(px(space::XXS))
                .top_0()
                .bottom_0()
                .w(px(space::HAIRLINE))
                .bg(rgb(t.line)),
        )
        .on_mouse_down(
            MouseButton::Left,
            JanusApp::window_listener(cx, move |app, e: &MouseDownEvent, _, cx| {
                let available = app.devices_ui.workspace_width;
                if let Some(sidebar) = active_panel(app, kind, id, epoch) {
                    sidebar.begin(e.position.x.into(), available);
                    cx.stop_propagation();
                    cx.notify();
                }
            }),
        );
    let up = JanusApp::window_listener(cx, move |app, e: &MouseUpEvent, _, cx| {
        let available = app.devices_ui.workspace_width;
        if let Some(sidebar) = active_panel(app, kind, id, epoch)
            && sidebar.drag.is_some()
        {
            sidebar.finish(e.position.x.into(), available);
            cx.notify();
        }
    });
    // Unlike labels or tabs, the drag surface stays alive until release, even
    // below minimum width. This avoids losing the final event while collapsing.
    observe_layout(div(), expanded)
        .id(("device-sidebar-layout", id))
        .relative()
        .size_full()
        .flex()
        .min_w_0()
        .p(px(space::SM))
        .on_mouse_move(JanusApp::window_listener(
            cx,
            move |app, e: &MouseMoveEvent, _, cx| {
                let available = app.devices_ui.workspace_width;
                if let Some(sidebar) = active_panel(app, kind, id, epoch)
                    && sidebar.drag.is_some()
                {
                    if e.pressed_button == Some(MouseButton::Left) {
                        sidebar.preview(e.position.x.into(), available);
                    } else {
                        sidebar.finish(e.position.x.into(), available);
                    }
                    cx.notify();
                }
            },
        ))
        .on_mouse_up(MouseButton::Left, up)
        .on_mouse_up_out(
            MouseButton::Left,
            JanusApp::window_listener(cx, move |app, e: &MouseUpEvent, _, cx| {
                let available = app.devices_ui.workspace_width;
                if let Some(sidebar) = active_panel(app, kind, id, epoch)
                    && sidebar.drag.is_some()
                {
                    sidebar.finish(e.position.x.into(), available);
                    cx.notify();
                }
            }),
        )
        .children(sidebar)
        .child(divider)
        .child(terminal)
        .into_any_element()
}

#[derive(Clone, Copy, Default)]
struct Probe {
    sash: Option<gpui_kit::Point<gpui_kit::Pixels>>,
    side: Option<NativeBox>,
    recv: Option<NativeBox>,
    send: Option<NativeBox>,
    eol_prefix: Option<NativeBox>,
}

thread_local! {
    static PROBE: std::cell::Cell<Option<Probe>> = const { std::cell::Cell::new(None) };
    static EOL_FOCUS: std::cell::RefCell<Option<FocusHandle>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn record_eol_focus(focus: impl FnOnce() -> FocusHandle) {
    if PROBE.get().is_some() {
        EOL_FOCUS.with(|target| *target.borrow_mut() = Some(focus()));
    }
}

fn observe_layout(div: Div, expanded: bool) -> Div {
    if PROBE.get().is_none() {
        return div;
    }
    div.on_children_prepainted(move |bounds, _, _| {
        if let Some(mut probe) = PROBE.get() {
            probe.sash = bounds.get(usize::from(expanded)).map(|b| b.center());
            probe.side = if expanded {
                bounds.first().copied()
            } else {
                None
            };
            PROBE.set(Some(probe));
        }
    })
}
pub(super) fn observe_eol_prefix(element: Div, prefix: usize) -> Div {
    if PROBE.get().is_none() {
        return element;
    }
    element.on_children_prepainted(move |bounds, _, _| {
        if let Some(mut probe) = PROBE.get() {
            probe.eol_prefix = bounds.get(prefix).copied();
            PROBE.set(Some(probe));
        }
    })
}

pub(super) fn observe_terminal(div: Div) -> Div {
    if PROBE.get().is_none() {
        return div;
    }
    div.on_children_prepainted(move |bounds, _, _| {
        if let Some(mut probe) = PROBE.get() {
            probe.recv = bounds.first().copied();
            probe.send = bounds.last().copied();
            PROBE.set(Some(probe));
        }
    })
}

fn draw_probe(window: &mut Window, cx: &mut gpui_kit::App) -> Probe {
    EOL_FOCUS.with(|target| target.borrow_mut().take());
    PROBE.set(Some(Probe::default()));
    window.refresh();
    window.draw(cx).clear(cx);
    PROBE.take().unwrap()
}

impl DeviceWorkspace {
    #[cfg(debug_assertions)]
    pub(crate) fn stage_sidebar_test(&mut self, kind: &str) {
        let id = self.active_tab(kind).expect("active local test session");
        let sidebar = &mut self
            .fields
            .get_mut(&id)
            .expect("local test controls")
            .sidebar;
        sidebar.open = true;
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_stage_next_tcp(
        app: &mut JanusApp,
        id: u64,
        destination: std::net::SocketAddr,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        assert!(destination.ip().is_loopback() && app.is_workspace_fixture(id));
        let ui = &mut app.devices_ui;
        let fields = ui.fields.get(&id).expect("TCP fixture fields");
        let editor = fields.tcp_next.as_ref().expect("inline TCP profile");
        for ((_, input), value) in editor
            .values
            .iter()
            .zip([destination.ip().to_string(), destination.port().to_string()])
        {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let epoch = ui.mock.sessions[&id].epoch;
        app.connect_tcp_sidebar(id, epoch, cx);
    }

    pub(crate) fn smoke_device_sidebar(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        use gpui_kit::{PlatformInput, point};
        let draw = draw_probe;
        let gesture = |window: &mut Window,
                       cx: &mut gpui_kit::App,
                       start: gpui_kit::Point<gpui_kit::Pixels>,
                       end,
                       moving: bool| {
            for event in [
                Some(PlatformInput::MouseMove(MouseMoveEvent {
                    position: start,
                    pressed_button: None,
                    modifiers: Default::default(),
                })),
                Some(PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: start,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                })),
                moving.then(|| {
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: end,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    })
                }),
                Some(PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: end,
                    modifiers: Default::default(),
                    click_count: 1,
                })),
            ]
            .into_iter()
            .flatten()
            {
                window.dispatch_event(event, cx);
            }
        };
        for route in [crate::Route::Uart, crate::Route::Ble, crate::Route::Tcp] {
            let id = app.update(cx, |app, cx| {
                app.goto(route);
                let ui = &mut app.devices_ui;
                assert!(ui.smoke_open_session(route.key(), window, cx));
                let id = ui.active_tab(route.key()).unwrap();
                assert!(!ui.fields[&id].sidebar.open);
                cx.notify();
                id
            });
            let closed = draw(window, cx);
            let left = closed.sash.expect("collapsed sidebar drag divider");
            assert!(closed.side.is_none());
            gesture(window, cx, left, left, false);
            assert!(
                draw(window, cx).side.is_none(),
                "a click alone must not open the sidebar"
            );
            gesture(window, cx, left, point(left.x + px(64.), left.y), true);
            let opened = draw(window, cx);
            assert!(app.read(cx).devices_ui.fields[&id].sidebar.open);
            let side = opened.side.expect("expanded sidebar");
            let recv = opened.recv.expect("receive card");
            let send = opened.send.expect("send card");
            assert!((f32::from(side.top() - recv.top())).abs() <= 1.);
            assert!((f32::from(side.bottom() - send.bottom())).abs() <= 1.);
            if route == crate::Route::Uart {
                // Exercise the actual inline serial controls in Mock mode
                // without opening a COM port or applying parameters.
                for width in [MIN_WIDTH, DEFAULT_WIDTH] {
                    app.update(cx, |app, cx| {
                        app.devices_ui.mock.sessions.get_mut(&id).unwrap().hardware = true;
                        app.devices_ui.fields.get_mut(&id).unwrap().sidebar.width = width;
                        cx.notify();
                    });
                    profile_form::smoke_inline_columns(window, cx);
                }
                let en = app.read(cx).language == Language::English;
                let width = if en {
                    DEFAULT_WIDTH + space::XXL + space::LG
                } else {
                    DEFAULT_WIDTH
                };
                app.update(cx, |app, cx| {
                    app.devices_ui.fields.get_mut(&id).unwrap().sidebar.width = width;
                    cx.notify();
                });
                let themed = draw(window, cx);
                let side = themed.side.expect("expanded send settings");
                let prefix = themed.eol_prefix.expect("line-ending prefix");
                let grid = ActionGrid::new(width, en);
                assert_eq!(grid.per_row, 2);
                let second_column = side.left()
                    + px(space::MD + space::HAIRLINE)
                    + px(grid.item_width() + grid.grid.gutter());
                assert!(
                    (f32::from(prefix.left() - second_column) - space::SM).abs() <= 1.,
                    "line-ending icon must share the neighboring buttons' leading inset, got {}",
                    f32::from(prefix.left() - second_column)
                );
                app.update(cx, |app, cx| {
                    app.devices_ui.mock.sessions.get_mut(&id).unwrap().hardware = false;
                    app.devices_ui.fields.get_mut(&id).unwrap().sidebar.width = DEFAULT_WIDTH;
                    cx.notify();
                });
                eprintln!("JANUS_UART_INLINE_TWO_COLUMNS_OK default and minimum widths");
            }
            let sash = draw(window, cx).sash.expect("device sidebar drag divider");
            let resized = point(sash.x + px(32.), sash.y);
            gesture(window, cx, sash, resized, true);
            let after = draw(window, cx).sash.expect("divider after resize");
            assert!(after.x >= sash.x + px(30.));
            let collapsed = point(after.x - px(150.), after.y);
            gesture(window, cx, after, collapsed, true);
            let closed = draw(window, cx);
            assert!(closed.sash.is_some() && closed.side.is_none());
            assert!(!app.read(cx).devices_ui.fields[&id].sidebar.open);
        }
        eprintln!("JANUS_DEVICE_SIDEBAR_OK UART BLE TCP");
    }

    /// The native Select commits through a deferred event. Its result can
    /// only be asserted in a later application update, not in the driver
    /// callback that dispatched Enter.
    pub(crate) fn smoke_sidebar_ending(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        phase: usize,
    ) {
        if phase == 0 {
            app.update(cx, |app, cx| {
                app.goto(crate::Route::Uart);
                let ui = &mut app.devices_ui;
                let id = ui
                    .active_tab("uart")
                    .expect("existing UART sidebar fixture");
                ui.fields.get_mut(&id).unwrap().sidebar.open = true;
                let s = ui.mock.sessions.get_mut(&id).unwrap();
                s.eol = 1;
                s.send_hex = false;
                cx.notify();
            });
        }
        let id = app.read(cx).devices_ui.active_tab("uart").unwrap();
        if phase != 0 {
            assert_eq!(
                app.read(cx).devices_ui.mock.sessions[&id].eol,
                2,
                "line-ending Select phase {phase}"
            );
        }
        if phase == 2 {
            app.update(cx, |app, cx| {
                let ui = &mut app.devices_ui;
                let s = ui.mock.sessions.get_mut(&id).unwrap();
                s.send_hex = false;
                s.eol = 1;
                ui.fields.get_mut(&id).unwrap().sidebar.open = false;
                app.goto(crate::Route::Tcp);
                cx.notify();
            });
            eprintln!(
                "JANUS_SIDEBAR_SEND_GRID_OK leading_inset=true keyboard=true hex_unchanged=true"
            );
            return;
        }
        let hex = phase == 1;
        if hex {
            app.update(cx, |app, cx| {
                app.devices_ui.mock.sessions.get_mut(&id).unwrap().send_hex = true;
                cx.notify();
            });
        }

        draw_probe(window, cx);
        let trigger = EOL_FOCUS
            .with(|target| target.borrow_mut().take())
            .expect("visible line-ending Select focus");
        trigger.focus(window, cx);
        window.refresh();
        window.draw(cx).clear(cx);
        for (step, key) in ["enter", "down", "enter"].into_iter().enumerate() {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), cx);
            window.refresh();
            window.draw(cx).clear(cx);
            if step == 0 {
                assert_eq!(
                    trigger.is_focused(window),
                    hex,
                    "popup focus is only taken in text mode"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_compact_drag_resize_collapse_and_reopen() {
        let mut pane = Sidebar::default();
        assert_eq!(pane.visible_width(900.), None);
        pane.begin(0., 900.);
        pane.finish(64., 900.);
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH));
        pane.begin(300., 900.);
        pane.finish(340., 900.);
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH + 40.));
        pane.begin(340., 900.);
        pane.preview(150., 900.);
        assert_eq!(pane.visible_width(900.), Some(MIN_WIDTH));
        pane.finish(150., 900.);
        assert_eq!(pane.visible_width(900.), None);
        pane.begin(0., 900.);
        pane.finish(64., 900.);
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH + 40.));
    }

    #[test]
    fn labeled_commands_use_equal_tracks_and_switch_before_captions_clip() {
        for (width, en, expected) in [
            (192., false, 1),
            (240., false, 2),
            (240., true, 1),
            (280., true, 2),
        ] {
            let grid = ActionGrid::new(width, en);
            assert_eq!(grid.per_row, expected);
            let span = grid.item_width();
            let rendered = span * expected as f32 + grid.grid.gutter() * (expected - 1) as f32;
            assert!((rendered - grid.grid.width()).abs() < 0.01);
        }
    }

    #[test]
    fn narrow_window_preserves_editor_width_and_does_not_forget_sidebar() {
        let prefs = crate::pages::settings::Values::default();
        let mut original = Sidebar::initial(prefs.device_sidebar_expanded);
        original.begin(0., 900.);
        original.finish(64., 900.);
        assert!(!prefs.device_sidebar_expanded);
        assert!(original.visible_width(900.).is_some());

        let pane = Sidebar::initial(true);
        assert_eq!(pane.visible_width(430.), None);
        assert_eq!(pane.visible_width(455.), None);
        assert_eq!(pane.visible_width(462.), Some(198.));
        assert_eq!(pane.visible_width(1000.), Some(DEFAULT_WIDTH));
        assert!(supported("uart") && supported("ble") && supported("tcp"));
        assert!(!supported("mqtt"));
    }
}
