use super::*;
use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};

const MIN_WIDTH: f32 = 192.;
const DEFAULT_WIDTH: f32 = 240.;
const MAX_WIDTH: f32 = 384.;
const KEEP_TERMINAL: f32 = 248.;
const COLLAPSE_SLOP: f32 = space::XL;
const DIVIDER: f32 = space::SM;

pub(super) fn supported(kind: &str) -> bool {
    matches!(kind, "uart" | "ble" | "tcp")
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    pointer: f32,
    start: f32,
    next: f32,
}

#[derive(Debug)]
pub(super) struct Sidebar {
    open: bool,
    width: f32,
    drag: Option<Drag>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            open: false,
            width: DEFAULT_WIDTH,
            drag: None,
        }
    }
}

impl Sidebar {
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
    fn toggle(&mut self) {
        self.open = !self.open;
        self.drag = None;
    }
    fn begin(&mut self, pointer: f32, workspace: f32) {
        if let Some(start) = self.visible_width(workspace) {
            self.drag = Some(Drag {
                pointer,
                start,
                next: start,
            });
        }
    }
    fn preview(&mut self, pointer: f32, workspace: f32) {
        if let Some(drag) = self.drag.as_mut() {
            drag.next = drag.start + pointer - drag.pointer;
            if Self::fits(workspace) {
                self.width = drag.next.clamp(MIN_WIDTH, Self::max_width(workspace));
            }
        }
    }
    fn finish(&mut self, pointer: f32, workspace: f32) {
        self.preview(pointer, workspace);
        if let Some(drag) = self.drag.take()
            && drag.next <= MIN_WIDTH - COLLAPSE_SLOP
        {
            self.open = false;
            self.width = drag.start;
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
        || ui.active_tab(kind) != Some(id)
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

pub(super) fn toggle(s: &Session, open: bool, workspace: f32, en: bool, cx: &mut Cx<'_>) -> Button {
    let (kind, id, epoch) = (s.kind, s.id, s.epoch);
    let label = match (open, en) {
        (true, true) => "Hide options",
        (false, true) => "Show options",
        (true, false) => "收起选项",
        (false, false) => "显示选项",
    };
    Button::new(("device-sidebar-toggle", id))
        .ghost()
        .small()
        .p_0()
        .size(px(control::TERMINAL))
        .child(
            Icon::new(if open {
                IconId::ToggleSidebar
            } else {
                IconId::ExpandSidebar
            })
            .size(px(control::INLINE_ICON)),
        )
        .accessibility_label(label)
        .tooltip(label)
        .disabled(!Sidebar::fits(workspace))
        .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
            if let Some(sidebar) = active_panel(app, kind, id, epoch) {
                sidebar.toggle();
                cx.notify();
            }
        }))
}

fn parameters(s: &Session, f: &Fields, en: bool) -> Vec<(&'static str, String)> {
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
            rows.push((l("超时 (s)", "Timeout (s)"), s.profile.seconds.clone()));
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

pub(super) struct Sections {
    pub(super) groups: terminal_toolbar::SidebarGroups,
    pub(super) routes: Option<Div>,
    pub(super) send_tools: Vec<AnyElement>,
    pub(super) send_details: Vec<Div>,
    pub(super) protocol: Option<Div>,
}
pub(super) struct PanelSpec<'a> {
    pub(super) session: &'a Session,
    pub(super) fields: &'a Fields,
    pub(super) tokens: &'a Tokens,
    pub(super) en: bool,
    pub(super) width: f32,
    pub(super) workspace: f32,
}

pub(super) fn layout(
    terminal: AnyElement,
    sections: Sections,
    spec: PanelSpec<'_>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let PanelSpec {
        session: s,
        fields: f,
        tokens: t,
        en,
        width,
        workspace,
    } = spec;
    let (kind, id, epoch) = (s.kind, s.id, s.epoch);
    let label = |zh, english| if en { english } else { zh };
    let section = || col().min_w_0().gap(px(space::SM)).flex_shrink_0();
    let params = section()
        .child(
            line()
                .justify_between()
                .child(caption(label("连接参数", "Connection parameters"), t))
                .child(toggle(s, true, workspace, en, cx)),
        )
        .children(
            parameters(s, f, en)
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(key, value)| {
                    line()
                        .items_start()
                        .child(text(key, t.ink_muted).flex_shrink_0())
                        .child(
                            text(value.clone(), t.ink)
                                .id(key)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_right()
                                .tooltip(move |w, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(value.clone())
                                        .build(w, cx)
                                }),
                        )
                }),
        )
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
        .child(line().flex_wrap().children(sections.send_tools))
        .children(sections.send_details);

    let sidebar = div()
        .id(("device-sidebar", id))
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(space::MD))
        .rounded(crate::ui::design::corner::LG)
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .child(
            col()
                .min_w_0()
                .min_h_full()
                .gap(px(space::MD))
                .child(params)
                .child(receive)
                .child(send)
                .child(div().flex_1())
                .children(sections.protocol.map(|form| {
                    section()
                        .border_t_1()
                        .border_color(rgb(t.line))
                        .pt(px(space::SM))
                        .child(form)
                })),
        );
    let hover = t.shell_item_hover();
    let divider = div()
        .id(("device-sidebar-sash", id))
        .w(px(DIVIDER))
        .h_full()
        .flex_shrink_0()
        .cursor_col_resize()
        .relative()
        .hover(move |d| d.bg(hover))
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
    observe_sash(div(), 1)
        .id(("device-sidebar-layout", id))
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
        .child(sidebar)
        .child(divider)
        .child(terminal)
        .into_any_element()
}

#[derive(Clone, Copy, Default)]
struct Probe {
    toggle: Option<gpui_kit::Point<gpui_kit::Pixels>>,
    sash: Option<gpui_kit::Point<gpui_kit::Pixels>>,
}

thread_local! {
    static PROBE: std::cell::Cell<Option<Probe>> = const { std::cell::Cell::new(None) };
}

pub(super) fn observe_toggle(div: Div, index: usize) -> Div {
    if PROBE.get().is_none() {
        return div;
    }
    div.on_children_prepainted(move |bounds, _, _| {
        if let Some(mut probe) = PROBE.get() {
            probe.toggle = bounds.get(index).map(|b| b.center());
            PROBE.set(Some(probe));
        }
    })
}

fn observe_sash(div: Div, index: usize) -> Div {
    if PROBE.get().is_none() {
        return div;
    }
    div.on_children_prepainted(move |bounds, _, _| {
        if let Some(mut probe) = PROBE.get() {
            probe.sash = bounds.get(index).map(|b| b.center());
            PROBE.set(Some(probe));
        }
    })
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

    pub(crate) fn smoke_device_sidebar(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        use gpui_kit::{PlatformInput, point};
        let draw = |window: &mut Window, cx: &mut gpui_kit::App| {
            PROBE.set(Some(Probe::default()));
            window.refresh();
            window.draw(cx).clear(cx);
            PROBE.take().unwrap()
        };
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
            let toggle = closed.toggle.expect("device sidebar toggle");
            assert!(closed.sash.is_none());
            gesture(window, cx, toggle, toggle, false);
            let opened = draw(window, cx);
            assert!(app.read(cx).devices_ui.fields[&id].sidebar.open);
            let sash = opened.sash.expect("device sidebar drag divider");
            let resized = point(sash.x + px(32.), sash.y);
            gesture(window, cx, sash, resized, true);
            let after = draw(window, cx).sash.expect("divider after resize");
            assert!(after.x >= sash.x + px(30.));
            let collapsed = point(after.x - px(150.), after.y);
            gesture(window, cx, after, collapsed, true);
            let closed = draw(window, cx);
            assert!(closed.sash.is_none() && closed.toggle.is_some());
            assert!(!app.read(cx).devices_ui.fields[&id].sidebar.open);
        }
        eprintln!("JANUS_DEVICE_SIDEBAR_OK UART BLE TCP");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_compact_drag_resize_collapse_and_reopen() {
        let mut pane = Sidebar::default();
        assert_eq!(pane.visible_width(900.), None);
        pane.toggle();
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH));
        pane.begin(300., 900.);
        pane.finish(340., 900.);
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH + 40.));
        pane.begin(340., 900.);
        pane.preview(150., 900.);
        assert_eq!(pane.visible_width(900.), Some(MIN_WIDTH));
        pane.finish(150., 900.);
        assert_eq!(pane.visible_width(900.), None);
        pane.toggle();
        assert_eq!(pane.visible_width(900.), Some(DEFAULT_WIDTH + 40.));
    }

    #[test]
    fn narrow_window_preserves_editor_width_and_does_not_forget_sidebar() {
        let mut pane = Sidebar::default();
        pane.toggle();
        assert_eq!(pane.visible_width(430.), None);
        assert_eq!(pane.visible_width(460.), None);
        assert_eq!(pane.visible_width(476.), Some(204.));
        assert_eq!(pane.visible_width(1000.), Some(DEFAULT_WIDTH));
        assert!(supported("uart") && supported("ble") && supported("tcp"));
        assert!(!supported("mqtt"));
    }
}
