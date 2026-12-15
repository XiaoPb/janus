//! Device-side, TX-only shortcut projection. Never runs workspace JSON.
use super::*;
use janus_services::{
    Route as Wire, SendRequest, SessionKey,
    automation_plans::{Command, DeviceIdentity, Library},
};
use std::{path::PathBuf, sync::Arc};

macro_rules! pack {
    ($label:literal, $name:literal) => {
        (
            $label,
            include_bytes!(concat!(
                "../../../../../janus-tools/assets/automation/",
                $name,
                "-commands.json"
            )),
        )
    };
}
const PACKS: &[(&str, &[u8])] = &[
    pack!("ESP8266 · ESP-AT 2.2.0.0", "at-esp8266-esp-at-v2.2.0.0"),
    pack!("ESP32 · ESP-AT 4.1.0.0", "at-esp32-esp-at-v4.1.0.0"),
    pack!("SIM800 · 1.12", "at-sim800-v1.12"),
    pack!("SIM7600 · 3.00", "at-sim7600-v3.00"),
    pack!("EC25 · 1.3", "at-quectel-ec25-v1.3"),
    pack!("BG96 · 2.3", "at-quectel-bg96-v2.3"),
];

fn catalog(pack: usize) -> Option<&'static [Command]> {
    type Commands = Vec<Option<Vec<Command>>>;
    static CATALOG: std::sync::OnceLock<Commands> = std::sync::OnceLock::new();
    CATALOG
        .get_or_init(|| {
            PACKS
                .iter()
                .map(|(_, bytes)| Library::from_bytes(bytes).ok().map(|lib| lib.commands))
                .collect()
        })
        .get(pack)?
        .as_deref()
}

fn compiled(pack: usize, command: usize) -> Option<Vec<u8>> {
    let cmd = catalog(pack)?.get(command)?;
    let bytes = cmd.compile().ok()?;
    let suffix: &[u8] = if pack < 2 { b"\r\n" } else { b"\r" };
    let data = bytes.strip_suffix(suffix)?;
    // This surface is limited to compact single-line, explicitly shipped AT queries.
    (cmd.binding.is_none()
        && bytes.len() <= 128
        && bytes.starts_with(b"AT")
        && data.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
        && !bytes.contains(&b'='))
    .then_some(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    root: Option<PathBuf>,
    key: SessionKey,
    identity: DeviceIdentity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Intent {
    scope: Scope,
    route: Wire,
    pack: usize,
    command: usize,
    payload: Arc<[u8]>,
}

fn scope(app: &JanusApp, id: u64, epoch: u64) -> Option<Scope> {
    let key = app
        .service
        .session_key(id)
        .filter(|key| key.epoch == epoch)?;
    let s = app
        .devices_ui
        .mock
        .sessions
        .get(&id)
        .filter(|s| s.epoch == epoch && s.hardware && s.online)?;
    // A listener may accept another peer without advancing this session key.
    if s.kind == "tcp" && s.listener() {
        return None;
    }
    Some(Scope {
        root: app.preferences.applied().storage_root(),
        identity: app.service.live_device_identity(key)?.clone(),
        key,
    })
}

fn uuid(value: u128) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (value >> 96) as u32,
        (value >> 80) as u16,
        (value >> 64) as u16,
        (value >> 48) as u16,
        value & 0x0000_ffff_ffff_ffff
    )
}
fn stream_target(identity: &DeviceIdentity) -> Option<&str> {
    match identity {
        DeviceIdentity::Tcp { endpoint } => Some(endpoint),
        DeviceIdentity::Uart { port } => Some(port),
        _ => None,
    }
}
fn tx_routes(app: &JanusApp, key: SessionKey, cx: &gpui_kit::App) -> Vec<(Wire, String)> {
    let Some(s) = app.devices_ui.mock.sessions.get(&key.session_id) else {
        return vec![];
    };
    match s.kind {
        "uart" | "tcp" => app
            .service
            .live_device_identity(key)
            .and_then(stream_target)
            .map(|target| (Wire::Default, target.to_owned()))
            .into_iter()
            .collect(),
        "ble" => {
            let mut out = Vec::new();
            for channel in app.service.ble_channels(key) {
                if !(channel.write || channel.write_without_response) {
                    continue;
                }
                let route: Wire = channel.path.into();
                if !out.iter().any(|(r, _)| r == &route) {
                    out.push((
                        route,
                        format!(
                            "{} / {}",
                            uuid(channel.path.service),
                            uuid(channel.path.characteristic)
                        ),
                    ));
                }
            }
            out
        }
        "mqtt" => {
            let Some((req, _)) = app.devices_ui.automation_routes(key, cx) else {
                return vec![];
            };
            let Wire::Topic(topic) = &req.route else {
                return vec![];
            };
            let caption = topic.clone();
            vec![(req.route, caption)]
        }
        _ => vec![],
    }
}

fn still_current(
    intent: &Intent,
    current: &Scope,
    has_route: bool,
    original: Option<&[u8]>,
) -> bool {
    &intent.scope == current && has_route && original == Some(intent.payload.as_ref())
}

fn click(intent: &Intent, app: &mut JanusApp, cx: &mut Cx<'_>) {
    let key = intent.scope.key;
    let outcome = (|| {
        let current = scope(app, key.session_id, key.epoch)?;
        let current_bytes = compiled(intent.pack, intent.command);
        if !still_current(
            intent,
            &current,
            tx_routes(app, key, cx)
                .iter()
                .any(|(route, _)| route == &intent.route),
            current_bytes.as_deref(),
        ) {
            return None;
        }
        let request = SendRequest {
            route: intent.route.clone(),
            payload: intent.payload.clone(),
            retain: false,
        };
        app.service
            .automation_send_once(key, request, Instant::now())
            .ok()
    })();
    if outcome.is_some() {
        cx.notify();
    }
}

pub(super) fn add_catalog(
    menu: gpui_kit::component::menu::PopupMenu,
    (id, epoch): (u64, u64),
    en: bool,
    w: &mut Window,
    cx: &mut Context<gpui_kit::component::menu::PopupMenu>,
    app: gpui_kit::WeakEntity<JanusApp>,
) -> gpui_kit::component::menu::PopupMenu {
    use gpui_kit::component::menu::PopupMenuItem;
    let Some(handle) = app.upgrade() else {
        return menu;
    };
    let model = handle.read(cx);
    let Some(scope) = scope(model, id, epoch) else {
        return menu;
    };
    let routes = tx_routes(model, scope.key, cx);
    let label = if en { "AT commands" } else { "AT 命令" };
    if routes.is_empty() {
        return menu;
    }
    let send = if en { "Send once" } else { "发送一次" };
    menu.submenu(label, w, cx, move |mut vendors, w, cx| {
        for (pack, (label, _)) in PACKS.iter().enumerate() {
            let routes = routes.clone();
            let scope = scope.clone();
            let app = app.clone();
            vendors = vendors.submenu(*label, w, cx, move |mut commands, w, cx| {
                commands = commands.max_h(px(control::FORM * 8.)).scrollable(true);
                for (command, cmd) in catalog(pack).unwrap_or_default().iter().enumerate() {
                    let Some(bytes) = compiled(pack, command) else {
                        continue;
                    };
                    let payload: Arc<[u8]> = bytes.into();
                    let build = {
                        let scope = scope.clone();
                        let app = app.clone();
                        move |route: Wire, title: String| {
                            let app = app.clone();
                            let intent = Intent {
                                scope: scope.clone(),
                                route,
                                pack,
                                command,
                                payload: payload.clone(),
                            };
                            PopupMenuItem::new(title).on_click(move |_, _, cx| {
                                let _ = app.update(cx, |app, cx| click(&intent, app, cx));
                            })
                        }
                    };
                    let options = routes.clone();
                    let preview = format!("{}{}", cmd.body, if pack < 2 { " ␍␊" } else { " ␍" });
                    commands = commands.submenu(cmd.name.clone(), w, cx, move |mut list, _, _| {
                        list = list.label(preview.clone()).separator();
                        for (route, title) in &options {
                            list = list.item(build(route.clone(), format!("{send} · {title}")));
                        }
                        list
                    });
                }
                commands
            });
        }
        vendors
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Legacy {
    Command(Command),
    Timer(Box<janus_services::automation_plans::TimerProfile>),
    Sequence(janus_services::automation_plans::Sequence),
    Rule(janus_services::automation_plans::Rule),
}
impl Legacy {
    fn binding(&self) -> Option<&janus_services::automation_plans::DeviceBinding> {
        match self {
            Self::Command(x) => x.binding.as_ref(),
            Self::Timer(x) => x.binding.as_ref(),
            Self::Sequence(x) => x.binding.as_ref(),
            Self::Rule(x) => x.binding.as_ref(),
        }
    }
}
#[derive(Clone)]
pub(super) struct SavedIntent {
    scope: Scope,
    tx: Wire,
    rx: Wire,
    item: String,
    spec: Legacy,
}
fn legacy(lib: &Library, id: &str) -> Option<Legacy> {
    let (kind, id) = id.split_once(':')?;
    match kind {
        "0" => lib
            .commands
            .iter()
            .find(|x| x.id == id)
            .cloned()
            .map(Legacy::Command),
        "1" => lib
            .sequences
            .iter()
            .find(|x| x.id == id)
            .cloned()
            .map(Legacy::Sequence),
        "2" => lib
            .rules
            .iter()
            .find(|x| x.id == id && x.enabled)
            .cloned()
            .map(Legacy::Rule),
        "4" => lib
            .timers
            .iter()
            .find(|x| x.id == id)
            .cloned()
            .map(|timer| Legacy::Timer(Box::new(timer))),
        _ => None,
    }
}
pub(super) fn saved_actions(
    app: &JanusApp,
    id: u64,
    epoch: u64,
    items: &[(usize, String, String)],
    cx: &gpui_kit::App,
) -> std::collections::HashMap<String, SavedIntent> {
    let Some(scope) = scope(app, id, epoch) else {
        return Default::default();
    };
    let Some(root) = &scope.root else {
        return Default::default();
    };
    let Ok(lib) = Library::load_workspace(root, None) else {
        return Default::default();
    };
    let Some((tx, routes)) = app.devices_ui.automation_routes(scope.key, cx) else {
        return Default::default();
    };
    items
        .iter()
        .filter_map(|(_, id, _)| {
            let spec = legacy(&lib, id)?;
            let mut suitable = routes.iter().filter(|rx| {
                app.service
                    .automation_validate_device_binding(scope.key, &tx.route, rx, spec.binding())
                    .is_ok()
            });
            let rx = suitable.next()?.clone();
            if suitable.next().is_some() {
                return None;
            }
            Some((
                id.clone(),
                SavedIntent {
                    scope: scope.clone(),
                    tx: tx.route.clone(),
                    rx,
                    item: id.clone(),
                    spec,
                },
            ))
        })
        .collect()
}
pub(super) fn start_saved(intent: &SavedIntent, app: &mut JanusApp, cx: &mut Cx<'_>) {
    let key = intent.scope.key;
    let validate = || {
        if scope(app, key.session_id, key.epoch).as_ref() != Some(&intent.scope) {
            return None;
        }
        let root = intent.scope.root.as_ref()?;
        let (req, rx) = app.devices_ui.automation_routes(key, cx)?;
        if req.route != intent.tx
            || !rx.contains(&intent.rx)
            || app
                .service
                .automation_validate_device_binding(
                    key,
                    &intent.tx,
                    &intent.rx,
                    intent.spec.binding(),
                )
                .is_err()
        {
            return None;
        }
        let lib = Library::load_workspace(root, None).ok()?;
        (legacy(&lib, &intent.item).as_ref() == Some(&intent.spec)).then_some(req)
    };
    let Some(mut req) = validate() else {
        return;
    };
    let now = Instant::now();
    let result = match &intent.spec {
        Legacy::Command(c) => c.compile().and_then(|v| {
            req.payload = v.into();
            app.service.automation_send_once(key, req, now)
        }),
        Legacy::Timer(t) => t.command.compile().and_then(|v| {
            req.payload = v.into();
            app.service.automation_start(
                key,
                req,
                Duration::from_millis(t.interval_ms),
                (t.count != 0).then_some(t.count),
                t.immediate,
                now,
            )
        }),
        Legacy::Sequence(s) => {
            app.service
                .automation_sequence(key, req, intent.rx.clone(), &s.steps, now)
        }
        Legacy::Rule(r) => {
            app.service
                .automation_reply(key, req, intent.rx.clone(), &[r.into()], now)
        }
    };
    if result.is_ok() {
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stream_send_titles_are_applied_endpoints_not_generic_route_names() {
        let tcp = DeviceIdentity::Tcp {
            endpoint: "127.0.0.1:9340".into(),
        };
        let uart = DeviceIdentity::Uart {
            port: "COM9".into(),
        };
        assert_eq!(stream_target(&tcp), Some("127.0.0.1:9340"));
        assert_eq!(stream_target(&uart), Some("COM9"));
    }
    #[test]
    fn shipped_at_payloads_only_and_crlf_exact() {
        let mut count = 0;
        for pack in 0..PACKS.len() {
            for (index, cmd) in catalog(pack)
                .expect("pinned asset parses")
                .iter()
                .enumerate()
            {
                if let Some(bytes) = compiled(pack, index) {
                    assert_eq!(
                        bytes,
                        format!("{}{}", cmd.body, if pack < 2 { "\r\n" } else { "\r" }).as_bytes()
                    );
                    count += 1;
                }
            }
        }
        assert_eq!(count, 94);
    }
    #[test]
    fn stale_epoch_root_target_or_payload_is_rejected() {
        let key = SessionKey {
            session_id: 1,
            epoch: 2,
        };
        let scope = Scope {
            key,
            root: Some("test".into()),
            identity: DeviceIdentity::Uart {
                port: "COM9".into(),
            },
        };
        let i = Intent {
            scope: scope.clone(),
            route: Wire::Default,
            pack: 0,
            command: 0,
            payload: Arc::from(&b"AT\r\n"[..]),
        };
        let same = Some(&b"AT\r\n"[..]);
        assert!(still_current(&i, &scope, true, same));
        assert!(!still_current(&i, &scope, false, same));
        assert!(!still_current(&i, &scope, true, Some(b"AT+GMR\r\n")));
        let mut next = scope.clone();
        next.key.epoch += 1;
        assert!(!still_current(&i, &next, true, same));
        let mut next = scope.clone();
        next.root = None;
        assert!(!still_current(&i, &next, true, same));
        let mut next = scope;
        next.identity = DeviceIdentity::Uart {
            port: "COM10".into(),
        };
        assert!(!still_current(&i, &next, true, same));
    }
}
