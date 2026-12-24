//! Hardware owns device IDs and wire events. The shared R6 session is only a presentation model.
use super::*;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use janus_services::ConnectParams;
struct UartConnectionLayout {
    form_width: f32,
    gutter: f32,
    columns: Option<(f32, f32)>,
}

fn uart_connection_layout(workspace_width: f32) -> UartConnectionLayout {
    let grid = panel_grid(workspace_width, "uart");
    let columns = grid
        .fits(&[(7, control::FORM * 11.), (5, control::FORM * 6.)])
        .then(|| (grid.span(7), grid.span(5)));
    UartConnectionLayout {
        form_width: columns.map_or(grid.width(), |(form, _)| form),
        gutter: grid.gutter(),
        columns,
    }
}

fn connected_uart<'a>(
    devices: &'a [crate::DeviceTab],
    configs: &'a std::collections::HashMap<u64, ConnectParams>,
) -> impl Iterator<Item = &'a crate::DeviceTab> {
    devices.iter().filter(|device| {
        device.connected
            && configs
                .get(&device.device_id)
                .is_some_and(|params| params.port_name == device.port_name)
    })
}

fn params(port: String, p: &Profile) -> Result<ConnectParams, &'static str> {
    p.verify("uart", 0)?;
    if p.stop > 1 {
        return Err("Hardware UART supports 1 or 2 stop bits");
    }
    Ok(ConnectParams {
        port_name: port,
        baud_rate: p.baud.parse().map_err(|_| "Invalid baud")?,
        data_bits: p.bits,
        parity: *super::super::models::PARITY_OPTIONS
            .get(p.parity)
            .ok_or("Invalid parity")?,
        stop_bits: p.stop as u8 + 1,
        flow_control: p.flow_control().ok_or("Invalid flow control")?,
    })
}
impl DeviceWorkspace {
    pub(crate) fn accept_wire(&mut self, id: u64, tx: bool, bytes: Vec<u8>, ms: u64) -> bool {
        let Some(s) = self
            .mock
            .sessions
            .get_mut(&id)
            .filter(|s| s.hardware && s.online)
        else {
            return false;
        };
        if tx {
            s.ingest(s.epoch, true, bytes, ms, s.route_label());
        } else {
            s.receive_chunk(s.epoch, &bytes, ms);
        }
        true
    }
}
impl JanusApp {
    pub(crate) fn sync_hardware_console(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        self.attach_local_mcp_uart_receipt(w, cx);
        let ui = &mut self.devices_ui;
        ui.mock
            .sessions
            .retain(|id, s| s.kind != "uart" || self.live_configs.contains_key(id));
        ui.fields.retain(|id, fields| {
            let keep = ui.mock.sessions.contains_key(id);
            if !keep
                && let Some(r) = fields.capture.take()
                && r.has_attempt()
            {
                ui.detached.insert(*id, r);
            }
            keep
        });
        if self.route != crate::Route::Uart {
            return;
        }
        ui.select_tab("uart", self.live_tab);
        ui.search_language = Some(self.language);
        ui.sync_log("uart", &self.preferences, w, cx);
        if self.live_tab.is_some() || ui.port_picker.is_some() {
            return;
        }
        let choices: Vec<_> = self
            .available_ports
            .iter()
            .map(uart_picker::PortChoice::hardware)
            .collect();
        let selected = ui
            .hardware_port
            .as_ref()
            .and_then(|v| choices.iter().position(|x| &x.port == v));
        if selected.is_none() {
            ui.hardware_port = None;
        }
        let state = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(choices),
                selected.map(IndexPath::new),
                w,
                cx,
            )
            .searchable(true)
        });
        cx.subscribe(
            &state,
            |app, src, event: &SelectEvent<uart_picker::Ports>, cx| {
                if let SelectEvent::Confirm(port) = event
                    && app.devices_ui.port_picker.as_ref() == Some(&src)
                {
                    app.devices_ui.hardware_port = port.clone();
                    app.last_error = None;
                    cx.notify();
                }
            },
        )
        .detach();
        ui.port_picker = Some(state);
    }
    fn open_hardware_console(&mut self, port: &str, w: &mut Window, cx: &mut Cx<'_>) {
        if self.is_mock()
            || self.route != crate::Route::Uart
            || self.live_tab.is_some()
            || self.devices_ui.hardware_port.as_deref() != Some(port)
            || !self.available_ports.iter().any(|p| p.port_name == port)
        {
            return;
        }
        if let Some((&id, _)) = self.live_configs.iter().find(|(_, p)| p.port_name == port) {
            self.select_live(Some(id));
            return;
        }
        let Some(e) = self.devices_ui.editors.get(&("uart", 0)) else {
            return;
        };
        let mut p = e.snapshot(cx);
        // Initial modem outputs remain transport-owned; retain selected flow.
        p.rts = false;
        p.dtr = false;
        match params(port.to_owned(), &p) {
            Ok(v) => self.serial_params = v,
            Err(msg) => {
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Window(w.window_handle()),
                    msg,
                );
                return;
            }
        }
        if let Err(error) = self.connect_port(port.to_owned()) {
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Window(w.window_handle()),
                error.to_string(),
            );
            return;
        }
        let Some(id) = self.live_tab else {
            return;
        };
        self.initialize_hardware_console(id, port, p, w, cx);
        self.devices_ui.select_tab("uart", Some(id));
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    fn attach_local_mcp_uart_receipt(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        let Some(opened) = self.preferences.mcp_local.take_uart_open_receipt() else {
            return;
        };
        let id = opened.key.session_id;
        if self.service.session_key(id) != Some(opened.key)
            || !self
                .service
                .live_session(opened.key)
                .is_some_and(|live| live.state == janus_services::TransportState::Open)
            || self.live_configs.contains_key(&id)
            || self.devices.iter().any(|tab| tab.device_id == id)
        {
            return;
        }
        let params = opened.params;
        let port = params.port_name.clone();
        let Some(parity) = super::super::models::PARITY_OPTIONS
            .iter()
            .position(|p| *p == params.parity)
        else {
            return;
        };
        let Some(stop) = params.stop_bits.checked_sub(1).filter(|stop| *stop <= 1) else {
            return;
        };
        let mut profile = Profile::sample("uart", 0);
        profile.baud = params.baud_rate.to_string();
        profile.bits = params.data_bits;
        profile.parity = parity;
        profile.stop = stop as usize;
        profile.flow = Profile::flow_index(params.flow_control);
        profile.dtr = false;
        profile.rts = false;
        self.live_configs.insert(id, params);
        self.devices.push(crate::DeviceTab {
            device_id: id,
            port_name: port.clone(),
            connected: true,
        });
        self.views.insert(id, crate::DeviceView::default());
        // The service already opened and adopted this exact session. Only
        // create its local presentation; never connect, focus or change route.
        self.initialize_hardware_console(id, &port, profile, w, cx);
    }

    fn initialize_hardware_console(
        &mut self,
        id: u64,
        port: &str,
        p: Profile,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let prefs = self.preferences.applied();
        let mut s = Session::new(id, "uart", 0);
        s.hardware = true;
        s.configure(p);
        TerminalStartup::from(prefs).apply(&mut s);
        self.devices_ui.create_fields(&s, w, cx);
        if let Some(f) = self.devices_ui.fields.get_mut(&id) {
            f.applied_serial = self.live_configs.get(&id).cloned();
            if let Some(params) = &f.applied_serial {
                f.tools.uart_lines.set_flow(params.flow_control);
            }
            f.capture = Some(capture::Capture::new(
                "uart",
                port,
                &prefs.path,
                prefs.raw,
                prefs.text,
            ));
        }
        self.devices_ui.mock.sessions.insert(id, s);
    }
    pub(super) fn console_action(
        &mut self,
        id: u64,
        epoch: u64,
        a: Action,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        self.console_action_with_surface(id, epoch, a, false, w, cx)
    }
    pub(super) fn inline_serial_apply(
        &mut self,
        id: u64,
        epoch: u64,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        self.console_action_with_surface(id, epoch, Action::Apply, true, w, cx);
    }
    fn console_action_with_surface(
        &mut self,
        id: u64,
        epoch: u64,
        a: Action,
        inline: bool,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        if a.blocks_terminal_screen()
            && self
                .devices_ui
                .mock
                .sessions
                .get(&id)
                .is_some_and(|s| s.screen_visible())
        {
            return;
        }
        if self.is_mock() {
            self.devices_ui.action(id, epoch, a, w, cx);
            return;
        }
        if matches!(a, Action::Repeat | Action::StartRepeat | Action::StopRepeat) {
            self.live_repeat_action(id, epoch, a, w, cx);
            return;
        }
        if matches!(a, Action::Send | Action::Connection)
            && let Some(f) = self.devices_ui.fields.get_mut(&id)
        {
            f.repeat = None;
        }
        if self.network_route() {
            self.network_action(id, epoch, a, w, cx);
            return;
        }
        if self.route != crate::Route::Uart
            || self.live_tab != Some(id)
            || !self.live_configs.contains_key(&id)
            || self.searching
        {
            return;
        }
        let ui = &mut self.devices_ui;
        let Some(s) = ui
            .mock
            .sessions
            .get_mut(&id)
            .filter(|s| s.hardware && s.epoch == epoch)
        else {
            return;
        };
        match a {
            Action::Send => {
                let Some(f) = ui.fields.get_mut(&id) else {
                    return;
                };
                let value = f.draft.read(cx).value().to_string();
                let data = match s.validated_payload(epoch, &value) {
                    Ok(data) => data,
                    Err(e) => {
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            e,
                        );
                        return;
                    }
                };
                if self.service.send(id, &data).is_err() {
                    self.report_operation_error(
                        crate::operation_notice::NoticeScope::Window(w.window_handle()),
                        if self.language == Language::English {
                            "Write failed; draft preserved"
                        } else {
                            "串口写入失败，草稿已保留"
                        },
                    );
                    return;
                }
                s.remember_sent(&value);
                f.draft
                    .update(cx, |input, cx| input.set_value(String::new(), w, cx));
            }
            Action::Connection => self.close_live(id),
            Action::Choose(_) | Action::Record => {
                if s.panel == Some(Panel::Recorder)
                    && let Some(rec) = ui.fields.get_mut(&id).and_then(|f| f.capture.as_mut())
                {
                    rec.dispatch(s, a, &mut self.service);
                }
            }
            Action::Apply
                if s.online
                    && if inline {
                        s.panel.is_none()
                            && ui.fields.get(&id).is_some_and(|f| {
                                f.sidebar.visible_width(ui.workspace_width).is_some()
                            })
                    } else {
                        s.panel == Some(Panel::Config) && s.config_epoch == epoch
                    } =>
            {
                let Some(f) = ui.fields.get_mut(&id) else {
                    return;
                };
                if f.tools.serial_pending.is_some() || f.tools.uart_lines.pending.is_some() {
                    return;
                }
                let mut profile = s.staged.clone();
                profile.baud = f.config.read(cx).value().to_string();
                let next = match params(self.live_configs[&id].port_name.clone(), &profile) {
                    Ok(p) => p,
                    Err(msg) => {
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            msg,
                        );
                        return;
                    }
                };
                let Some(key) = self.service.session_key(id) else {
                    self.report_operation_error(
                        crate::operation_notice::NoticeScope::Window(w.window_handle()),
                        if self.language == Language::English {
                            "Disconnected"
                        } else {
                            "已断开"
                        },
                    );
                    return;
                };
                f.repeat = None;
                match self
                    .service
                    .execute(key, janus_services::Control::ConfigureSerial(next.clone()))
                {
                    Ok(request) => {
                        s.config_error = "";
                        f.tools.serial_pending = Some((key, request, profile, next));
                    }
                    Err(e) => {
                        self.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(w.window_handle()),
                            e.to_string(),
                        );
                    }
                }
            }
            Action::Config => {
                if let Some(fields) = ui.fields.get_mut(&id) {
                    fields.applied_serial = self.live_configs.get(&id).cloned();
                    ui.action(id, epoch, a, w, cx);
                }
            }
            Action::Recorder | Action::Dismiss => ui.action(id, epoch, a, w, cx),
            Action::Pause
            | Action::Clear
            | Action::Display(_)
            | Action::Stamp
            | Action::Ansi
            | Action::TerminalScreen
            | Action::Scope
            | Action::Wrap
            | Action::Follow
            | Action::Latest
            | Action::Find
            | Action::Format(_)
            | Action::Eol(_)
            | Action::History
            | Action::HistoryList
            | Action::Recall(_)
            | Action::Forward => ui.action(id, epoch, a, w, cx),
            _ => {}
        }
    }
    /// Only a local UART or an explicitly opened RFC2217 client can expose
    /// modem controls. A raw TCP or RTT bridge is never a serial endpoint.
    fn serial_line_target(
        &self,
        id: u64,
    ) -> Option<(
        crate::Route,
        janus_services::SessionKey,
        janus_core::SerialFlowControl,
    )> {
        if self.is_mock() {
            return None;
        }
        let s = self.devices_ui.mock.sessions.get(&id)?;
        if !s.hardware || !s.online {
            return None;
        }
        let key = self.service.session_key(id)?;
        if s.kind == "uart" {
            let flow = self.live_configs.get(&id)?.flow_control;
            return Some((crate::Route::Uart, key, flow));
        }
        let (expected, flow) = session_params::rfc_line_target(s)?;
        (expected == key).then_some((crate::Route::Tcp, key, flow))
    }

    fn uart_modem_visible(&self, id: u64) -> bool {
        #[cfg(windows)]
        if self.mcp_window.hidden() {
            return false;
        }
        let Some((route, _, _)) = self.serial_line_target(id) else {
            return false;
        };
        self.session_windows.away(route, id)
            || (self.route == route
                && if route == crate::Route::Uart {
                    self.live_tab == Some(id)
                } else {
                    self.devices_ui.active_tab(route.key()) == Some(id)
                })
    }

    pub(crate) fn poll_uart_modem_indicators(&mut self, now: Instant) {
        let ids: Vec<_> = self.devices_ui.mock.sessions.keys().copied().collect();
        for id in ids {
            if !self.uart_modem_visible(id) {
                continue;
            }
            let Some((route, key, flow)) = self.serial_line_target(id) else {
                continue;
            };
            let Some(f) = self.devices_ui.fields.get_mut(&id) else {
                continue;
            };
            let state = &mut f.tools.uart_lines;
            if state.owner != Some(key) {
                *state = session_params::UartLines::default();
                state.owner = Some(key);
            }
            state.set_flow(flow);
            if !state.schedule_poll(now, f.tools.serial_pending.is_some()) {
                continue;
            }
            match self
                .service
                .execute(key, janus_services::Control::ReadSerialLines)
            {
                Ok(request) => state.poll_request = Some(request),
                Err(_) if route == crate::Route::Tcp => {
                    state.note_rfc_read_result(now, false);
                }
                Err(_) => {}
            }
        }
    }

    pub(super) fn uart_line_action(
        &mut self,
        id: u64,
        epoch: u64,
        inline: bool,
        command: Option<janus_services::SerialLineControl>,
        window: &Window,
    ) {
        let Some((route, key, flow)) = self.serial_line_target(id) else {
            return;
        };
        if self.route != route
            || (route == crate::Route::Uart && self.live_tab != Some(id))
            || (route == crate::Route::Tcp && self.devices_ui.active_tab(route.key()) != Some(id))
            || self.searching
            || self.session_action_window(route, id) != window.window_handle()
            || !self.devices_ui.mock.sessions.get(&id).is_some_and(|s| {
                if inline {
                    s.epoch == epoch && s.panel.is_none()
                } else {
                    s.panel == Some(Panel::Config) && s.config_epoch == epoch
                }
            })
        {
            return;
        }
        let Some(f) = self.devices_ui.fields.get_mut(&id) else {
            return;
        };
        let state = &mut f.tools.uart_lines;
        if state.owner != Some(key) {
            *state = session_params::UartLines::default();
            state.owner = Some(key);
        }
        if state.pending.is_some() || f.tools.serial_pending.is_some() {
            return;
        }
        state.set_flow(flow);
        if flow == janus_core::SerialFlowControl::RtsCts
            && matches!(command, Some(janus_services::SerialLineControl::Rts(_)))
        {
            return;
        }
        let control = command.map_or(
            janus_services::Control::ReadSerialLines,
            janus_services::Control::SetSerialLine,
        );
        match self.service.execute(key, control) {
            Ok(request) => {
                state.pending = Some((request, command));
                state.failed = false;
            }
            Err(err) => {
                state.failed = true;
                if route == crate::Route::Tcp && command.is_none() {
                    state.note_rfc_read_result(Instant::now(), false);
                }
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Window(window.window_handle()),
                    err.to_string(),
                );
            }
        }
    }
    pub(crate) fn observe_serial_settings(
        &mut self,
        key: janus_services::SessionKey,
        event: &janus_services::TransportEvent,
    ) -> bool {
        use janus_services::TransportEvent;
        if !matches!(
            event,
            TransportEvent::SerialLineSet { .. }
                | TransportEvent::SerialLinesRead { .. }
                | TransportEvent::CommandCompleted { .. }
                | TransportEvent::Closing
                | TransportEvent::Closed { .. }
        ) {
            return false;
        }
        let id = key.session_id;
        let visible = self.uart_modem_visible(id);
        let serial = self
            .serial_line_target(id)
            .filter(|(_, current, _)| *current == key);
        let output_ack = matches!(event, TransportEvent::SerialLineSet { .. });
        if output_ack && serial.is_none() {
            return false;
        }
        let Some(f) = self.devices_ui.fields.get_mut(&id) else {
            return false;
        };
        if output_ack && f.tools.uart_lines.owner != Some(key) {
            f.tools.uart_lines = session_params::UartLines::default();
            f.tools.uart_lines.owner = Some(key);
        }
        if let Some((_, _, flow)) = serial {
            f.tools.uart_lines.set_flow(flow);
        }
        let line_error = match event {
            TransportEvent::CommandCompleted {
                request_id,
                result: Err(error),
            } if f.tools.uart_lines.owner == Some(key)
                && f.tools
                    .uart_lines
                    .pending
                    .is_some_and(|(request, _)| request == *request_id) =>
            {
                Some(error.display_with_diagnostic())
            }
            _ => None,
        };
        let changed = if serial.is_some_and(|(route, _, _)| route == crate::Route::Tcp) {
            f.tools.uart_lines.observe_rfc(key, event, Instant::now())
        } else {
            f.tools.uart_lines.observe(key, event)
        } && visible;
        let Some((pending, request, _, _)) = &f.tools.serial_pending else {
            if let Some(message) = line_error {
                let route = serial
                    .map(|(route, _, _)| route)
                    .unwrap_or(crate::Route::Uart);
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Tab(route, id),
                    message,
                );
            }
            return changed;
        };
        if key != *pending {
            return changed;
        }
        let success = match event {
            TransportEvent::CommandCompleted { request_id, result } if request_id == request => {
                result.is_ok()
            }
            TransportEvent::Closed { .. } => false,
            _ => return changed,
        };
        let Some((_, _, profile, next)) = f.tools.serial_pending.take() else {
            return false;
        };
        let Some(s) = self.devices_ui.mock.sessions.get_mut(&id) else {
            return false;
        };
        if success {
            if let Some(applied) = self.live_configs.get_mut(&id) {
                *applied = next.clone();
                f.tools.uart_lines.set_flow(next.flow_control);
                f.applied_serial = Some(next);
                s.configure(profile);
                if s.panel == Some(Panel::Config) {
                    s.panel = None;
                }
            }
        } else {
            if let TransportEvent::CommandCompleted {
                result: Err(error), ..
            } = event
            {
                self.report_operation_error(
                    crate::operation_notice::NoticeScope::Tab(crate::Route::Uart, id),
                    error.display_with_diagnostic(),
                );
            }
        }
        true
    }
    pub(crate) fn hardware_console(&self, t: Tokens, cx: &mut Cx<'_>) -> AnyElement {
        let ui = &self.devices_ui;
        let en = self.language == Language::English;
        if let Some(id) = self.live_tab {
            if let (Some(s), Some(f)) = (ui.mock.sessions.get(&id), ui.fields.get(&id)) {
                return terminal(
                    TerminalType::applied(&self.preferences, cx),
                    s,
                    f,
                    &t,
                    en,
                    SessionHost {
                        ui,
                        app: Some(self),
                    },
                    cx,
                );
            }
            return text(
                if en {
                    "Session unavailable"
                } else {
                    "会话不可用"
                },
                t.danger,
            )
            .into_any_element();
        }
        let port = ui.hardware_port.clone().unwrap_or_default();
        let connected = self.is_port_connected(&port);
        let layout = uart_connection_layout(ui.workspace_width);
        let card = || {
            col()
                .min_w_0()
                .gap(px(space::LG))
                .p(px(space::LG))
                .rounded(crate::ui::design::corner::LG)
                .border_1()
                .border_color(rgb(t.line))
                .bg(rgb(t.surface))
                .when(true, |el| {
                    crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Panel)
                })
        };
        let section_title = |label, icon| {
            line()
                .child(
                    Icon::new(icon)
                        .size(px(control::INLINE_ICON))
                        .text_color(rgb(t.accent)),
                )
                .child(text(label, t.ink).font_weight(gpui_kit::FontWeight::SEMIBOLD))
        };
        let mut form = card().child(section_title(
            if en {
                "Connection configuration"
            } else {
                "连接配置"
            },
            IconId::Settings,
        ));
        if let Some(picker) = &ui.port_picker {
            let label = if en { "Serial port" } else { "串口" };
            form = form.child(
                line()
                    .child(Icon::new(IconId::Uart).size(px(control::INLINE_ICON)))
                    .child(text(label, t.ink))
                    .child(
                        div().flex_1().min_w_0().child(
                            crate::ui::select_surface(
                                Select::new(picker),
                                crate::theme::glass::input_fill(),
                            )
                            .search_placeholder("")
                            .empty(|_, _| div())
                            .id("hardware-port")
                            .accessibility_label(label)
                            .placeholder("")
                            .w_full()
                            .h(px(control::FORM)),
                        ),
                    )
                    .child(
                        crate::ui::regular_button(Button::new("hardware-scan"))
                            .label(if en { "Refresh" } else { "重新扫描" })
                            .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
                                app.rescan_ports();
                                app.devices_ui.port_picker = None;
                                app.last_error = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        if let Some(e) = ui.editors.get(&("uart", 0)) {
            form = form.child(profile_form::hardware_controls(
                e,
                en,
                form_grid(layout.form_width),
                cx,
            ));
        }
        let label = match (connected, en) {
            (true, true) => "Show session",
            (true, false) => "查看会话",
            (false, true) => "Connect",
            (false, false) => "连接串口",
        };
        let open = crate::ui::regular_button(Button::new("hardware-connect"))
            .label(label)
            .disabled(port.is_empty())
            .with_variant(ButtonVariant::Primary)
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, w, cx| {
                    app.open_hardware_console(&port, w, cx);
                    cx.notify();
                },
            ));
        let list = connected_uart(&self.devices, &self.live_configs).map(|device| {
            let id = device.device_id;
            let port_name = device.port_name.clone();
            crate::ui::full_bleed_row(
                crate::ui::regular_button(Button::new(("uart-connected-device", id))).ghost(),
                space::LG,
            )
            .tooltip(port_name.clone())
            .accessibility_label(port_name.clone())
            .child(
                div()
                    .flex()
                    .w_full()
                    .px(px(space::LG))
                    .min_w_0()
                    .items_center()
                    .gap(px(space::SM))
                    .child(
                        Icon::new(IconId::Uart)
                            .size(px(control::INLINE_ICON))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(text(port_name.clone(), t.ink).truncate()),
                    )
                    .child(
                        Icon::new(IconId::Right)
                            .size(px(control::INLINE_ICON))
                            .flex_shrink_0(),
                    ),
            )
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, w, cx| {
                    if app.is_mock()
                        || app.route != crate::Route::Uart
                        || app.live_tab.is_some()
                        || !connected_uart(&app.devices, &app.live_configs)
                            .any(|entry| entry.device_id == id && entry.port_name == port_name)
                    {
                        return;
                    }
                    let target = app.session_action_window(crate::Route::Uart, id);
                    if target == w.window_handle() {
                        app.focus_tab(Some(id), w, cx);
                        cx.notify();
                    } else if app.layout_probe.is_none() {
                        cx.defer(move |cx| {
                            let _ = target.update(cx, |_, window, _| window.activate_window());
                        });
                    }
                },
            ))
        });
        let mut connected = card()
            .overflow_hidden()
            .gap(px(space::SM))
            .child(section_title(
                if en {
                    "Connected devices"
                } else {
                    "已连接设备"
                },
                IconId::Connection,
            ))
            .children(list);
        let mut form = form.child(line().justify_end().child(open));
        let mut panels = div().flex().items_start().gap(px(layout.gutter)).w_full();
        if let Some((left, right)) = layout.columns {
            form = form.w(px(left)).flex_shrink_0();
            connected = connected.w(px(right)).flex_shrink_0();
        } else {
            // Stacked cards use the same full grid width as the form calculation.
            panels = panels.flex_col().items_stretch();
        }
        div()
            .id("hardware-form")
            .size_full()
            .overflow_y_scroll()
            .p(px(space::MD))
            .child(panels.child(form).child(connected))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uart_connection_entry_splits_only_when_both_cards_fit() {
        let wide = uart_connection_layout(864.);
        let (left, right) = wide.columns.expect("wide uses 7/5 columns");
        assert!((left + wide.gutter + right - (864. - 2. * space::MD)).abs() < 0.01);
        assert_eq!(wide.form_width, left);
        let narrow = uart_connection_layout(528.);
        assert!(narrow.columns.is_none());
        assert_eq!(narrow.form_width, 528. - 2. * space::MD);
    }

    #[test]
    fn uart_connected_entries_require_an_exact_connected_id_and_port() {
        let device = |id, port: &str, connected| crate::DeviceTab {
            device_id: id,
            port_name: port.into(),
            connected,
        };
        let devices = [
            device(9, "COM9", true),
            device(10, "COM10", false),
            device(11, "COM11", true),
            device(12, "COM12", true),
        ];
        let configs = std::collections::HashMap::from([
            (
                9,
                params("COM9".into(), &Profile::sample("uart", 0)).unwrap(),
            ),
            (
                10,
                params("COM10".into(), &Profile::sample("uart", 0)).unwrap(),
            ),
            (
                11,
                params("COM1".into(), &Profile::sample("uart", 0)).unwrap(),
            ),
        ]);
        let rows: Vec<_> = connected_uart(&devices, &configs)
            .map(|device| device.device_id)
            .collect();
        assert_eq!(rows, [9]);
    }

    #[test]
    fn hardware_uart_preserves_all_flow_modes() {
        use janus_core::SerialFlowControl;
        let mut p = Profile::sample("uart", 0);
        for (index, flow) in [
            (0, SerialFlowControl::None),
            (1, SerialFlowControl::RtsCts),
            (2, SerialFlowControl::XonXoff),
        ] {
            p.flow = index;
            assert_eq!(params("COM9".into(), &p).unwrap().flow_control, flow);
        }
        p.flow = 3;
        assert!(params("COM9".into(), &p).is_err());
    }

    #[test]
    fn hardware_uart_baud_accepts_nonzero_u32_without_claiming_driver_support() {
        let mut profile = Profile::sample("uart", 0);
        for rate in [1, 4_000_001, 12_000_000, u32::MAX] {
            profile.baud = rate.to_string();
            assert_eq!(params("fixture".into(), &profile).unwrap().baud_rate, rate);
            assert!(profile.verify("ble", 3).is_ok());
        }
        for rate in ["0", "4294967296", "-1", "1.5", "1e6", ""] {
            profile.baud = rate.into();
            assert!(params("fixture".into(), &profile).is_err(), "{rate}");
            assert!(profile.verify("ble", 3).is_err(), "{rate}");
        }
    }

    #[test]
    fn hardware_frame_rejects_unrepresentable_stops() {
        let mut p = Profile::sample("uart", 0);
        p.bits = 5;
        p.stop = 2;
        assert!(params("COM9".into(), &p).is_err());
        p.stop = 1;
        p.parity = 1;
        let v = params("COM10".into(), &p).unwrap();
        assert_eq!(v.stop_bits, 2);
        assert_eq!(v.parity, janus_services::Parity::Even);
    }
    #[test]
    fn hardware_log_never_simulates_or_crosses_sessions() {
        let mut ui = DeviceWorkspace::default();
        let mut s = Session::new(7, "uart", 0);
        s.hardware = true;
        s.profile.line_rx = true;
        assert!(s.send(s.epoch, "test", 1).is_err());
        s.tick(999);
        assert!(s.lines.is_empty());
        ui.mock.sessions.insert(7, s);
        assert!(!ui.accept_wire(8, true, vec![1], 0));
        assert!(ui.accept_wire(7, true, b"ok\n".to_vec(), 1));
        assert!(ui.accept_wire(7, false, b"o".to_vec(), 2));
        assert!(ui.accept_wire(7, false, b"k\n".to_vec(), 3));
        let s = &ui.mock.sessions[&7];
        assert_eq!((s.tx, s.rx, s.lines.len()), (3, 3, 2));
    }
}
