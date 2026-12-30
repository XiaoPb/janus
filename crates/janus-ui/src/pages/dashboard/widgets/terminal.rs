//! A read-only transport chunk log. It never creates a connection, re-decodes
//! data or synthesizes bytes from protocol values. No send path exists here.
use super::*;
use gpui_kit::ScrollHandle;
use janus_services::dashboard::RawRx;

const DISPLAY_ROWS: usize = 64;
const TIMESTAMP_WIDTH: f32 = 88.;
const DIRECTION_WIDTH: f32 = 24.;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub hex: bool,
    pub timestamps: bool,
    pub follow: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            hex: false,
            timestamps: true,
            follow: true,
        }
    }
}
impl Settings {
    pub(crate) fn valid(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Live,
    Paused,
    Stale,
    Disconnected,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Jump {
    board: Uuid,
    revision: u64,
    widget: u32,
    slot: u32,
    target: sources::Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Destination {
    route: crate::Route,
    tab: u64,
    peer: bool,
}

fn route_for_transport(transport: janus_services::TransportType) -> Option<crate::Route> {
    use janus_services::TransportType::*;
    Some(match transport {
        Serial => crate::Route::Uart,
        BleNative | BleAt => crate::Route::Ble,
        Tcp | Udp => crate::Route::Tcp,
        Rtt => crate::Route::Rtt,
        Mqtt => crate::Route::Mqtt,
        CsvReplay => return None,
    })
}

impl Jump {
    fn capture(app: &JanusApp, widget: &Widget) -> Option<Self> {
        let w = &app.dashboard;
        let slot = widget.terminal_slot?;
        let live = w.hub.slots.get(&slot)?;
        let jump = Self {
            board: w.doc.board_id,
            revision: w.revision,
            widget: widget.id,
            slot,
            target: live.target.clone(),
        };
        jump.matches(app).then_some(jump)
    }

    fn matches(&self, app: &JanusApp) -> bool {
        let w = &app.dashboard;
        if app.route != crate::Route::Dashboard
            || w.editing
            || w.busy
            || w.doc.board_id != self.board
            || w.revision != self.revision
            || w.enlarged.is_some_and(|id| id != self.widget)
        {
            return false;
        }
        let Some(c) = w
            .doc
            .get(self.widget)
            .filter(|c| c.kind == Kind::Terminal && c.terminal_slot == Some(self.slot))
        else {
            return false;
        };
        if !w
            .doc
            .sections
            .iter()
            .any(|s| s.id == c.section && !s.collapsed && s.filter.is_none_or(|slot| c.uses(slot)))
        {
            return false;
        }
        let Some(live) = w.hub.slots.get(&self.slot) else {
            return false;
        };
        !live.invalid
            && !live.disconnected
            && live.target == self.target
            && matches!(
                live.terminal_status(w.paused),
                Status::Live | Status::Paused
            )
            && live.terminal_feed().is_some_and(|feed| {
                !feed.is_recording()
                    && feed.raw_supported()
                    && feed.binding() == Some(self.target.binding)
                    && feed.session() == Some(self.target.session)
                    && feed.route() == Some(self.target.route.as_str())
            })
            && sources::Target::read(&app.service, self.target.binding).as_ref()
                == Some(&self.target)
    }

    fn resolve(&self, app: &JanusApp) -> Option<Destination> {
        if !self.matches(app) {
            return None;
        }
        let route = route_for_transport(self.target.binding.transport)?;
        let id = self.target.session.session_id;
        let peer = route == crate::Route::Tcp && app.devices_ui.accepted_tcp_peer(id);
        let tab = if peer {
            app.dashboard_tcp_peer_tab(self.target.session)?
        } else {
            id
        };
        if app.devices_ui.is_modal(route.key())
            || !app
                .tabs_for_route(route, app.language)
                .items
                .iter()
                .any(|(key, _)| *key == tab)
        {
            return None;
        }
        Some(Destination { route, tab, peer })
    }

    fn open(self, app: &mut JanusApp, cx: &mut Context<JanusApp>) {
        let Some(destination) = self.resolve(app) else {
            unavailable(app, cx);
            return;
        };
        let handle = app.session_action_window(destination.route, destination.tab);
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            // A tab can move between windows, a device can close, or the
            // protocol generation can change between click and dispatch.
            // Do not fall back to a new tab, active peer, or new connection.
            let still_current = weak
                .update(cx, |app, _| {
                    self.resolve(app) == Some(destination)
                        && app.session_action_window(destination.route, destination.tab) == handle
                })
                .unwrap_or(false);
            if !still_current {
                let _ = weak.update(cx, unavailable);
                return;
            }
            let applied = handle.update(cx, |_, window, cx| {
                weak.update(cx, |app, cx| {
                    if self.resolve(app) != Some(destination)
                        || app.session_action_window(destination.route, destination.tab) != handle
                    {
                        unavailable(app, cx);
                        return;
                    }
                    if destination.peer
                        && !app.select_dashboard_tcp_peer(self.target.session, destination.tab)
                    {
                        unavailable(app, cx);
                        return;
                    }
                    if handle == app.primary_notice_window() {
                        app.goto(destination.route);
                        app.focus_tab(Some(destination.tab), window, cx);
                    }
                    if app.layout_probe.is_none() {
                        window.activate_window();
                    }
                    cx.notify();
                })
            });
            if applied.is_err() {
                let _ = weak.update(cx, unavailable);
            }
        });
    }
}

fn unavailable(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    use crate::operation_notice::{Notice, NoticeKind};
    let en = app.language == Language::English;
    app.enqueue_notice(Notice::new(
        NoticeKind::Warn,
        word(en, "打开连接", "Open connection"),
        word(
            en,
            "原连接已不可用，请重新绑定来源",
            "Original connection unavailable. Rebind the source.",
        ),
    ));
    cx.notify();
}

pub(in crate::pages::dashboard) fn jump_control(
    app: &JanusApp,
    widget: &Widget,
    cx: &Context<JanusApp>,
) -> Div {
    use crate::components::app_icon::{Icon, IconId};
    use gpui_kit::component::button::ButtonVariants as _;
    let jump = Jump::capture(app, widget);
    let enabled = jump.as_ref().is_some_and(|j| j.resolve(app).is_some());
    let id = widget.id;
    let en = app.language == Language::English;
    let label = if enabled {
        word(en, "打开原连接", "Open source connection")
    } else {
        word(en, "原连接不可用", "Source connection unavailable")
    };
    div()
        .flex_none()
        .debug_selector(move || format!("board-terminal-jump-{id}"))
        .child(
            Button::new(("board-terminal-jump", u64::from(id)))
                .ghost()
                .size(px(control::ICON_COMPACT))
                .p_0()
                .disabled(!enabled)
                .tooltip(label)
                .accessibility_label(label)
                .child(Icon::new(IconId::Tcp).size(px(control::INLINE_ICON)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(jump) = jump.clone() {
                        jump.open(app, cx);
                    }
                    cx.stop_propagation();
                })),
        )
}
// Log text is a chunk preview, not a line decoder. Explicit escapes ensure
// newline, NUL, ESC and direction-control characters do not change UI layout.
fn printable(bytes: &[u8]) -> String {
    let mut text = String::new();
    for ch in String::from_utf8_lossy(bytes).chars() {
        match ch {
            '\r' => text.push_str("\\r"),
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            '\\' => text.push_str("\\\\"),
            ch if ch.is_control()
                || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                use std::fmt::Write;
                let _ = write!(text, "\\u{{{:04X}}}", ch as u32);
            }
            ch => text.push(ch),
        }
    }
    text
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len().saturating_mul(3));
    for (i, byte) in bytes.iter().enumerate() {
        if i != 0 {
            text.push(' ');
        }
        let _ = write!(text, "{byte:02X}");
    }
    text
}

fn payload(raw: &RawRx, settings: &Settings) -> String {
    let mut value = if settings.hex {
        hex(raw.bytes())
    } else {
        printable(raw.bytes())
    };
    if raw.truncated() {
        use std::fmt::Write;
        let _ = write!(value, "  … [{}/{} B]", raw.bytes().len(), raw.original_len);
    }
    value
}

fn line(raw: &RawRx, settings: &Settings, id: u32, t: Tokens) -> Div {
    let mut item = row()
        .items_start()
        .w_full()
        .flex_none()
        .gap(px(space::XS))
        .border_b_1()
        .border_color(rgb(t.line))
        .pb(px(space::XS));
    if settings.timestamps {
        item = item.child(
            hint(crate::pages::terminal::format_timestamp_ms(raw.time_ms), t)
                .w(px(TIMESTAMP_WIDTH))
                .flex_none()
                .truncate(),
        );
    }
    let value = payload(raw, settings);
    let full = value.clone();
    item.child(
        div()
            .w(px(DIRECTION_WIDTH))
            .flex_none()
            .text_color(rgb(t.accent))
            .child("RX"),
    )
    .child(
        div()
            .id(format!("dashboard-terminal-{id}-{}", raw.seq))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(rgb(t.ink))
            .child(value)
            .tooltip(move |win, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(win, cx)
            }),
    )
}

pub(crate) fn render(
    feed: Option<&Feed>,
    settings: &Settings,
    status: Status,
    widget_id: u32,
    t: Tokens,
    en: bool,
    scroll: Option<&ScrollHandle>,
) -> Div {
    let label = match status {
        Status::Live => word(en, "实时", "Live"),
        Status::Paused => word(en, "已暂停", "Paused"),
        Status::Stale => word(en, "数据过期", "Stale"),
        Status::Disconnected => word(en, "已断开", "Disconnected"),
        Status::Missing => word(en, "未绑定", "Not bound"),
    };
    let mut result = stack().size_full().min_w_0().gap(px(space::XS)).child(
        row()
            .w_full()
            .flex_none()
            .justify_between()
            .gap(px(space::XS))
            .child(hint(word(en, "只读 · RX", "Read-only · RX"), t).truncate())
            .child(
                hint(
                    format!(
                        "{} · {label}",
                        if settings.hex {
                            "HEX"
                        } else {
                            word(en, "文本", "Text")
                        }
                    ),
                    t,
                )
                .truncate(),
            ),
    );
    let Some(feed) = feed.filter(|_| status != Status::Missing) else {
        return result.child(
            stack()
                .flex_1()
                .items_center()
                .justify_center()
                .child(hint(label, t)),
        );
    };
    if !feed.raw_supported() {
        return result.child(stack().flex_1().items_center().justify_center().child(hint(
            word(
                en,
                "此来源不支持独立原始接收日志",
                "No exact RX log for this source",
            ),
            t,
        )));
    }
    let mut body = stack()
        .id(("dashboard-terminal-rx", u64::from(widget_id)))
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .overflow_y_scroll()
        .gap(px(space::XS))
        .font_family("monospace")
        .text_size(px(crate::theme::typography::FONT_SIZE_SM));
    if let Some(handle) = scroll {
        body = body.track_scroll(handle);
    }
    let recent: Vec<_> = feed.raw_rows().rev().take(DISPLAY_ROWS).collect();
    if recent.is_empty() {
        body = body.child(hint(word(en, "等待接收数据…", "Waiting for RX…"), t));
    }
    // With a tracked viewport, conventional chronological order and scroll-to-
    // bottom are controlled by the card owner. Without one, newest-first is
    // visible immediately, avoiding an invisible live tail below the fold.
    if settings.follow && scroll.is_none() {
        for raw in &recent {
            body = body.child(line(raw, settings, widget_id, t));
        }
    } else {
        for raw in recent.iter().rev() {
            body = body.child(line(raw, settings, widget_id, t));
        }
    }
    let (received, omitted) = feed.raw_watermark();
    let summary = format!(
        "{}/{} {}{}",
        recent.len(),
        received,
        word(en, "数据块", "chunks"),
        if omitted > 0 {
            format!(" · {omitted} {}", word(en, "已省略", "omitted"))
        } else {
            String::new()
        }
    );
    result = result
        .child(body)
        .child(hint(summary, t).flex_none().truncate());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_is_actual_byte_values_and_text_does_not_execute_control() {
        let bytes = b"A\x00\r\n\t\xFF";
        assert_eq!(hex(bytes), "41 00 0D 0A 09 FF");
        assert_eq!(printable(bytes), "A\\u{0000}\\r\\n\\t\u{fffd}");
        assert_eq!(printable("中\u{202e}".as_bytes()), "中\\u{202E}");
    }
    #[test]
    fn terminal_settings_roundtrip_and_no_unknown_options() {
        let s = Settings::default();
        assert!(s.follow && s.timestamps && !s.hex && s.valid());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        assert!(serde_json::from_str::<Settings>(r#"{"send":true}"#).is_err());
    }
    #[test]
    fn jump_routes_only_to_the_transport_workspace_not_a_plot_or_new_connection() {
        use janus_services::TransportType::*;
        assert_eq!(route_for_transport(Serial), Some(crate::Route::Uart));
        assert_eq!(route_for_transport(BleNative), Some(crate::Route::Ble));
        assert_eq!(route_for_transport(Tcp), Some(crate::Route::Tcp));
        assert_eq!(route_for_transport(Udp), Some(crate::Route::Tcp));
        assert_eq!(route_for_transport(Rtt), Some(crate::Route::Rtt));
        assert_eq!(route_for_transport(CsvReplay), None);
    }

    #[cfg(all(feature = "fixture-driver", debug_assertions))]
    #[gpui_kit::test]
    fn terminal_jump_rejects_closed_rebound_or_missing_existing_ui_target(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::net::TcpListener;
        cx.update(|cx| gpui_kit::init(cx));
        let (app, view) = cx.add_window_view(|win, cx| {
            JanusApp::new(
                win,
                cx,
                janus_services::AppService::new(),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        view.update(|_, cx| {
            app.update(cx, |app, _| {
                app.goto(crate::Route::Dashboard);
                let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                let id = app
                    .service
                    .connect_tcp(listener.local_addr().unwrap())
                    .unwrap();
                let (_peer, _) = listener.accept().unwrap();
                let binding = app
                    .service
                    .unbind_protocol(app.service.stream_binding(id).unwrap())
                    .unwrap();
                let target = sources::Target::read(&app.service, binding).unwrap();
                app.dashboard.editing = true;
                app.dashboard.attach(&app.service, target.clone(), None);
                let widget = app.dashboard.doc.append_terminal(1, 1);
                app.dashboard.finish_edit();
                let jump = Jump::capture(app, app.dashboard.doc.get(widget).unwrap()).unwrap();
                assert!(jump.matches(app));
                assert!(
                    jump.resolve(app).is_none(),
                    "service-only session must not mint a UI tab"
                );
                assert_eq!(app.service.session_key(id), Some(target.session));
                assert_eq!(
                    app.service.live_session(target.session).unwrap().tx_bytes,
                    0
                );
                app.dashboard.revision += 1;
                assert!(!jump.matches(app));
                app.dashboard.revision -= 1;
                assert!(jump.matches(app));
                let rebound = app
                    .service
                    .bind_protocol(binding, "justfloat", 1, None)
                    .unwrap();
                assert_ne!(binding, rebound);
                // Even before the dashboard scheduler refreshes Live, the exact
                // protocol generation has changed. Never navigate through old RX.
                assert!(!jump.matches(app));
                assert!(jump.resolve(app).is_none());
                app.service.disconnect(id).unwrap();
                assert!(!jump.matches(app));
                assert!(jump.resolve(app).is_none());
            })
        });
    }
}
