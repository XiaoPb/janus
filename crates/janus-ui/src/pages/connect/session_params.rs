use super::*;
use gpui_kit::component::Selectable;
use janus_services::{
    ConnectParams, Parity, RequestId, SerialLineControl, SerialLineStatus, SessionKey,
    TransportEvent,
};

#[derive(Default)]
pub(super) struct UartLines {
    pub owner: Option<SessionKey>,
    pub pending: Option<(RequestId, Option<SerialLineControl>)>,
    pub failed: bool,
    pub(super) rts_managed: bool,
    status: Option<SerialLineStatus>,
    outputs: [bool; 3],
    shown_outputs: [Option<bool>; 2],
    pub poll_request: Option<RequestId>,
    pub next_poll: Option<Instant>,
}

use janus_core::SerialFlowControl;

impl UartLines {
    pub(super) fn set_flow(&mut self, flow: SerialFlowControl) {
        let managed = flow == SerialFlowControl::RtsCts;
        if self.rts_managed != managed {
            self.rts_managed = managed;
            self.shown_outputs[1] = None;
            self.outputs[1] = false;
        }
    }

    pub(super) fn observe(&mut self, key: SessionKey, event: &TransportEvent) -> bool {
        if self.owner != Some(key) {
            return false;
        }
        if matches!(
            event,
            TransportEvent::Closing | TransportEvent::Closed { .. }
        ) {
            *self = Self::default();
            return true;
        }
        if let TransportEvent::SerialLineSet { control, .. } = event {
            let (index, level) = match control {
                SerialLineControl::Dtr(level) => (0, *level),
                SerialLineControl::Rts(_) if self.rts_managed => return false,
                SerialLineControl::Rts(level) => (1, *level),
                SerialLineControl::Break(_) => return false,
            };
            return self.shown_outputs[index].replace(level) != Some(level);
        }
        match event {
            TransportEvent::SerialLinesRead { request_id, status }
                if self.poll_request == Some(*request_id) =>
            {
                return self.status.replace(*status).as_ref() != Some(status);
            }
            TransportEvent::CommandCompleted { request_id, result }
                if self.poll_request == Some(*request_id) =>
            {
                self.poll_request = None;
                return result.is_err() && self.status.take().is_some();
            }
            _ => {}
        }
        let Some((request, command)) = self.pending else {
            return false;
        };
        match event {
            TransportEvent::SerialLinesRead { request_id, status }
                if *request_id == request && command.is_none() =>
            {
                self.status = Some(*status);
                true
            }
            TransportEvent::CommandCompleted { request_id, result } if *request_id == request => {
                self.pending = None;
                self.failed = result.is_err();
                if result.is_err() && command.is_none() {
                    self.status = None;
                }
                if result.is_ok() {
                    match command {
                        Some(SerialLineControl::Dtr(v)) => self.outputs[0] = v,
                        Some(SerialLineControl::Rts(v)) if !self.rts_managed => self.outputs[1] = v,
                        Some(SerialLineControl::Rts(_)) => {}
                        Some(SerialLineControl::Break(v)) => self.outputs[2] = v,
                        None => {}
                    }
                }
                true
            }
            _ => false,
        }
    }
    /// Optional RFC2217 modem queries may time out on a valid peer. Back off
    /// automatic requests while keeping explicit Read available; unknown is
    /// never displayed as a deasserted input.
    pub(super) fn note_rfc_read_result(&mut self, now: Instant, success: bool) -> bool {
        self.next_poll = Some(
            now + if success {
                Duration::from_millis(500)
            } else {
                Duration::from_secs(5)
            },
        );
        !success && self.status.take().is_some()
    }

    pub(super) fn observe_rfc(
        &mut self,
        key: SessionKey,
        event: &TransportEvent,
        now: Instant,
    ) -> bool {
        let read_completion = if self.owner == Some(key) {
            match event {
                TransportEvent::CommandCompleted { request_id, result }
                    if self.poll_request == Some(*request_id)
                        || self.pending == Some((*request_id, None)) =>
                {
                    Some(result.is_ok())
                }
                _ => None,
            }
        } else {
            None
        };
        let changed = self.observe(key, event);
        if let Some(success) = read_completion {
            changed | self.note_rfc_read_result(now, success)
        } else {
            changed
        }
    }

    pub(super) fn schedule_poll(&mut self, now: Instant, configuring: bool) -> bool {
        if configuring
            || self.pending.is_some()
            || self.poll_request.is_some()
            || self.next_poll.is_some_and(|next| next > now)
        {
            return false;
        }
        self.next_poll = Some(now + Duration::from_millis(500));
        true
    }

    fn indicators(&self, owner: Option<SessionKey>) -> [Option<bool>; 6] {
        let mut values = [None; 6];
        if owner.is_some() && self.owner == owner {
            if let Some(s) = self.status {
                values[..4].copy_from_slice(&[Some(s.cts), Some(s.dsr), Some(s.dcd), Some(s.ri)]);
            }
            values[4..].copy_from_slice(&self.shown_outputs);
        }
        values
    }
}

pub(super) fn uart_modem_indicators(
    state: &UartLines,
    owner: Option<SessionKey>,
    t: Tokens,
    en: bool,
    expanded: bool,
) -> Div {
    let labels = ["CTS", "DSR", "DCD", "RI", "DTR", "RTS"];
    let rts_managed = state.rts_managed;
    let mut items = labels
        .into_iter()
        .zip(state.indicators(owner))
        .enumerate()
        .map(move |(i, (name, state))| {
            let meaning = if i == 5 && rts_managed {
                if en {
                    "Driver-controlled (RTS/CTS)"
                } else {
                    "驱动控制 (RTS/CTS)"
                }
            } else {
                match (state, en) {
                    (Some(true), true) => "Asserted",
                    (Some(false), true) => "Deasserted",
                    (None, true) => "Unavailable",
                    (Some(true), false) => "有效",
                    (Some(false), false) => "无效",
                    (None, false) => "未知",
                }
            };
            let direction = match (i < 4, en) {
                (true, true) => "Input",
                (false, true) => "Output",
                (true, false) => "输入",
                (false, false) => "输出",
            };
            let description = format!("{name} · {direction} · {meaning}");
            let dot = div()
                .size(px(space::SM))
                .flex_shrink_0()
                .rounded(crate::ui::design::corner::FULL)
                .border_1()
                .border_color(rgb(match state {
                    Some(true) => t.accent,
                    Some(false) => t.ink_muted,
                    None => t.line,
                }))
                .when_some(state, |el, high| {
                    el.bg(rgb(if high { t.accent } else { t.surface_hover }))
                });
            div()
                .flex()
                .items_center()
                .id(("uart-modem-signal", i))
                .when(expanded, |el| el.flex_1())
                .gap(px(space::XS))
                .aria_label(description.clone())
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(description.clone()).build(w, cx)
                })
                .child(dot)
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if state == Some(true) {
                            t.accent
                        } else {
                            t.ink_muted
                        }))
                        .child(name),
                )
        });
    if expanded {
        col()
            .gap(px(space::XS))
            .child(line().children(items.by_ref().take(3)))
            .child(line().children(items))
    } else {
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(space::SM))
            .children(items)
    }
}

fn line_controls(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    inline: bool,
    cx: &mut Cx<'_>,
) -> Div {
    use SerialLineControl::{Break, Dtr, Rts};
    let state = &f.tools.uart_lines;
    let rts_managed = f
        .applied_serial
        .as_ref()
        .map(|p| p.flow_control)
        .or_else(|| rfc_line_target(s).map(|(_, flow)| flow))
        == Some(SerialFlowControl::RtsCts);
    let id = s.id;
    let epoch = if inline { s.epoch } else { s.config_epoch };
    let busy = state.pending.is_some() || f.tools.serial_pending.is_some();
    let l = |zh, english| if en { english } else { zh };
    let labels = [
        l("开启 DTR", "Assert DTR"),
        l("开启 RTS", "Assert RTS"),
        l("发送 Break", "Assert Break"),
    ];
    let clear = [
        l("关闭 DTR", "Clear DTR"),
        l("关闭 RTS", "Clear RTS"),
        l("解除 Break", "Clear Break"),
    ];
    let requests = [
        Dtr(!state.outputs[0]),
        Rts(!state.outputs[1]),
        Break(!state.outputs[2]),
    ];
    let short = ["DTR", "RTS", "Break"];
    let buttons = requests
        .into_iter()
        .map(Some)
        .chain([None])
        .enumerate()
        .map(|(index, command)| {
            let managed = index == 1 && rts_managed;
            let pressed = state.outputs.get(index).copied().map(|v| v && !managed);
            let label = if managed {
                l("驱动控制 (RTS/CTS)", "Driver-controlled (RTS/CTS)")
            } else {
                match pressed {
                    Some(true) => clear[index],
                    Some(false) => labels[index],
                    None => l("读取线路状态", "Read line status"),
                }
            };
            let button = crate::ui::regular_button(Button::new(format!("uart-line-{id}-{index}")))
                .disabled(busy || managed)
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.uart_line_action(id, epoch, inline, command, w);
                    cx.notify();
                }));
            let button = button
                .flex_1()
                .min_w_0()
                .p_0()
                .accessibility_label(label)
                .tooltip(label);
            if let Some(active) = pressed {
                button.selected(active).toggled(active).child(
                    div()
                        .text_xs()
                        .when(active && !busy, |label| label.text_color(rgb(t.accent)))
                        .child(short[index]),
                )
            } else {
                button.child(Icon::new(IconId::Retry).size(px(control::INLINE_ICON)))
            }
        });
    let mut body = col().child(
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(space::XS))
            .children(buttons),
    );
    if state.failed {
        body = body.child(text(
            l("串口线路操作失败", "Serial line operation failed"),
            t.danger,
        ));
    }
    body
}

const PARAMETER_LABEL_WIDTH: f32 = 110.;
pub(super) fn rfc_line_target(s: &Session) -> Option<(SessionKey, SerialFlowControl)> {
    if !(s.hardware && s.online && s.kind == "tcp") {
        return None;
    }
    let link = s.network.as_ref().filter(|l| l.rfc2217 && !l.rtt_bridge)?;
    Some((link.session_key(), s.profile.flow_control()?))
}

pub(super) fn available(s: &Session) -> bool {
    s.hardware && matches!(s.kind, "uart" | "tcp")
}

pub(super) fn rows(
    s: &Session,
    serial: Option<&ConnectParams>,
    en: bool,
) -> Vec<(&'static str, String)> {
    let l = |zh, english| if en { english } else { zh };
    match (s.kind, serial) {
        ("uart", Some(p)) => vec![
            (l("串口", "Serial port"), p.port_name.clone()),
            (l("波特率", "Baud rate"), p.baud_rate.to_string()),
            (l("数据位", "Data bits"), p.data_bits.to_string()),
            (
                l("校验位", "Parity"),
                match p.parity {
                    Parity::None => l("无", "None"),
                    Parity::Odd => l("奇", "Odd"),
                    Parity::Even => l("偶", "Even"),
                }
                .to_owned(),
            ),
            (l("停止位", "Stop bits"), p.stop_bits.to_string()),
            (
                l("流控", "Flow control"),
                Profile::flow_label(p.flow_control, en).to_owned(),
            ),
        ],
        ("udp", _) => s
            .network
            .as_ref()
            .and_then(|l| l.udp)
            .map_or_else(Vec::new, |u| {
                vec![
                    (
                        l("\u{672c}\u{5730}\u{5730}\u{5740}", "Local bind"),
                        u.bind.to_string(),
                    ),
                    (
                        l("\u{53d1}\u{9001}\u{76ee}\u{6807}", "Send target"),
                        u.peer
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| l("\u{672a}\u{8bbe}\u{7f6e}", "Not set").into()),
                    ),
                    (
                        l("\u{6a21}\u{5f0f}", "Mode"),
                        if u.fixed {
                            l("\u{56fa}\u{5b9a}\u{5bf9}\u{7aef}", "Fixed peer")
                        } else {
                            l("\u{591a}\u{6e90}\u{76d1}\u{542c}", "Multi-source listener")
                        }
                        .into(),
                    ),
                ]
            }),
        ("tcp", _) => {
            let mut fields = vec![
                (l("主机", "Host"), s.profile.host.clone()),
                (l("端口", "Port"), s.profile.port.clone()),
            ];
            if s.network.as_ref().is_some_and(|link| link.rfc2217)
                && let Some(flow) = s.profile.flow_control()
            {
                fields.push((l("波特率", "Baud rate"), s.profile.baud.clone()));
                fields.push((l("串口参数", "Frame"), s.profile.frame_shorthand()));
                fields.push((
                    l("流控", "Flow control"),
                    Profile::flow_label(flow, en).to_owned(),
                ));
            }
            fields
        }
        _ => vec![],
    }
}

pub(super) fn sidebar(s: &Session, f: &Fields, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
    let l = |zh, english| if en { english } else { zh };
    let mut body = col().gap(px(space::SM)).min_w_0();
    if s.kind == "uart" && s.hardware && s.online {
        body = body
            .children(
                f.applied_serial
                    .as_ref()
                    .map(|p| text(p.port_name.clone(), t.ink)),
            )
            .child(profile_form::session_form(s, f, en, true, cx));
        let (id, epoch) = (s.id, s.epoch);
        body = body.child(
            crate::ui::regular_button(Button::new(("uart-inline-apply", id)))
                .label(l("应用", "Apply"))
                .disabled(f.tools.serial_pending.is_some() || f.tools.uart_lines.pending.is_some())
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.inline_serial_apply(id, epoch, w, cx);
                    cx.notify();
                })),
        );
        if !s.config_error.is_empty() {
            body = body.child(text(tr(en, s.config_error), t.danger));
        }
        let state = &f.tools.uart_lines;
        return body
            .child(uart_modem_indicators(state, state.owner, *t, en, true))
            .child(line_controls(s, f, t, en, true, cx));
    }
    for (label, value) in super::session_sidebar::parameters(s, f, en) {
        if !value.is_empty() {
            body = body.child(
                line()
                    .justify_between()
                    .child(text(label, t.ink_muted))
                    .child(text(value, t.ink).min_w_0()),
            );
        }
    }
    if let Some((key, _)) = rfc_line_target(s) {
        let state = &f.tools.uart_lines;
        body = body
            .child(uart_modem_indicators(state, Some(key), *t, en, true))
            .child(line_controls(s, f, t, en, true, cx));
    }
    if s.kind == "ble"
        && let Some(gatt) = s.network.as_ref().and_then(|link| link.gatt.as_ref())
    {
        body = body
            .child(text(l("下次连接生效", "Next connection"), t.ink_muted))
            .child(gatt.fields(en, false, t, false));
    }
    if s.kind == "tcp"
        && !s.network.as_ref().is_some_and(|link| link.rtt_bridge)
        && let Some(editor) = &f.tcp_next
    {
        let labels = [
            l("主机", "Host"),
            l("端口", "Port"),
            l("超时 (s)", "Timeout (s)"),
        ];
        body = body.child(text(l("下次连接", "Next connection"), t.ink));
        for ((_, state), label) in editor.values.iter().zip(labels) {
            body = body.child(
                col()
                    .gap(px(space::XS))
                    .child(text(label, t.ink_muted))
                    .child(profile_form::parameter_input(state).aria_label(label)),
            );
        }
        let (id, epoch) = (s.id, s.epoch);
        body = body.child(
            crate::ui::regular_button(Button::new(("tcp-sidebar-connect", id)))
                .label(l("新建连接", "New connection"))
                .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                    app.connect_tcp_sidebar(id, epoch, cx)
                })),
        );
    }
    if !s.config_error.is_empty() {
        body = body.child(text(tr(en, s.config_error), t.danger));
    }
    body
}

pub(super) fn render(
    mut card: Div,
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> Div {
    let (id, epoch, kind) = (s.id, s.epoch, s.kind);
    card = card.gap(px(space::MD));
    if kind == "uart" && s.online {
        let busy = f.tools.serial_pending.is_some() || f.tools.uart_lines.pending.is_some();
        card = card
            .max_w(px(PARAMETER_DIALOG_MAX_WIDTH))
            .child(text(
                f.applied_serial
                    .as_ref()
                    .map(|p| p.port_name.clone())
                    .unwrap_or_default(),
                t.ink,
            ))
            .child(profile_form::session_controls(s, f, en, cx))
            .child(line_controls(s, f, t, en, false, cx))
            .child(uart_modem_indicators(
                &f.tools.uart_lines,
                f.tools.uart_lines.owner,
                *t,
                en,
                true,
            ));
        if !s.config_error.is_empty() {
            card = card.child(text(tr(en, s.config_error), t.danger));
        }
        return card.child(
            line()
                .justify_end()
                .child(crate::ui::regular_button(action(
                    s,
                    Action::Dismiss,
                    if en { "Cancel" } else { "取消" },
                    busy,
                    cx,
                )))
                .child(crate::ui::regular_button(action(
                    s,
                    Action::Apply,
                    if en { "Apply" } else { "应用" },
                    busy,
                    cx,
                ))),
        );
    }
    for (label, value) in rows(s, f.applied_serial.as_ref(), en) {
        card = card.child(
            line()
                .child(text(label, t.ink_muted).w(px(PARAMETER_LABEL_WIDTH)))
                .child(text(value, t.ink).min_w_0().flex_1()),
        );
    }
    if let Some((key, _)) = rfc_line_target(s) {
        card = card
            .child(uart_modem_indicators(
                &f.tools.uart_lines,
                Some(key),
                *t,
                en,
                true,
            ))
            .child(line_controls(s, f, t, en, false, cx));
    }
    let setup = Button::new(("next-connection", id))
        .label(match (s.online, en) {
            (true, true) => "Next connection",
            (true, false) => "下次连接",
            (false, true) => "Connection settings",
            (false, false) => "连接参数",
        })
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, window, cx| {
                if app.searching
                    || app.route.key() != kind
                    || !app
                        .devices_ui
                        .can_dismiss_backdrop(id, epoch, Panel::Config)
                {
                    return;
                }
                app.devices_ui
                    .action(id, epoch, Action::Dismiss, window, cx);
                app.focus_tab(None, window, cx);
                cx.notify();
            },
        ));
    card.child(
        line()
            .justify_end()
            .child(crate::ui::regular_button(setup))
            .child(crate::ui::regular_button(action(
                s,
                Action::Dismiss,
                if en { "Done" } else { "完成" },
                false,
                cx,
            ))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn applied_uart_fields_do_not_use_the_draft() {
        let mut s = Session::new(42, "uart", 0);
        assert!(!available(&s));
        s.hardware = true;
        assert!(available(&s));
        s.staged.baud = "9600".into();
        let params = ConnectParams {
            port_name: "COM37".into(),
            baud_rate: 230400,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow_control: SerialFlowControl::RtsCts,
        };
        let fields = rows(&s, Some(&params), true);
        assert_eq!(
            fields.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(),
            ["COM37", "230400", "7", "Even", "2", "RTS/CTS"]
        );
        assert!(rows(&s, None, true).is_empty());
    }
    #[test]
    fn rfc_controls_only_belong_to_live_exact_rfc_client_link() {
        let key = SessionKey {
            session_id: 74,
            epoch: 2,
        };
        let mut s = Session::new(key.session_id, "tcp", 0);
        s.hardware = true;
        s.profile.flow = 1;
        assert!(rfc_line_target(&s).is_none());
        let mut link = crate::pages::connect::workspace::network::Link::new(key, "fixture".into());
        assert!(!link.rfc2217);
        s.network = Some(link);
        assert!(rfc_line_target(&s).is_none());
        link = s.network.take().unwrap();
        link.rfc2217 = true;
        s.network = Some(link);
        assert_eq!(rfc_line_target(&s), Some((key, SerialFlowControl::RtsCts)));
        let fields = rows(&s, None, true);
        assert!(
            fields
                .iter()
                .any(|(name, value)| *name == "Flow control" && value == "RTS/CTS")
        );
        assert!(
            fields
                .iter()
                .any(|(name, value)| *name == "Frame" && value == "8N1")
        );
        s.online = false;
        assert!(rfc_line_target(&s).is_none());
        s.online = true;
        s.network.as_mut().unwrap().rtt_bridge = true;
        assert!(rfc_line_target(&s).is_none());
    }

    #[test]
    fn tcp_keeps_last_applied_endpoint_across_disconnect() {
        let mut s = Session::new(74, "tcp", 0);
        s.hardware = true;
        s.profile.host = "::1".into();
        s.profile.port = "4567".into();
        s.staged.port = "1234".into();
        let fields = rows(&s, None, true);
        assert_eq!(
            fields,
            vec![("Host", "::1".into()), ("Port", "4567".into())]
        );
        s.lost();
        assert!(available(&s));
        assert_eq!(rows(&s, None, true), fields);
    }
}

#[cfg(test)]
mod line_control_tests {
    use super::*;

    #[test]
    fn modem_indicators_poll_at_most_twice_per_second_and_ignore_unchanged_or_stale_events() {
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let stale = SessionKey { epoch: 1, ..key };
        let mut state = UartLines {
            owner: Some(key),
            ..Default::default()
        };
        let now = Instant::now();
        assert_eq!(state.indicators(Some(key)), [None; 6]);
        assert!(!state.schedule_poll(now, true));
        assert!(state.schedule_poll(now, false));
        assert!(!state.schedule_poll(now + Duration::from_millis(499), false));
        state.poll_request = Some(9);
        assert!(!state.schedule_poll(now + Duration::from_secs(2), false));
        let input = TransportEvent::SerialLinesRead {
            request_id: 9,
            status: SerialLineStatus {
                cts: true,
                dsr: false,
                dcd: true,
                ri: false,
            },
        };
        let completion = TransportEvent::CommandCompleted {
            request_id: 9,
            result: Ok(()),
        };
        assert!(!state.observe(stale, &input));
        assert!(state.observe(key, &input));
        assert!(!state.observe(key, &input));
        assert!(!state.observe(key, &completion));
        assert_eq!(
            state.indicators(Some(key)),
            [Some(true), Some(false), Some(true), Some(false), None, None]
        );
        assert!(state.schedule_poll(now + Duration::from_millis(500), false));
        state.poll_request = Some(10);
        let error = TransportEvent::CommandCompleted {
            request_id: 10,
            result: Err(janus_transports::TransportError::Unsupported),
        };
        assert!(state.observe(key, &error));
        assert_eq!(state.indicators(Some(key)), [None; 6]);
    }

    #[test]
    fn rfc_optional_modem_query_failure_backs_off_and_explicit_read_recovers() {
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let stale = SessionKey { epoch: 1, ..key };
        let now = Instant::now();
        let failed_at = now + Duration::from_secs(1);
        let mut state = UartLines {
            owner: Some(key),
            ..Default::default()
        };
        assert!(state.schedule_poll(now, false));
        state.poll_request = Some(9);
        let status = SerialLineStatus {
            cts: true,
            dsr: false,
            dcd: true,
            ri: false,
        };
        let input = TransportEvent::SerialLinesRead {
            request_id: 9,
            status,
        };
        assert!(state.observe_rfc(key, &input, now));
        let err = TransportEvent::CommandCompleted {
            request_id: 9,
            result: Err(janus_transports::TransportError::Unsupported),
        };
        assert!(!state.observe_rfc(stale, &err, failed_at));
        assert_eq!(state.poll_request, Some(9));
        assert!(state.observe_rfc(key, &err, failed_at));
        assert_eq!(state.indicators(Some(key)), [None; 6]);
        assert!(!state.schedule_poll(failed_at + Duration::from_millis(4999), false));
        // Explicit Read does not consult the automatic polling deadline.
        let manual_at = failed_at + Duration::from_secs(1);
        state.pending = Some((10, None));
        assert!(state.observe_rfc(
            key,
            &TransportEvent::SerialLinesRead {
                request_id: 10,
                status
            },
            manual_at
        ));
        let ok = TransportEvent::CommandCompleted {
            request_id: 10,
            result: Ok(()),
        };
        assert!(state.observe_rfc(key, &ok, manual_at));
        assert!(!state.schedule_poll(manual_at + Duration::from_millis(499), false));
        assert!(state.schedule_poll(manual_at + Duration::from_millis(500), false));
        assert_eq!(state.indicators(Some(key))[0], Some(true));
    }

    #[test]
    fn modem_outputs_report_only_acknowledged_controls_and_never_change_manual_toggles() {
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let stale = SessionKey { epoch: 1, ..key };
        let mut state = UartLines {
            owner: Some(key),
            ..Default::default()
        };
        let dtr = TransportEvent::SerialLineSet {
            request_id: 42,
            control: SerialLineControl::Dtr(true),
        };
        assert!(!state.observe(stale, &dtr));
        assert!(state.observe(key, &dtr));
        assert!(!state.observe(key, &dtr));
        assert!(!state.outputs[0]);
        assert_eq!(
            state.indicators(Some(key)),
            [None, None, None, None, Some(true), None]
        );
        assert_eq!(state.indicators(Some(stale)), [None; 6]);
        assert!(state.observe(key, &TransportEvent::Closing));
        assert_eq!(state.indicators(Some(key)), [None; 6]);
    }

    #[test]
    fn managed_rts_never_displays_or_accepts_old_manual_level() {
        let key = SessionKey {
            session_id: 7,
            epoch: 1,
        };
        let mut state = UartLines {
            owner: Some(key),
            outputs: [false, true, false],
            shown_outputs: [Some(true), Some(true)],
            ..Default::default()
        };
        state.set_flow(SerialFlowControl::RtsCts);
        assert!(state.rts_managed);
        assert_eq!(state.indicators(Some(key))[5], None);
        assert!(!state.observe(
            key,
            &TransportEvent::SerialLineSet {
                request_id: 5,
                control: SerialLineControl::Rts(true)
            }
        ));
        assert_eq!(state.indicators(Some(key))[5], None);
        state.set_flow(SerialFlowControl::XonXoff);
        assert!(!state.rts_managed);
        assert_eq!(state.indicators(Some(key))[5], None);
        assert!(!state.outputs[1]);
        assert_eq!(state.indicators(Some(key))[4], Some(true));
    }

    #[test]
    fn line_control_requires_matching_session_epoch_and_request() {
        let key = SessionKey {
            session_id: 9,
            epoch: 17,
        };
        let old = SessionKey { epoch: 16, ..key };
        let mut target = UartLines {
            owner: Some(key),
            pending: Some((2, Some(SerialLineControl::Rts(true)))),
            ..Default::default()
        };
        let completion = |request_id| TransportEvent::CommandCompleted {
            request_id,
            result: Ok(()),
        };
        assert!(!target.observe(old, &completion(2)));
        assert!(!target.observe(key, &completion(1)));
        assert!(!target.outputs[1]);
        assert!(target.observe(key, &completion(2)));
        assert!(target.outputs[1]);
        assert!(target.pending.is_none());
        assert!(target.observe(
            key,
            &TransportEvent::Closed {
                reason: String::new()
            }
        ));
        assert!(!target.outputs[1]);
    }
}
