//! Device-local editing; only Apply publishes a new stream generation.
use super::*;

use gpui_kit::{Anchor, AnyElement, IntoElement, component::popover::Popover};

fn monitor_binding(app: &JanusApp, b: StreamBinding) -> bool {
    (b.protocol.id == "ble-gatt" && app.service.standard_gatt_binding(b.device_id) == Some(b))
        || (b.protocol.id == "modbus-read"
            && app.service.modbus_read_binding(b.device_id) == Some(b))
        || (b.transport == janus_services::TransportType::Mqtt
            && app.service.mqtt_dashboard_binding(b.device_id) == Some(b))
}

pub(super) fn monitor_controls(
    app: &JanusApp,
    b: StreamBinding,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let id = b.device_id;
    stack()
        .gap(px(space::SM))
        .child(hint(
            wf(
                app.language,
                if b.transport == janus_services::TransportType::Mqtt {
                    "MQTT 主题解析"
                } else if b.protocol.id == "modbus-read" {
                    "Modbus 读取"
                } else {
                    "标准 GATT（只读）"
                },
                if b.transport == janus_services::TransportType::Mqtt {
                    "MQTT Topic Decoder"
                } else if b.protocol.id == "modbus-read" {
                    "Modbus Read"
                } else {
                    "Standard GATT (read-only)"
                },
            ),
            t,
        ))
        .child(
            regular_button(Button::new(("ble-gatt-decoded", id)))
                .label(wf(
                    app.language,
                    "解析与 CSV 录制",
                    "Decoded data & CSV recording",
                ))
                .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                    if app.binding_open(b) && monitor_binding(app, b) {
                        app.goto(Route::Protocols);
                        workspace::open_after_binding(app, b, window, cx);
                        cx.notify();
                    }
                })),
        )
        .child(
            regular_button(Button::new(("ble-gatt-plot", id)))
                .label(wf(app.language, "实时绘图", "Live plot"))
                .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                    if app.binding_open(b) && monitor_binding(app, b) {
                        app.open_device_waveform_window(b, window, cx);
                        cx.notify();
                    }
                })),
        )
}

fn waveform_supported(id: &str) -> bool {
    !matches!(id, "raw" | "rpc")
}

pub(super) struct Popup {
    epoch: u64,
    binding: StreamBinding,
    previous: Option<Draft>,
}

pub(crate) fn waveform_action(
    app: &JanusApp,
    id: u64,
    epoch: u64,
    trigger: Button,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let Some(b) = app
        .service
        .stream_binding(id)
        .ok()
        .filter(|b| app.waveform_session_current(id, epoch) && app.binding_open(*b))
    else {
        return trigger.disabled(true).into_any_element();
    };
    if monitor_binding(app, b) {
        return trigger
            .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                if app.waveform_session_current(id, epoch)
                    && app.binding_open(b)
                    && monitor_binding(app, b)
                {
                    app.open_device_waveform_window(b, window, cx);
                    cx.notify();
                }
            }))
            .into_any_element();
    }
    let open = app
        .protocol_panel
        .live
        .popups
        .get(&id)
        .is_some_and(|p| p.binding == b && p.epoch == epoch);
    let mut popup = Popover::new(format!("wave-protocol-{id}-{epoch}"))
        .anchor(Anchor::TopRight)
        .trigger(trigger)
        .open(open)
        .on_open_change(JanusApp::window_listener(
            cx,
            move |app, show: &bool, w, cx| {
                if !app.waveform_session_current(id, epoch) || !app.binding_open(b) {
                    return;
                }
                let e = &mut app.protocol_panel.live;
                if *show {
                    if e.popups.contains_key(&id) {
                        return;
                    }
                    let previous = e.sidebars.remove(&id).filter(|d| d.binding == b);
                    e.popups.insert(
                        id,
                        Popup {
                            epoch,
                            binding: b,
                            previous,
                        },
                    );
                    let protocol = if !waveform_supported(b.protocol.id) {
                        "wave-text"
                    } else {
                        b.protocol.id
                    };
                    choose(app, b, protocol, w, cx);
                } else if e
                    .popups
                    .get(&id)
                    .is_some_and(|p| p.binding == b && p.epoch == epoch)
                {
                    cancel_popup(e, id);
                    cx.notify();
                }
            },
        ));
    if open {
        popup = popup.child(
            div()
                .w(px(FIELD_MAX_WIDTH))
                .child(protocol_sidebar(app, id, t, cx)),
        );
    }
    popup.into_any_element()
}

fn cancel_popup(e: &mut Editor, id: u64) {
    e.sidebars.remove(&id);
    if let Some(previous) = e.popups.remove(&id).and_then(|p| p.previous) {
        e.sidebars.insert(id, previous);
    }
}

pub(super) struct Draft {
    binding: StreamBinding,
    id: &'static str,
    pattern: Entity<InputState>,
    mapping: Entity<InputState>,
    prefix: Prefix,
    named: bool,
    parameter: Entity<InputState>,
    paths: Option<[janus_services::ble::Path; 2]>,
}

pub(crate) fn applied_protocol_name(app: &JanusApp, device_id: u64) -> Option<&'static str> {
    let b = app.service.stream_binding(device_id).ok()?;
    if b.protocol.id == "raw" || !app.binding_open(b) {
        return None;
    }
    Some(protocol_display_name(b.protocol, app.language))
}

fn choose(
    app: &mut JanusApp,
    b: StreamBinding,
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !app.binding_open(b) || monitor_binding(app, b) {
        return;
    }
    let e = &mut app.protocol_panel.live;
    let (pattern, mapping, options) = e
        .applied
        .get(&b.device_id)
        .filter(|(old, _, _, _)| *old == b && id == b.protocol.id)
        .map_or_else(
            || {
                let (p, m) = defaults(id);
                (p, m, Options::default())
            },
            |(_, p, m, opts)| (p.clone(), m.clone(), opts.clone()),
        );
    let paths = e
        .sidebars
        .get(&b.device_id)
        .filter(|d| d.binding == b)
        .and_then(|d| d.paths)
        .or_else(|| app.service.protocol_ble_paths(b));
    let mut input = |value: String| {
        let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
        cx.subscribe(&state, move |app, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && app
                    .protocol_panel
                    .live
                    .sidebars
                    .get(&b.device_id)
                    .is_some_and(|d| d.binding == b)
            {
                cx.notify();
            }
        })
        .detach();
        state
    };
    e.sidebars.insert(
        b.device_id,
        Draft {
            binding: b,
            id,
            pattern: input(pattern),
            mapping: input(mapping),
            prefix: options.prefix,
            named: options.named,
            parameter: input(options.parameter),
            paths,
        },
    );
    cx.notify();
}

pub(super) fn change_route(
    app: &mut JanusApp,
    b: StreamBinding,
    index: usize,
    path: janus_services::ble::Path,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !app.binding_open(b) || monitor_binding(app, b) {
        return;
    }
    if !app
        .protocol_panel
        .live
        .sidebars
        .get(&b.device_id)
        .is_some_and(|d| d.binding == b)
    {
        choose(
            app,
            b,
            if b.protocol.id == "raw" {
                "plain-text"
            } else {
                b.protocol.id
            },
            window,
            cx,
        );
    }
    if let Some(paths) = app
        .protocol_panel
        .live
        .sidebars
        .get_mut(&b.device_id)
        .and_then(|d| d.paths.as_mut())
    {
        paths[index] = path;
        cx.notify();
    }
}
impl Draft {
    fn options(&self, cx: &Context<JanusApp>) -> Options {
        Options {
            named: self.named,
            prefix: self.prefix,
            parameter: self.parameter.read(cx).value().to_string(),
        }
    }
    fn request(&self, cx: &Context<JanusApp>) -> BindingRequest<'static> {
        BindingRequest {
            id: self.id,
            pattern: self.pattern.read(cx).value().to_string(),
            mapping: self.mapping.read(cx).value().to_string(),
            options: self.options(cx),
            paths: self.paths,
            declaration: None,
        }
    }
}
fn unchanged(app: &JanusApp, b: StreamBinding, d: &Draft, cx: &Context<JanusApp>) -> bool {
    d.id == b.protocol.id
        && d.paths == app.service.protocol_ble_paths(b)
        && app
            .protocol_panel
            .live
            .applied
            .get(&b.device_id)
            .is_some_and(|(old, pattern, mapping, options)| {
                *old == b
                    && d.pattern.read(cx).value().as_ref() == pattern.as_str()
                    && d.mapping.read(cx).value().as_ref() == mapping.as_str()
                    && &d.options(cx) == options
            })
}

fn apply(app: &mut JanusApp, b: StreamBinding, window: &mut Window, cx: &mut Context<JanusApp>) {
    if !app.binding_open(b) || monitor_binding(app, b) {
        return;
    }
    let draft = app
        .protocol_panel
        .live
        .sidebars
        .get(&b.device_id)
        .filter(|d| d.binding == b);
    let Some(d) = draft else {
        if waveform_supported(b.protocol.id)
            && !app.protocol_panel.live.popups.contains_key(&b.device_id)
        {
            app.open_device_waveform_window(b, window, cx);
            cx.notify();
        }
        return;
    };
    if let Some(p) = app.protocol_panel.live.popups.get(&b.device_id)
        && (p.binding != b || !app.waveform_session_current(b.device_id, p.epoch))
    {
        return;
    }
    if unchanged(app, b, d, cx) {
        if !waveform_supported(b.protocol.id) || app.open_device_waveform_window(b, window, cx) {
            cancel_popup(&mut app.protocol_panel.live, b.device_id);
        }
        cx.notify();
        return;
    }
    let request = d.request(cx);
    match request.bind(&mut app.service, b, false) {
        Ok(next) => {
            let popup = app.protocol_panel.live.popups.remove(&b.device_id);
            app.finish_protocol_binding(
                next,
                false,
                Some((request.pattern, request.mapping, request.options)),
                window,
                cx,
            );
            if waveform_supported(next.protocol.id)
                && !app.open_device_waveform_window(next, window, cx)
                && let Some(mut popup) = popup
            {
                // Binding succeeded; allow retry without restarting capture.
                popup.binding = next;
                popup.previous = None;
                app.protocol_panel.live.popups.insert(next.device_id, popup);
                choose(app, next, next.protocol.id, window, cx);
            }
        }
        Err(_) => protocol_operation_error(
            app,
            window.window_handle(),
            Notice::Apply.label(app.language),
        ),
    }
    cx.notify();
}
pub(crate) fn protocol_sidebar(
    app: &JanusApp,
    device_id: u64,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let Ok(b) = app.service.stream_binding(device_id) else {
        return div();
    };
    if !app.binding_open(b) {
        return div();
    }
    if monitor_binding(app, b) {
        return stack()
            .child(heading(wf(app.language, "协议", "Protocol")))
            .child(monitor_controls(app, b, t, cx));
    }
    let draft = app
        .protocol_panel
        .live
        .sidebars
        .get(&device_id)
        .filter(|d| d.binding == b);
    let popup = app.protocol_panel.live.popups.contains_key(&device_id);
    let label = wf(app.language, "协议", "Protocol");
    let mut card = stack().child(heading(label)).child(select(
        format!("sidebar-protocol-{device_id}"),
        label,
        applied_protocol_name(app, device_id).unwrap_or(label),
        draft.map(|d| d.id),
        protocol_choices(app)
            .into_iter()
            .filter(|(id, _)| !popup || waveform_supported(id))
            .filter(|(id, _)| {
                b.transport != janus_services::TransportType::Udp
                    || janus_services::MessageProtocol::supports(id)
            })
            .map(|(id, name)| (id, name.to_owned()))
            .collect(),
        move |app, id, w, cx| choose(app, b, id, w, cx),
        cx,
    ));
    let paths = draft
        .and_then(|d| d.paths)
        .or_else(|| app.service.protocol_ble_paths(b));
    if let Some(paths) = paths {
        card = card.child(route_controls(app, b, paths, true, t, cx));
    }
    if let Some(d) = draft
        && let Some(form) = simple_schema::builtin(d.id)
    {
        card = card.child(advanced::controls(
            workspace::simple::fields(form, &d.pattern, &d.mapping, d.named, app.language, t),
            d.id,
            "sidebar",
            d.named,
            d.prefix,
            &d.parameter,
            app.language,
            t,
            cx,
            move |app, named| {
                if let Some(d) = app
                    .protocol_panel
                    .live
                    .sidebars
                    .get_mut(&b.device_id)
                    .filter(|d| d.binding == b)
                {
                    d.named = named;
                }
            },
            move |app, prefix| {
                if let Some(d) = app
                    .protocol_panel
                    .live
                    .sidebars
                    .get_mut(&b.device_id)
                    .filter(|d| d.binding == b)
                {
                    d.prefix = prefix;
                }
            },
        ));
    }
    let capture = app.service.protocol_csv_status(b);
    let idle = capture.as_ref().is_none_or(|status| status.finished);
    let reuse = draft.is_some_and(|d| unchanged(app, b, d, cx));
    if !idle && draft.is_some() && !reuse {
        card = card.child(
            regular_button(Button::new(("sidebar-stop-csv", device_id)))
                .label(wf(app.language, "停止录制", "Stop recording"))
                .disabled(!capture.is_some_and(|s| s.active))
                .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                    if app.binding_open(b) {
                        if app.service.stop_protocol_csv(b).is_err() {
                            protocol_operation_error(
                                app,
                                window.window_handle(),
                                wf(
                                    app.language,
                                    "无法停止 CSV 录制",
                                    "Cannot stop CSV recording",
                                ),
                            );
                        }
                        cx.notify();
                    }
                })),
        );
    }
    let enabled = (draft.is_some() && (idle || reuse)
        || !popup && draft.is_none() && waveform_supported(b.protocol.id))
        && (b.transport != janus_services::TransportType::BleNative || paths.is_some());
    let draft_id = draft.map(|d| d.pattern.entity_id());
    let card = card.child(
        regular_button(Button::new(("sidebar-apply", device_id)))
            .primary()
            .label(if popup {
                wf(app.language, "保存", "Save")
            } else {
                wf(app.language, "应用绑定", "Apply")
            })
            .disabled(!enabled)
            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                let e = &app.protocol_panel.live;
                if popup == e.popups.contains_key(&device_id)
                    && draft_id == e.sidebars.get(&device_id).map(|d| d.pattern.entity_id())
                {
                    apply(app, b, w, cx)
                }
            })),
    );
    if let Some(gatt) = app.service.standard_gatt_binding(device_id)
        && gatt != b
        && app.binding_open(gatt)
        && !popup
    {
        card.child(monitor_controls(app, gatt, t, cx))
    } else if let Some(modbus) = app.service.modbus_read_binding(device_id)
        && modbus != b
        && app.binding_open(modbus)
        && !popup
    {
        card.child(monitor_controls(app, modbus, t, cx))
    } else {
        card
    }
}

#[cfg(debug_assertions)]
impl JanusApp {
    pub(crate) fn stage_sidebar_protocol_test(
        &mut self,
        b: StreamBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> StreamBinding {
        assert_eq!(b.transport, janus_services::TransportType::Tcp);
        assert!(self.is_workspace_fixture(b.device_id));
        assert!(self.binding_open(b));
        let session = self.service.session_key(b.device_id);
        let route = self.route;
        let old_name = applied_protocol_name(self, b.device_id);
        choose(self, b, "line-delimited", window, cx);
        assert_eq!(self.service.stream_binding(b.device_id).unwrap(), b);
        assert_eq!(applied_protocol_name(self, b.device_id), old_name);
        choose(self, b, "gh-uprotocol", window, cx);
        apply(self, b, window, cx);
        let next = self.service.stream_binding(b.device_id).unwrap();
        assert_ne!(next, b);
        assert_eq!(next.protocol.id, "gh-uprotocol");
        assert_eq!(self.route, route);
        assert_eq!(self.service.session_key(b.device_id), session);
        assert!(self.service.protocol_bindings().contains(&next));
        assert!(
            self.protocol_panel
                .protocol_tabs(self.language)
                .selected
                .is_some()
        );
        assert_eq!(
            applied_protocol_name(self, b.device_id),
            Some("GH µProtocol")
        );
        if !crate::protocol_probe_enabled() {
            let csv = self.service.protocol_csv_status(next).unwrap();
            assert!(csv.active && csv.active_files.is_empty());
        }
        next
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_numeric_protocols_offer_the_waveform_shortcut() {
        for id in ["raw", "rpc"] {
            assert!(!waveform_supported(id));
        }
        for id in [
            "gh-rpc",
            "gh-uprotocol",
            "wave-text",
            "wave-regex",
            "wave-binary",
            "justfloat",
            "plain-text",
            "line-delimited",
            "line-regex",
            "json-lines",
            "ble-gatt",
        ] {
            assert!(waveform_supported(id), "{id}");
        }
    }

    #[test]
    fn sidebar_mixed_log_requests_validate_payload_rules_before_rebind() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = janus_services::AppService::new();
        let device_id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let _peer = listener.accept().unwrap();
        let original = service.stream_binding(device_id).unwrap();
        let mut request = BindingRequest {
            id: "line-delimited",
            pattern: String::new(),
            mapping: "gs:gs:3,raw:raw:2".into(),
            options: Options {
                named: true,
                prefix: Prefix::Regex,
                parameter: "(gs=.*)".into(),
            },
            paths: None,
            declaration: None,
        };
        assert!(request.bind(&mut service, original, false).is_err());
        assert_eq!(service.stream_binding(device_id).unwrap(), original);
        request.options.parameter = "(?P<payload>gs=.*)".into();
        let next = request.bind(&mut service, original, false).unwrap();
        assert_eq!(next.protocol.id, "line-delimited");
        assert_ne!(next.generation, original.generation);
        assert!(request.bind(&mut service, original, false).is_err());
    }
    #[test]
    fn sidebar_binding_is_scoped_and_rejects_stale_or_invalid_requests() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = janus_services::AppService::new();
        let first = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let _peer = listener.accept().unwrap();
        let original = service.stream_binding(first).unwrap();
        let mut request = BindingRequest {
            id: "line-delimited",
            pattern: ",".into(),
            mapping: "0:bad".into(),
            options: Options::default(),
            paths: None,
            declaration: None,
        };
        assert!(request.bind(&mut service, original, false).is_err());
        assert_eq!(service.stream_binding(first).unwrap(), original);
        request.mapping = "1:voltage".into();
        let next = request.bind(&mut service, original, false).unwrap();
        assert_eq!(next.protocol.id, "line-delimited");
        assert!(service.protocol_bindings().contains(&next));
        assert!(request.bind(&mut service, original, false).is_err());
        let mut current = next;
        for id in [
            "json-lines",
            "wave-text",
            "wave-regex",
            "justfloat",
            "wave-binary",
            "gh-uprotocol",
            "gh-rpc",
            "rpc",
        ] {
            request.id = id;
            (request.pattern, request.mapping) = defaults(id);
            current = request
                .bind(&mut service, current, false)
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(current.protocol.id, id);
        }
    }
}
