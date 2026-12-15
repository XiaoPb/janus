//! Hardware owns device IDs and wire events. The shared R6 session is only a presentation model.
use super::*;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use janus_services::ConnectParams;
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
        // The driver contract has no modem-line or flow controls yet.
        p.flow = 0;
        p.rts = false;
        p.dtr = false;
        match params(port.to_owned(), &p) {
            Ok(v) => self.serial_params = v,
            Err(msg) => {
                self.last_error = Some(msg.into());
                return;
            }
        }
        if self.connect_port(port.to_owned()).is_err() {
            return;
        }
        let Some(id) = self.live_tab else {
            return;
        };
        let prefs = self.preferences.applied();
        let mut s = Session::new(id, "uart", 0);
        s.hardware = true;
        s.configure(p);
        s.scroll = prefs.scroll;
        s.wrap = prefs.wrap;
        s.stamp = prefs.timestamp;
        s.rx_only = prefs.rx_only;
        s.display_hex = prefs.hex;
        s.eol = prefs.session_ending();
        s.max_lines = prefs.lines.max(1) as usize;
        s.max_bytes = (prefs.mib.max(1) as usize).saturating_mul(1024 * 1024);
        self.devices_ui.create_fields(&s, w, cx);
        if let Some(f) = self.devices_ui.fields.get_mut(&id) {
            f.applied_serial = self.live_configs.get(&id).cloned();
            f.capture = Some(capture::Capture::new(
                "uart",
                port,
                &prefs.path,
                prefs.raw,
                prefs.text,
            ));
        }
        self.devices_ui.mock.sessions.insert(id, s);
        self.devices_ui.select_tab("uart", Some(id));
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
                        s.error = e;
                        return;
                    }
                };
                if self.service.send(id, &data).is_err() {
                    s.error = if self.language == Language::English {
                        "Write failed; draft preserved"
                    } else {
                        "串口写入失败，草稿已保留"
                    };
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
                if f.tools.serial_pending.is_some() {
                    return;
                }
                let mut profile = s.staged.clone();
                profile.baud = f.config.read(cx).value().to_string();
                let next = match params(self.live_configs[&id].port_name.clone(), &profile) {
                    Ok(p) => p,
                    Err(msg) => {
                        s.config_error = msg;
                        return;
                    }
                };
                let Some(key) = self.service.session_key(id) else {
                    s.config_error = if self.language == Language::English {
                        "Disconnected"
                    } else {
                        "已断开"
                    };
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
                    Err(_) => {
                        s.config_error = if self.language == Language::English {
                            "Could not apply serial settings"
                        } else {
                            "串口参数应用失败"
                        }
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
    pub(crate) fn observe_serial_settings(
        &mut self,
        key: janus_services::SessionKey,
        event: &janus_services::TransportEvent,
    ) -> bool {
        use janus_services::TransportEvent;
        let id = key.session_id;
        let Some(f) = self.devices_ui.fields.get_mut(&id) else {
            return false;
        };
        let Some((pending, request, _, _)) = &f.tools.serial_pending else {
            return false;
        };
        if key != *pending {
            return false;
        }
        let success = match event {
            TransportEvent::CommandCompleted { request_id, result } if request_id == request => {
                result.is_ok()
            }
            TransportEvent::Closed { .. } => false,
            _ => return false,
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
                f.applied_serial = Some(next);
                s.configure(profile);
                if s.panel == Some(Panel::Config) {
                    s.panel = None;
                }
            }
        } else {
            s.config_error = if self.language == Language::English {
                "Could not apply serial settings"
            } else {
                "串口参数应用失败"
            };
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
        let mut form = col()
            .gap(px(space::LG + space::XXS))
            .p(px(space::LG))
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface));
        if let Some(picker) = &ui.port_picker {
            let label = if en { "Serial port" } else { "串口" };
            form = form.child(
                line()
                    .child(Icon::new(IconId::Uart).size(px(control::INLINE_ICON)))
                    .child(text(label, t.ink))
                    .child(
                        div().flex_1().min_w_0().child(
                            Select::new(picker)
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
                form_grid(panel_grid(ui.workspace_width, "uart").width()),
                cx,
            ));
        }
        if let Some(msg) = self.scan_error.as_ref().or(self.last_error.as_ref()) {
            form = form.child(text(msg.to_owned(), t.danger));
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
        div()
            .id("hardware-form")
            .size_full()
            .overflow_y_scroll()
            .p(px(space::MD))
            .child(form.child(line().justify_end().child(open)))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
