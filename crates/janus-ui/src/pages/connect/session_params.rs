use super::*;
use janus_services::{
    ConnectParams, Parity, RequestId, SerialLineControl, SerialLineStatus, SessionKey,
    TransportEvent,
};

#[derive(Default)]
pub(super) struct UartLines {
    pub owner: Option<SessionKey>,
    pub pending: Option<(RequestId, Option<SerialLineControl>)>,
    pub failed: bool,
    status: Option<SerialLineStatus>,
    outputs: [bool; 3],
}

impl UartLines {
    pub(super) fn observe(&mut self, key: SessionKey, event: &TransportEvent) -> bool {
        if self.owner != Some(key) {
            return false;
        }
        if matches!(event, TransportEvent::Closed { .. }) {
            *self = Self::default();
            return true;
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
                if result.is_ok() {
                    match command {
                        Some(SerialLineControl::Dtr(v)) => self.outputs[0] = v,
                        Some(SerialLineControl::Rts(v)) => self.outputs[1] = v,
                        Some(SerialLineControl::Break(v)) => self.outputs[2] = v,
                        None => {}
                    }
                }
                true
            }
            _ => false,
        }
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
    let id = s.id;
    let epoch = if inline { s.epoch } else { s.config_epoch };
    let busy = state.pending.is_some() || f.tools.serial_pending.is_some();
    let mut controls = line();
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
    for (index, command) in requests.into_iter().map(Some).chain([None]).enumerate() {
        let label = if index == 3 {
            l("读取线路状态", "Read line status")
        } else if state.outputs[index] {
            clear[index]
        } else {
            labels[index]
        };
        controls = controls.child(
            crate::ui::regular_button(Button::new(format!("uart-line-{id}-{index}")))
                .label(label)
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.uart_line_action(id, epoch, inline, command, w);
                    cx.notify();
                })),
        );
    }
    let mut body = col().child(controls);
    if let Some(status) = state.status {
        body = body.child(text(
            format!(
                "CTS {}  DSR {}  DCD {}  RI {}",
                u8::from(status.cts),
                u8::from(status.dsr),
                u8::from(status.dcd),
                u8::from(status.ri)
            ),
            t.ink,
        ));
    }
    if state.failed {
        body = body.child(text(
            l("串口线路操作失败", "Serial line operation failed"),
            t.danger,
        ));
    }
    body
}

const PARAMETER_LABEL_WIDTH: f32 = 110.;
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
        ],
        ("tcp", _) => vec![
            (l("主机", "Host"), s.profile.host.clone()),
            (l("端口", "Port"), s.profile.port.clone()),
        ],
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
                .disabled(f.tools.serial_pending.is_some())
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.inline_serial_apply(id, epoch, w, cx);
                    cx.notify();
                })),
        );
        if !s.config_error.is_empty() {
            body = body.child(text(tr(en, s.config_error), t.danger));
        }
        return body.child(line_controls(s, f, t, en, true, cx));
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
    if s.kind == "ble"
        && let Some(gatt) = s.network.as_ref().and_then(|link| link.gatt.as_ref())
    {
        body = body
            .child(text(l("下次连接生效", "Next connection"), t.ink_muted))
            .child(gatt.fields(en, false, t, false));
    }
    if s.kind == "tcp"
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
        let busy = f.tools.serial_pending.is_some();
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
            .child(line_controls(s, f, t, en, false, cx));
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
        };
        let fields = rows(&s, Some(&params), true);
        assert_eq!(
            fields.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(),
            ["COM37", "230400", "7", "Even", "2"]
        );
        assert!(rows(&s, None, true).is_empty());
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
