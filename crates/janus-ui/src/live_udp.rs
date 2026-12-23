//! Local UDP bind form. Numeric endpoints only; no implicit learned destination.
use super::*;
use janus_services::UdpConfig;
use std::net::SocketAddr;

#[test]
fn udp_draft_fixed_and_listener_endpoints_are_distinct() {
    let fixed = config("127.0.0.1:0", "127.0.0.1:1234", true).unwrap();
    assert_eq!(fixed.bind.port(), 0);
    assert!(fixed.receive_from_peer_only);
    assert!(config("127.0.0.1:0", "", true).is_none());
    assert!(config("127.0.0.1:0", "", false).unwrap().peer.is_none());
    assert!(
        !config("127.0.0.1:0", "127.0.0.1:1234", false)
            .unwrap()
            .receive_from_peer_only
    );
    for peer in [
        "localhost:1234",
        "[::1]:1234",
        "127.0.0.1:0",
        "255.255.255.255:1",
        "224.0.0.1:1",
        "0.0.0.0:1",
    ] {
        assert!(config("127.0.0.1:0", peer, false).is_none(), "{peer}");
    }
}

pub(super) fn config(bind: &str, peer: &str, fixed: bool) -> Option<UdpConfig> {
    let bind: SocketAddr = bind.trim().parse().ok()?;
    let peer = if peer.trim().is_empty() {
        None
    } else {
        Some(peer.trim().parse::<SocketAddr>().ok()?)
    };
    let c = UdpConfig {
        bind,
        peer,
        receive_from_peer_only: fixed,
    };
    c.validate().ok()?;
    Some(c)
}

#[derive(Clone, Copy, Debug)]
pub(in crate::pages::connect::workspace) struct Applied {
    pub bind: SocketAddr,
    pub peer: Option<SocketAddr>,
    pub fixed: bool,
}

pub(super) struct Draft {
    bind: Entity<InputState>,
    peer: Entity<InputState>,
    fixed: bool,
}
impl Draft {
    pub(super) fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        Self {
            bind: cx.new(|cx| InputState::new(w, cx).default_value("127.0.0.1:0")),
            peer: cx.new(|cx| InputState::new(w, cx)),
            fixed: false,
        }
    }
    pub(super) fn config(&self, cx: &Cx<'_>) -> Option<UdpConfig> {
        config(
            &self.bind.read(cx).value(),
            &self.peer.read(cx).value(),
            self.fixed,
        )
    }
    pub(super) fn select(&mut self, record: history::Udp, w: &mut Window, cx: &mut Cx<'_>) {
        self.fixed = record.fixed;
        self.bind.update(cx, |state, cx| {
            state.set_value(record.bind.to_string(), w, cx)
        });
        self.peer.update(cx, |state, cx| {
            state.set_value(
                record.peer.map(|v| v.to_string()).unwrap_or_default(),
                w,
                cx,
            )
        });
    }
}

pub(super) fn form(app: &JanusApp, t: Tokens, cx: &mut Cx<'_>) -> Div {
    let en = app.language == Language::English;
    let l = |zh, english| if en { english } else { zh };
    let Some(net) = &app.devices_ui.network else {
        return div();
    };
    let Some(draft) = &net.udp else {
        return div();
    };
    let busy = net.busy.contains(&Route::Tcp);
    let mut body = col().gap(px(space::SM));
    if net.history.as_ref().is_some_and(|h| h.udp_error) {
        body = body.child(text(history::unavailable(en), t.danger));
    }
    if let Some(notice) = net.errors.get(&Route::Tcp) {
        body = body.child(text(notice.localized(en).to_owned(), t.danger));
    }
    if let Some(records) = net
        .history
        .as_ref()
        .map(|h| &h.udp)
        .filter(|r| !r.is_empty())
    {
        body = body.child(crate::pages::choice::select(
            "udp-history",
            l("\u{8fde}\u{63a5}\u{8bb0}\u{5f55}", "Connection history"),
            l("\u{8fde}\u{63a5}\u{8bb0}\u{5f55}", "Connection history"),
            None,
            records.iter().map(|r| (r.clone(), r.caption())).collect(),
            move |app, record, w, cx| {
                if app.route == Route::Tcp
                    && app.devices_ui.active_tab("tcp").is_none()
                    && let Some(net) = app.devices_ui.network.as_mut().filter(|net| {
                        net.tcp_server.udp_selected() && !net.busy.contains(&Route::Tcp)
                    })
                    && let Some(d) = &mut net.udp
                {
                    d.select(record, w, cx);
                    cx.notify();
                }
            },
            cx,
        ));
    }
    let mode = l("\u{6a21}\u{5f0f}", "Mode");
    body = body.child(crate::pages::choice::select(
        "udp-mode",
        mode,
        mode,
        Some(draft.fixed),
        vec![
            (
                false,
                l("\u{591a}\u{6e90}\u{76d1}\u{542c}", "Multi-source listener").into(),
            ),
            (
                true,
                l("\u{56fa}\u{5b9a}\u{5bf9}\u{7aef}", "Fixed peer").into(),
            ),
        ],
        move |app, fixed, _, cx| {
            if app.route == Route::Tcp
                && app.devices_ui.active_tab("tcp").is_none()
                && let Some(net) =
                    app.devices_ui.network.as_mut().filter(|net| {
                        net.tcp_server.udp_selected() && !net.busy.contains(&Route::Tcp)
                    })
                && let Some(d) = &mut net.udp
            {
                d.fixed = fixed;
                cx.notify();
            }
        },
        cx,
    ));
    let field = |label: &'static str, state: &Entity<InputState>| {
        col()
            .flex_1()
            .min_w_0()
            .child(text(label, t.ink_muted))
            .child(crate::ui::regular_input(state).aria_label(label))
    };
    body.child(field(
        l(
            "\u{672c}\u{5730}\u{5730}\u{5740}",
            "Local bind (IP:port, 0 = auto)",
        ),
        &draft.bind,
    ))
    .child(field(
        if draft.fixed {
            l("\u{56fa}\u{5b9a}\u{5bf9}\u{7aef}", "Fixed peer (IP:port)")
        } else {
            l(
                "\u{53d1}\u{9001}\u{76ee}\u{6807}\u{ff08}\u{53ef}\u{9009}\u{ff09}",
                "Send target (optional IP:port)",
            )
        },
        &draft.peer,
    ))
    .child(
        crate::ui::regular_button(Button::new("udp-bind"))
            .label(if busy {
                l("\u{7ed1}\u{5b9a}\u{4e2d}", "Binding")
            } else {
                l("\u{7ed1}\u{5b9a}", "Bind")
            })
            .primary()
            .disabled(busy)
            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                app.connect_network(Route::Tcp, false, cx)
            })),
    )
}
