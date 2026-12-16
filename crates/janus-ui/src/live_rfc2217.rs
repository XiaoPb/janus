use super::*;
use janus_services::{ConnectParams, Parity};

fn framing(p: &Profile) -> Option<ConnectParams> {
    Some(ConnectParams {
        port_name: String::new(),
        baud_rate: p.baud.trim().parse::<u32>().ok().filter(|&n| n > 0)?,
        data_bits: (5..=8).contains(&p.bits).then_some(p.bits)?,
        parity: *[Parity::None, Parity::Even, Parity::Odd].get(p.parity)?,
        stop_bits: *[1, 2].get(p.stop)?,
    })
}

pub(super) struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
    baud: Entity<InputState>,
    data: u8,
    parity: usize,
    stop: usize,
}
impl Draft {
    pub(super) fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut input = |value| cx.new(|cx| InputState::new(w, cx).default_value(value));
        Self {
            host: input("127.0.0.1"),
            port: input("2217"),
            baud: input("115200"),
            data: 8,
            parity: 0,
            stop: 0,
        }
    }
    pub(super) fn profile(&self, cx: &Cx<'_>) -> Profile {
        let mut p = Profile::sample("tcp", 0);
        p.host = self.host.read(cx).value().trim().into();
        p.port = self.port.read(cx).value().trim().into();
        p.baud = self.baud.read(cx).value().trim().into();
        p.bits = self.data;
        p.parity = self.parity;
        p.stop = self.stop;
        p
    }
}

pub(super) fn target(p: &Profile) -> Result<NetworkTarget, String> {
    let NetworkTarget::TcpHost { host, port } = super::target("tcp", p, "", false)? else {
        unreachable!()
    };
    Ok(NetworkTarget::Rfc2217 {
        host,
        port,
        serial: framing(p).ok_or_else(|| "Invalid serial framing".to_string())?,
    })
}

pub(super) fn client_form(app: &JanusApp, t: Tokens, cx: &mut Cx<'_>) -> Div {
    let en = app.language == Language::English;
    let l = |zh, en_text| if en { en_text } else { zh };
    let Some(net) = &app.devices_ui.network else {
        return div();
    };
    let Some(d) = &net.rfc_client else {
        return div();
    };
    let field = |name: &'static str, input: &Entity<InputState>| {
        col()
            .flex_1()
            .min_w_0()
            .child(text(name, t.ink))
            .child(crate::ui::regular_input(input).aria_label(name))
    };
    let pick =
        |idx, caption: &'static str, value, options: Vec<(usize, String)>, cx: &mut Cx<'_>| {
            let mut field = col().flex_1().min_w_0().child(text(caption, t.ink));
            field = field.child(crate::pages::choice::select(
                format!("rfc-2217-{idx}"),
                caption,
                caption,
                Some(value),
                options,
                move |app, value, _, cx| {
                    if let Some(d) = app
                        .devices_ui
                        .network
                        .as_mut()
                        .and_then(|n| n.rfc_client.as_mut())
                    {
                        match idx {
                            0 => d.data = value as u8,
                            1 => d.parity = value,
                            _ => d.stop = value,
                        }
                        cx.notify();
                    }
                },
                cx,
            ));
            field
        };
    let digits =
        |values: std::ops::RangeInclusive<usize>| values.map(|v| (v, v.to_string())).collect();
    col()
        .p(px(space::MD))
        .gap(px(space::MD))
        .rounded(crate::ui::design::corner::LG)
        .bg(rgb(t.surface))
        .child(
            div()
                .flex()
                .gap(px(space::MD))
                .child(field(l("主机", "Host"), &d.host))
                .child(field(l("端口", "Port"), &d.port)),
        )
        .child(
            div()
                .flex()
                .gap(px(space::MD))
                .child(field(l("波特率", "Baud rate"), &d.baud))
                .child(pick(
                    0,
                    l("数据位", "Data bits"),
                    d.data as usize,
                    digits(5..=8),
                    cx,
                )),
        )
        .child(
            div()
                .flex()
                .gap(px(space::MD))
                .child(pick(
                    1,
                    l("校验位", "Parity"),
                    d.parity,
                    [l("无", "None"), l("偶", "Even"), l("奇", "Odd")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, s)| (i, s.to_owned()))
                        .collect(),
                    cx,
                ))
                .child(pick(
                    2,
                    l("停止位", "Stop bits"),
                    d.stop,
                    vec![(0, "1".into()), (1, "2".into())],
                    cx,
                )),
        )
        .child(text(
            l(
                "无加密或认证，仅用于可信网络或 VPN",
                "No encryption or authentication. Use a trusted network or VPN.",
            ),
            t.ink_muted,
        ))
        .child(
            div().flex().justify_end().child(
                crate::ui::regular_button(Button::new("rfc-connect"))
                    .label(l("连接", "Connect"))
                    .primary()
                    .disabled(net.busy.contains(&Route::Tcp))
                    .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                        app.connect_network(Route::Tcp, false, cx)
                    })),
            ),
        )
}

#[test]
fn rfc2217_never_substitutes_invalid_framing() {
    let mut p = Profile::sample("tcp", 0);
    p.baud = "57600".into();
    p.bits = 7;
    p.parity = 1;
    p.stop = 1;
    let params = framing(&p).unwrap();
    assert_eq!(
        (params.baud_rate, params.data_bits, params.stop_bits),
        (57600, 7, 2)
    );
    p.host = "::1".into();
    p.port = "2217".into();
    assert!(
        matches!(target(&p).unwrap(), NetworkTarget::Rfc2217 {host, port:2217, serial}
        if host=="::1" && serial.parity==Parity::Even)
    );
    p.bits = 9;
    assert!(framing(&p).is_none());
    assert!(target(&p).is_err());
}
