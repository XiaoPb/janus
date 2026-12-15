//! Device-local editing; only Apply publishes a new stream generation.
use super::*;

pub(super) struct Draft {
    binding: StreamBinding,
    failed: bool,
    id: &'static str,
    pattern: Entity<InputState>,
    mapping: Entity<InputState>,
    paths: Option<[janus_services::ble::Path; 2]>,
}

pub(crate) fn applied_protocol_name(app: &JanusApp, device_id: u64) -> Option<&'static str> {
    let b = app.service.stream_binding(device_id).ok()?;
    if b.protocol.id == "raw" || !app.binding_open(b) {
        return None;
    }
    Some(
        protocol_choices(app)
            .into_iter()
            .find(|(id, _)| *id == b.protocol.id)
            .map_or(b.protocol.name, |(_, label)| label),
    )
}

fn choose(
    app: &mut JanusApp,
    b: StreamBinding,
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !app.binding_open(b) {
        return;
    }
    let e = &mut app.protocol_panel.live;
    let (pattern, mapping) = e
        .applied
        .get(&b.device_id)
        .filter(|(old, _, _)| *old == b && id == b.protocol.id)
        .map_or_else(|| defaults(id), |(_, p, m)| (p.clone(), m.clone()));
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
                && let Some(d) = app
                    .protocol_panel
                    .live
                    .sidebars
                    .get_mut(&b.device_id)
                    .filter(|d| d.binding == b)
            {
                d.failed = false;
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
            failed: false,
            id,
            pattern: input(pattern),
            mapping: input(mapping),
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
    if !app.binding_open(b) {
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
    fn request(&self, cx: &Context<JanusApp>) -> BindingRequest<'static> {
        BindingRequest {
            id: self.id,
            pattern: self.pattern.read(cx).value().to_string(),
            mapping: self.mapping.read(cx).value().to_string(),
            paths: self.paths,
            declaration: None,
        }
    }
}
fn apply(app: &mut JanusApp, b: StreamBinding, window: &mut Window, cx: &mut Context<JanusApp>) {
    if !app.binding_open(b) {
        return;
    }
    let Some(d) = app
        .protocol_panel
        .live
        .sidebars
        .get(&b.device_id)
        .filter(|d| d.binding == b)
    else {
        return;
    };
    let request = d.request(cx);
    match request.bind(&mut app.service, b, false) {
        Ok(next) => app.finish_protocol_binding(
            next,
            false,
            Some((request.pattern, request.mapping)),
            window,
            cx,
        ),
        Err(_) => {
            if let Some(d) = app.protocol_panel.live.sidebars.get_mut(&b.device_id) {
                d.failed = true;
            }
        }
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
    let draft = app
        .protocol_panel
        .live
        .sidebars
        .get(&device_id)
        .filter(|d| d.binding == b);
    let label = wf(app.language, "协议", "Protocol");
    let mut card = stack().child(heading(label)).child(select(
        format!("sidebar-protocol-{device_id}"),
        label,
        applied_protocol_name(app, device_id).unwrap_or(label),
        draft.map(|d| d.id),
        protocol_choices(app)
            .into_iter()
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
        card = card.child(workspace::simple::fields(
            form,
            &d.pattern,
            &d.mapping,
            app.language,
            t,
        ));
    }
    let capture = app.service.protocol_csv_status(b);
    let idle = capture.as_ref().is_none_or(|status| status.finished);
    if !idle && draft.is_some() {
        card = card.child(
            regular_button(Button::new(("sidebar-stop-csv", device_id)))
                .label(wf(app.language, "停止录制", "Stop recording"))
                .disabled(!capture.is_some_and(|s| s.active))
                .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                    if app.binding_open(b) {
                        if app.service.stop_protocol_csv(b).is_err()
                            && let Some(d) = app.protocol_panel.live.sidebars.get_mut(&b.device_id)
                        {
                            d.failed = true;
                        }
                        cx.notify();
                    }
                })),
        );
    }
    let enabled = idle
        && draft.is_some()
        && (b.transport != janus_services::TransportType::BleNative || paths.is_some());
    if draft.is_some_and(|d| d.failed) {
        card = card.child(div().text_color(rgb(t.danger)).child(wf(
            app.language,
            "失败",
            "Failed",
        )));
    }
    card.child(
        regular_button(Button::new(("sidebar-apply", device_id)))
            .primary()
            .label(wf(app.language, "应用绑定", "Apply"))
            .disabled(!enabled)
            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                apply(app, b, w, cx)
            })),
    )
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
        assert!(self.protocol_panel.protocol_tabs().selected.is_some());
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
