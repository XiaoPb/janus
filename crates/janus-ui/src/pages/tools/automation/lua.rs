use super::*;
#[path = "lua_connect_ui.rs"]
mod open_ui;
#[path = "lua_typed_ui.rs"]
mod typed_ui;
use gpui_kit::{
    base::input::TextareaState,
    component::{checkbox::Checkbox, input::Textarea},
};
use janus_automation_lua::{
    Device, Host, Listener, Options, Preview, Report, WORKER_MISMATCH, run, worker_path,
};
use janus_services::{SessionKey, automation::ExternalHost, automation_plans::Script};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn available() -> bool {
    worker_path().is_some()
}
#[derive(Default)]
struct Grant {
    source: String,
    key: Option<SessionKey>,
    routes: Option<(Wire, Wire)>,
    read: bool,
    write: bool,
    additional: Vec<ExtraGrant>,
    opening: Vec<open_ui::Grant>,
}
impl Grant {
    fn current(&self, source: &str, key: Option<SessionKey>) -> bool {
        key.is_some() && key == self.key && source == self.source
    }
}
const MAX_LUA_DEVICES: usize = 8;

#[derive(Clone)]
struct ExtraGrant {
    key: SessionKey,
    route: (Wire, Wire),
    read: bool,
    write: bool,
}

fn device_transport(service: &AppService, key: SessionKey) -> Option<&'static str> {
    if service.is_typed_lua_session(key) {
        return None;
    }
    let live = service.live_session(key)?;
    if live.capabilities.boundary == janus_services::Boundary::Datagram {
        return None;
    }
    if live.state == janus_services::TransportState::Open
        && service
            .stream_binding(key.session_id)
            .is_ok_and(|binding| binding.transport == janus_services::TransportType::Rtt)
    {
        return Some("rtt");
    }
    Some(match service.live_device_identity(key)? {
        DeviceIdentity::Uart { .. } => "uart",
        DeviceIdentity::Ble { .. } => "ble",
        DeviceIdentity::Tcp { .. } => "tcp",
        DeviceIdentity::Mqtt { .. } => "mqtt",
    })
}

const TEMPLATES: &[(&str, &str)] = &[
    (
        "PING/PONG",
        include_str!("../../../../../janus-tools/assets/automation/preview-ping.lua"),
    ),
    (
        "Parameters",
        include_str!("../../../../../janus-tools/assets/automation/preview-parameters.lua"),
    ),
    (
        "Binary",
        include_str!("../../../../../janus-tools/assets/automation/preview-binary.lua"),
    ),
];
#[derive(Clone, Debug, Eq, PartialEq)]
enum ScriptChoice {
    Original,
    Managed(String, u64),
    File(WorkspaceFile),
}
fn script_choice_key(choice: &ScriptChoice) -> String {
    match choice {
        ScriptChoice::Original => String::new(),
        ScriptChoice::Managed(id, rev) => format!("version:{id}:{rev}"),
        ScriptChoice::File(file) => format!("file:{}", file.name),
    }
}
struct TemplateDraft {
    name: String,
    source: String,
    sample: String,
    parameters: String,
    command: Option<Command>,
    selected: Option<(String, u64)>,
}
pub(super) struct Editor {
    template: Option<usize>,
    local_file: Option<WorkspaceFile>,
    file_drafts: std::collections::HashMap<String, TemplateDraft>,
    drafts: std::collections::HashMap<Option<usize>, TemplateDraft>,
    name: Entity<InputState>,
    source: Entity<TextareaState>,
    sample: Entity<TextareaState>,
    parameters: Entity<TextareaState>,
    command: Option<Command>,
    selected: Option<(String, u64)>,
    grant: Grant,
    extra_rx: std::collections::HashMap<SessionKey, Wire>,
    mqtt_tx: Entity<InputState>,
    mqtt_rx: Entity<InputState>,
    modbus_tcp: Entity<InputState>,
    udp_bind: Entity<InputState>,
    udp_peer: Entity<InputState>,
    cancel: Option<Arc<AtomicBool>>,
    output: Vec<String>,
    diagnostic: Option<janus_core::diagnostic::DiagnosticId>,
}
impl Editor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<JanusApp>, owner: u64) -> Self {
        let source = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(10)
                .soft_wrap(true)
                .submit_on_enter(false)
        });
        cx.subscribe(&source, move |app, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change)
                && let Some(ws) = app.toolbox.editor_for_mut(owner)
            {
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        })
        .detach();
        let parameters = cx.new(|cx| TextareaState::new(w, cx).rows(2).submit_on_enter(false));
        cx.subscribe(&parameters, move |app, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change)
                && let Some(ws) = app.toolbox.editor_for_mut(owner)
            {
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        })
        .detach();
        let mqtt_tx = cx.new(|cx| InputState::new(w, cx));
        let mqtt_rx = cx.new(|cx| InputState::new(w, cx));
        for input in [&mqtt_tx, &mqtt_rx] {
            cx.subscribe(input, move |app, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change)
                    && let Some(ws) = app.toolbox.editor_for_mut(owner)
                {
                    ws.lua
                        .grant
                        .opening
                        .retain(|g| !matches!(g.candidate, open_ui::Candidate::Mqtt(..)));
                    cx.notify();
                }
            })
            .detach();
        }
        let modbus_tcp = cx.new(|cx| InputState::new(w, cx));
        let udp_bind = cx.new(|cx| InputState::new(w, cx));
        let udp_peer = cx.new(|cx| InputState::new(w, cx));
        udp_bind.update(cx, |input, cx| input.set_value("127.0.0.1:0", w, cx));
        for input in [&modbus_tcp, &udp_bind, &udp_peer] {
            cx.subscribe(input, move |app, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(ws) = app.toolbox.editor_for_mut(owner)
                {
                    ws.lua.grant.opening.retain(|g| {
                        !matches!(
                            g.candidate,
                            open_ui::Candidate::Udp(_)
                                | open_ui::Candidate::ModbusTcp(_)
                                | open_ui::Candidate::ModbusTcpWrite(_)
                        )
                    });
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            template: None,
            local_file: None,
            file_drafts: Default::default(),
            drafts: Default::default(),
            parameters,
            command: None,
            name: cx.new(|cx| InputState::new(w, cx)),
            source,
            sample: cx.new(|cx| TextareaState::new(w, cx).rows(2).submit_on_enter(false)),
            selected: None,
            grant: Grant::default(),
            extra_rx: Default::default(),
            mqtt_tx,
            mqtt_rx,
            modbus_tcp,
            udp_bind,
            udp_peer,
            cancel: None,
            output: vec![],
            diagnostic: None,
        }
    }
    fn file_choice(&self) -> ScriptChoice {
        if let Some(file) = &self.local_file {
            ScriptChoice::File(file.clone())
        } else if let Some((id, rev)) = &self.selected {
            ScriptChoice::Managed(id.clone(), *rev)
        } else {
            ScriptChoice::Original
        }
    }
    fn choose_file(
        &mut self,
        choice: ScriptChoice,
        script: Script,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        if self.cancel.is_some() || self.file_choice() == choice {
            return;
        }
        let current = script_choice_key(&self.file_choice());
        self.file_drafts.insert(
            current,
            TemplateDraft {
                name: self.name.read(cx).value().to_string(),
                source: self.source.read(cx).value().to_string(),
                sample: self.sample.read(cx).value().to_string(),
                parameters: self.parameters.read(cx).value().to_string(),
                command: self.command.clone(),
                selected: self.selected.clone(),
            },
        );
        if let Some(old) = self.file_drafts.remove(&script_choice_key(&choice)) {
            self.load(
                Script {
                    name: old.name,
                    source: old.source,
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample
                .update(cx, |e, cx| e.set_value(old.sample, w, cx));
            self.parameters
                .update(cx, |e, cx| e.set_value(old.parameters, w, cx));
            self.command = old.command;
            self.selected = old.selected;
        } else {
            self.load(script, w, cx);
            self.sample.update(cx, |e, cx| {
                e.set_value(
                    if matches!(&choice,ScriptChoice::File(f) if f.name=="preview-ping.lua") {
                        "PING\n"
                    } else {
                        ""
                    },
                    w,
                    cx,
                )
            });
        }
        if let ScriptChoice::File(file) = choice {
            self.local_file = Some(file);
            self.selected = None;
        }
    }
    pub(super) fn reset_grant(&mut self) {
        self.grant = Grant::default();
    }
    #[cfg(windows)]
    pub(super) fn busy_for_restart(&self, lib: &Library, cx: &App) -> bool {
        self.cancel.is_some() || self.is_dirty(lib, cx)
    }
    pub(super) fn is_dirty(&self, lib: &Library, cx: &App) -> bool {
        let n = self.name.read(cx).value();
        let s = self.source.read(cx).value();
        if let Some(old) = self.selected.as_ref().and_then(|(id, rev)| {
            lib.scripts
                .iter()
                .find(|x| x.id == *id && x.revision == *rev)
        }) {
            old.name.as_str() != n.as_str() || old.source.as_str() != s.as_str()
        } else {
            !n.is_empty() || !s.is_empty()
        }
    }
    fn stash_template_draft(&mut self, cx: &App) {
        self.drafts.insert(
            self.template,
            TemplateDraft {
                name: self.name.read(cx).value().to_string(),
                source: self.source.read(cx).value().to_string(),
                sample: self.sample.read(cx).value().to_string(),
                parameters: self.parameters.read(cx).value().to_string(),
                command: self.command.clone(),
                selected: self.selected.clone(),
            },
        );
    }
    fn choose_template(&mut self, choice: Option<usize>, w: &mut Window, cx: &mut Ctx<'_>) {
        if self.template == choice || self.cancel.is_some() {
            return;
        }
        self.stash_template_draft(cx);
        let previous = self.drafts.remove(&choice);
        if let Some(previous) = previous {
            self.replace(
                Script {
                    name: previous.name,
                    source: previous.source,
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample
                .update(cx, |field, cx| field.set_value(previous.sample, w, cx));
            self.parameters
                .update(cx, |field, cx| field.set_value(previous.parameters, w, cx));
            self.command = previous.command;
            self.selected = previous.selected;
        } else if let Some((name, source)) = choice.and_then(|i| TEMPLATES.get(i)) {
            self.replace(
                Script {
                    name: (*name).into(),
                    source: (*source).into(),
                    ..Default::default()
                },
                w,
                cx,
            );
            self.sample.update(cx, |field, cx| {
                field.set_value(if choice == Some(0) { "PING\n" } else { "" }, w, cx)
            });
        }
        self.template = choice;
        cx.notify();
    }
    pub(super) fn smoke_file(
        &mut self,
        lib: Library,
        file: WorkspaceFile,
        w: &mut Window,
        cx: &mut Ctx<'_>,
    ) {
        let script = lib.scripts.into_iter().next().expect("editable local Lua");
        let name = script.name.clone();
        let source = script.source.clone();
        self.choose_file(ScriptChoice::File(file), script, w, cx);
        assert_eq!(self.name.read(cx).value().as_str(), name);
        assert_eq!(self.source.read(cx).value().as_str(), source);
        assert!(self.selected.is_none() && !self.grant.read && !self.grant.write);
    }
    pub(super) fn smoke_template(&mut self, w: &mut Window, cx: &mut Ctx<'_>) {
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), TEMPLATES[0].1);
        assert_eq!(self.name.read(cx).value().as_str(), TEMPLATES[0].0);
        assert!(self.selected.is_none() && !self.grant.read && !self.grant.write);
        self.source
            .update(cx, |field, cx| field.set_value("-- edited template", w, cx));
        self.choose_template(Some(1), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), TEMPLATES[1].1);
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), "-- edited template");
        self.load(
            Script {
                id: "fixture".into(),
                name: "Saved".into(),
                source: "return".into(),
                revision: 1,
                ..Default::default()
            },
            w,
            cx,
        );
        self.choose_template(Some(0), w, cx);
        assert_eq!(self.source.read(cx).value().as_str(), "-- edited template");
        self.drafts.remove(&Some(1));
        self.drafts.remove(&Some(0));
        self.replace(Script::default(), w, cx);
        self.choose_template(Some(0), w, cx);
    }
    pub(super) fn load(&mut self, s: Script, w: &mut Window, cx: &mut Ctx<'_>) {
        if self.template.is_some() {
            self.stash_template_draft(cx);
        }
        self.replace(s, w, cx);
    }
    fn replace(&mut self, s: Script, w: &mut Window, cx: &mut Context<JanusApp>) {
        self.template = None;
        self.local_file = None;
        self.grant = Grant::default();
        self.output.clear();
        self.command = None;
        self.parameters.update(cx, |e, cx| e.set_value("", w, cx));
        self.selected = (!s.id.is_empty()).then_some((s.id, s.revision));
        self.name.update(cx, |e, cx| e.set_value(s.name, w, cx));
        self.source.update(cx, |e, cx| e.set_value(s.source, w, cx));
        cx.notify();
    }
}
fn import_script(app: &mut JanusApp, w: &mut Window, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let before = ws.lua.source.read(cx).value().to_string();
    let root = ws.file.clone();
    let owner = ws.owner;
    #[cfg(windows)]
    let picker = crate::pages::file_picker::pick(w, crate::pages::file_picker::Filter::Lua);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let picker = async {
        let path = rfd::AsyncFileDialog::new()
            .add_filter("Lua", &["lua"])
            .pick_file()
            .await;
        Ok::<_, ()>(Ok::<_, ()>(path.map(|x| vec![x.path().to_path_buf()])))
    };
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn_in(w, async move |this, cx| {
        let Ok(Ok(Some(paths))) = picker.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let selected_root = root.clone();
        let script = cx
            .background_spawn(async move {
                use std::io::Read;
                if !is_lua(&path) || !path.is_file() {
                    return None;
                }
                if let Some(root) = &selected_root
                    && let Some(file) =
                        Library::workspace_file_from_path(root, WorkspaceMode::Lua, &path).ok()?
                {
                    let script = load_local_file(root, 3, &file)
                        .ok()?
                        .scripts
                        .into_iter()
                        .next()?;
                    return Some((Some(file), script));
                }
                let mut source = String::new();
                std::fs::File::open(&path)
                    .ok()?
                    .take(262145)
                    .read_to_string(&mut source)
                    .ok()?;
                if source.len() > 262144 {
                    return None;
                }
                Some((
                    None,
                    Script {
                        name: path.file_stem()?.to_string_lossy().into_owned(),
                        source: source.trim_start_matches('\u{feff}').to_owned(),
                        ..Default::default()
                    },
                ))
            })
            .await;
        let _ = this.update_in(cx, |app, w, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner) {
                if ws.lua.source.read(cx).value().as_str() != before.as_str() {
                    return;
                }
                if let Some((file, script)) = script {
                    if let Some(file) = file {
                        ws.lua.choose_file(ScriptChoice::File(file), script, w, cx);
                    } else {
                        ws.lua.load(script, w, cx);
                    }
                    ws.notice = None;
                } else {
                    ws.notice = Some(("导入失败", "Import failed"));
                }
                publish_editor_failure(app, owner, w.window_handle());
                cx.notify();
            }
        });
    })
    .detach();
}
fn is_lua(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lua"))
}
fn export_script(app: &mut JanusApp, origin: AnyWindowHandle, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    let source = ws.lua.source.read(cx).value().to_string();
    let owner = ws.owner;
    let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
        return;
    };
    let picker = cx.prompt_for_new_path(&dir, Some("script.lua"));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(mut path))) = picker.await else {
            return;
        };
        let done = cx
            .background_spawn(async move {
                use std::io::Write;
                if path.extension().is_none() {
                    path.set_extension("lua");
                }
                is_lua(&path)
                    && std::fs::File::create_new(path)
                        .and_then(|mut f| f.write_all(source.as_bytes()))
                        .is_ok()
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner) {
                ws.notice = Some(if done {
                    ("已导出", "Exported")
                } else {
                    ("导出失败", "Export failed")
                });
                publish_editor_failure(app, owner, origin);
                cx.notify();
            }
        });
    })
    .detach();
}
fn save(app: &mut JanusApp, origin: AnyWindowHandle, cx: &mut Context<JanusApp>) {
    let Some(ws) = app.toolbox.automation.as_mut() else {
        return;
    };
    let e = &ws.lua;
    let name = e.name.read(cx).value().trim().to_string();
    let source = e.source.read(cx).value().to_string();
    if name.is_empty() || source.trim().is_empty() {
        ws.notice = Some(("请填写名称和脚本", "Enter a name and script"));
        publish_current_failure(app, origin);
        cx.notify();
        return;
    }
    let mut lib = ws.library.clone();
    let id = e
        .selected
        .as_ref()
        .map(|s| s.0.clone())
        .unwrap_or_else(|| format!("lua-{}", janus_core::time::wall_now().as_nanosecond()));
    let Some(revision) = lib
        .scripts
        .iter()
        .filter(|v| v.id == id)
        .map(|v| v.revision)
        .max()
        .unwrap_or_default()
        .checked_add(1)
    else {
        return;
    };
    let binding = e
        .selected
        .as_ref()
        .and_then(|(id, rev)| {
            lib.scripts
                .iter()
                .find(|s| s.id == *id && s.revision == *rev)
        })
        .and_then(|s| s.binding.clone());
    lib.scripts.push(Script {
        id: id.clone(),
        revision,
        name,
        source,
        binding,
        ..Default::default()
    });
    if ws.save(lib) {
        ws.lua.selected = Some((id, revision));
        ws.lua.local_file = None;
    }
    publish_current_failure(app, origin);
    cx.notify();
}
struct Live {
    primary: ExternalHost,
    primary_read: bool,
    primary_write: bool,
    primary_tx: Wire,
    ble_services: std::collections::BTreeMap<String, serde_json::Value>,
    control: Option<open_ui::HostLink>,
    listeners: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,

    others: std::collections::BTreeMap<String, (ExtraGrant, ExternalHost)>,
    typed: std::collections::BTreeMap<String, janus_automation_lua::TypedPurpose>,
}

impl Live {
    fn authorized_host(
        &mut self,
        id: &str,
        read: bool,
        write: bool,
    ) -> Result<&mut ExternalHost, String> {
        if self.typed.contains_key(id) {
            return Err("permission_denied".into());
        }
        let (can_read, can_write, host) = if id == "current" {
            (self.primary_read, self.primary_write, &mut self.primary)
        } else {
            let (grant, host) = self
                .others
                .get_mut(id)
                .ok_or_else(|| "not_found".to_owned())?;
            (grant.read, grant.write, host)
        };
        if read && !can_read || write && !can_write {
            return Err("permission_denied".into());
        }
        if host.cancellation().load(Ordering::Acquire) {
            return Err("disconnected".into());
        }
        Ok(host)
    }

    fn finish(&mut self, outcome: Result<(), String>) {
        self.primary.finish(outcome.clone());
        for (_, host) in self.others.values_mut() {
            host.finish(outcome.clone());
        }
    }
}

impl Host for Live {
    fn set_deadline(&mut self, deadline: std::time::Instant) {
        self.primary.set_deadline(deadline);
        if let Some(control) = self.control.as_mut() {
            control.deadline(deadline);
        }
        for (_, host) in self.others.values_mut() {
            host.set_deadline(deadline);
        }
    }
    fn send(&mut self, b: &[u8]) -> Result<u64, String> {
        self.send_to("current", b)
    }
    fn read(&mut self, max: usize, ms: u64) -> Result<Vec<u8>, String> {
        self.read_from("current", max, ms)
    }
    fn send_to(&mut self, id: &str, bytes: &[u8]) -> Result<u64, String> {
        self.authorized_host(id, false, true)?.send(bytes)
    }
    fn transport(
        &mut self,
        id: &str,
        op: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if id == "modbus_simulator" && op.starts_with("simulator_") {
            return self
                .control
                .as_ref()
                .ok_or("disconnected")?
                .simulator(op, params);
        }
        if let Some(purpose) = self.typed.get(id).copied() {
            let call = typed_ui::Call::parse(op, params)?;
            if !call.allowed(purpose) {
                return Err("permission_denied".into());
            }
            return self.control.as_ref().ok_or("disconnected")?.typed(id, call);
        }
        if matches!(
            op,
            "udp_read"
                | "udp_send"
                | "modbus_read"
                | "modbus_prepare_write"
                | "modbus_write_status"
                | "modbus_cancel_write"
        ) {
            return Err("permission_denied".into());
        }
        if matches!(op, "mqtt_subscribe" | "mqtt_unsubscribe") {
            use janus_services::mqtt::MqttQos;
            if !id.starts_with("provisioned-") {
                return Err("permission_denied".into());
            }
            let opts = params
                .as_object()
                .filter(|opts| {
                    opts.keys().all(|key| {
                        matches!(key.as_str(), "topic" | "timeout_ms")
                            || (op == "mqtt_subscribe" && key == "qos")
                    })
                })
                .ok_or("invalid_argument")?;
            let topic = opts
                .get("topic")
                .and_then(serde_json::Value::as_str)
                .ok_or("invalid_argument")?;
            let timeout = opts
                .get("timeout_ms")
                .and_then(serde_json::Value::as_u64)
                .filter(|n| (1..=600_000).contains(n))
                .ok_or("invalid_argument")?;
            let host = self.authorized_host(id, true, false)?;
            if op == "mqtt_unsubscribe" {
                host.mqtt_unsubscribe(topic, timeout)?;
                return Ok(serde_json::Value::Bool(true));
            }
            let qos = match opts.get("qos").and_then(serde_json::Value::as_u64) {
                Some(0) => MqttQos::AtMostOnce,
                Some(1) => MqttQos::AtLeastOnce,
                Some(2) => MqttQos::ExactlyOnce,
                _ => return Err("invalid_argument".into()),
            };
            let granted = match host.mqtt_subscribe(topic, qos, timeout)? {
                MqttQos::AtMostOnce => 0,
                MqttQos::AtLeastOnce => 1,
                MqttQos::ExactlyOnce => 2,
            };
            return Ok(serde_json::Value::from(granted));
        }
        if matches!(op, "serial_dtr" | "serial_rts" | "serial_line_status") {
            use janus_services::SerialLineControl;
            if !id.starts_with("provisioned-") {
                return Err("permission_denied".into());
            }
            let level = params
                .as_object()
                .filter(|v| v.len() == 1)
                .and_then(|v| v.get("level"))
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let control = match op {
                "serial_dtr" => Some(SerialLineControl::Dtr(level)),
                "serial_rts" => Some(SerialLineControl::Rts(level)),
                _ => None,
            };
            let result = self
                .authorized_host(id, control.is_none(), true)?
                .serial_line(control)?;
            return Ok(match result {
                Some(s) => serde_json::json!({"cts":s.cts,"dsr":s.dsr,"dcd":s.dcd,"ri":s.ri}),
                None => serde_json::Value::Bool(true),
            });
        }
        if op == "serial_configure" {
            use janus_core::{Parity, SerialFlowControl};
            use janus_services::automation::LuaSerialConfig;
            if !id.starts_with("provisioned-") {
                return Err("permission_denied".into());
            }
            let fields = params
                .as_object()
                .filter(|p| {
                    p.len() == 4 && !p.contains_key("flow_control")
                        || p.len() == 5 && p.contains_key("flow_control")
                })
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let unsigned = |key| {
                fields
                    .get(key)
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| "invalid_argument".to_owned())
            };
            let parity = match fields.get("parity").and_then(serde_json::Value::as_str) {
                Some("none") => Parity::None,
                Some("odd") => Parity::Odd,
                Some("even") => Parity::Even,
                _ => return Err("invalid_argument".into()),
            };
            let flow_control = match fields.get("flow_control") {
                None => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .and_then(SerialFlowControl::from_wire_name)
                        .ok_or("invalid_argument")?,
                ),
            };
            let config = LuaSerialConfig {
                baud_rate: u32::try_from(unsigned("baud_rate")?).map_err(|_| "invalid_argument")?,
                data_bits: u8::try_from(unsigned("data_bits")?).map_err(|_| "invalid_argument")?,
                stop_bits: u8::try_from(unsigned("stop_bits")?).map_err(|_| "invalid_argument")?,
                parity,
                flow_control,
            };
            let applied = self
                .authorized_host(id, false, true)?
                .configure_serial(config)?;
            let parity = match applied.parity {
                Parity::None => "none",
                Parity::Odd => "odd",
                Parity::Even => "even",
            };
            let mut result = serde_json::json!({
                "baud_rate":applied.baud_rate,"data_bits":applied.data_bits,"stop_bits":applied.stop_bits,"parity":parity,
            });
            if let Some(flow) = applied.flow_control {
                result["flow_control"] = serde_json::Value::String(flow.wire_name().to_owned());
            }
            return Ok(result);
        }
        if op == "ble_services" {
            self.authorized_host(id, true, false)?;
            if !params.as_object().is_some_and(|p| p.is_empty()) {
                return Err("invalid_argument".into());
            }
            return self
                .ble_services
                .get(id)
                .cloned()
                .ok_or_else(|| "unsupported".into());
        }
        if op == "ble_read" {
            #[cfg(not(windows))]
            return Err("unsupported".into());

            #[cfg(windows)]
            {
                if !id.starts_with("provisioned-") {
                    return Err("permission_denied".into());
                }
                let (path, timeout) = parse_ble_read(&params)?;
                let (_, granted_rx) = &self.others.get(id).ok_or("not_found")?.0.route;
                if *granted_rx != Wire::from(path) {
                    return Err("permission_denied".into());
                }
                let value = self
                    .authorized_host(id, true, false)?
                    .read_ble_characteristic(path, timeout)?;
                return Ok(ble_read_reply(&value));
            }
        }
        if matches!(
            op,
            "ble_notify_start" | "ble_notify_next" | "ble_notify_stop"
        ) {
            if !id.starts_with("provisioned-") {
                return Err("permission_denied".into());
            }
            let (path, timeout) = parse_ble_read(&params)?;
            let value = self
                .authorized_host(id, true, false)?
                .secondary_ble_notification(op, path, timeout)?;
            return Ok(if op == "ble_notify_next" {
                value
                    .as_deref()
                    .map_or(serde_json::Value::Null, ble_read_reply)
            } else {
                serde_json::Value::Bool(true)
            });
        }
        if op == "ble_write" {
            let path = params
                .get("path")
                .and_then(serde_json::Value::as_object)
                .filter(|p| p.len() == 2)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let guid = |field| {
                let value = path
                    .get(field)
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| value.len() == 32 || value.len() == 36)?;
                let hex = value.replace('-', "");
                if hex.len() != 32 {
                    return None;
                }
                u128::from_str_radix(&hex, 16).ok()
            };
            let requested = Wire::Gatt {
                service: guid("service_uuid").ok_or_else(|| "invalid_argument".to_owned())?,
                characteristic: guid("characteristic_uuid")
                    .ok_or_else(|| "invalid_argument".to_owned())?,
            };
            let granted = if id == "current" {
                &self.primary_tx
            } else {
                &self
                    .others
                    .get(id)
                    .ok_or_else(|| "not_found".to_owned())?
                    .0
                    .route
                    .0
            };
            if *granted != requested {
                return Err("permission_denied".into());
            }
            let payload = parse_body_hex(params.get("body_hex"))?;
            let mode = match params.get("mode") {
                None => None,
                Some(v) => match v.as_str() {
                    Some("auto") => None,
                    Some("with_response") => Some(janus_services::ble::WriteMode::WithResponse),
                    Some("without_response") => {
                        Some(janus_services::ble::WriteMode::WithoutResponse)
                    }
                    _ => return Err("invalid_argument".into()),
                },
            };
            let host = self.authorized_host(id, false, true)?;
            let sent = match mode {
                Some(mode) => host.write_ble(&payload, mode)?,
                None => host.send(&payload)?,
            };
            return Ok(serde_json::Value::from(sent));
        }
        if op == "mqtt_publish" {
            let opts = params
                .get("opts")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            if opts
                .keys()
                .any(|key| !matches!(key.as_str(), "topic" | "qos" | "retain"))
            {
                return Err("invalid_argument".into());
            }
            let topic = opts
                .get("topic")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            use janus_services::mqtt::MqttQos;
            let qos = match opts.get("qos") {
                None => MqttQos::AtMostOnce,
                Some(v) => match v.as_u64() {
                    Some(0) => MqttQos::AtMostOnce,
                    Some(1) => MqttQos::AtLeastOnce,
                    Some(2) => MqttQos::ExactlyOnce,
                    _ => return Err("invalid_argument".into()),
                },
            };
            let retain = match opts.get("retain") {
                None => false,
                Some(value) => value
                    .as_bool()
                    .ok_or_else(|| "invalid_argument".to_owned())?,
            };
            let payload = parse_body_hex(params.get("body_hex"))?;
            let id = self
                .authorized_host(id, false, true)?
                .publish_mqtt(topic, &payload, qos, retain)?;
            return Ok(serde_json::Value::from(id));
        }
        let timeout = packet_timeout(&params)?;
        let host = self.authorized_host(id, true, false)?;
        let packet = match op {
            "next_message" => host.next_message(timeout)?,
            "next_notification" => host.next_notification(timeout)?,
            _ => return Err("unsupported".into()),
        }
        .ok_or_else(|| "timeout".to_owned())?;
        packet_result(packet, op)
    }

    fn protocol(
        &mut self,
        id: &str,
        op: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let (read, write) = match op {
            "list" | "current" | "schema" | "commands" | "close" => (false, false),
            "bind" | "configure" | "next_frame" => (true, false),
            "send" | "send_frame" => (false, true),
            "request" => (true, true),
            _ => return Err("unsupported".into()),
        };
        self.authorized_host(id, read, write)?.protocol(op, params)
    }

    fn connect(&mut self, alias: &str, timeout_ms: u64) -> Result<Device, String> {
        if self.others.len() + self.typed.len() >= MAX_LUA_DEVICES - 1 {
            return Err("device_limit".into());
        }
        let (device, grant, host, characteristics, purpose) = self
            .control
            .as_ref()
            .ok_or_else(|| "permission_denied".to_owned())?
            .connect(alias, timeout_ms)?;
        if device.id == "current"
            || self.others.contains_key(&device.id)
            || self.typed.contains_key(&device.id)
        {
            return Err("device_conflict".into());
        }
        if let Some(characteristics) = characteristics {
            self.ble_services.insert(device.id.clone(), characteristics);
        }
        match (purpose, host) {
            (Some(purpose), None) => {
                self.typed.insert(device.id.clone(), purpose);
            }
            (None, Some(host)) => {
                self.others.insert(device.id.clone(), (grant, host));
            }
            _ => return Err("invalid_route".into()),
        }
        Ok(device)
    }

    fn listen(&mut self, alias: &str, timeout_ms: u64) -> Result<Listener, String> {
        let listener = self
            .control
            .as_ref()
            .ok_or_else(|| "permission_denied".to_owned())?
            .listen(alias, timeout_ms)?;
        self.listeners
            .insert(listener.id.clone(), Default::default());
        Ok(listener)
    }

    fn accept(&mut self, listener: &str, timeout_ms: u64) -> Result<Device, String> {
        if self.others.len() + self.typed.len() >= MAX_LUA_DEVICES - 1 {
            return Err("device_limit".into());
        }
        let ids = self
            .listeners
            .get_mut(listener)
            .ok_or_else(|| "not_found".to_owned())?;
        let (device, grant, host) = self
            .control
            .as_ref()
            .ok_or_else(|| "permission_denied".to_owned())?
            .accept(listener, timeout_ms)?;
        if device.id == "current"
            || self.others.contains_key(&device.id)
            || self.typed.contains_key(&device.id)
        {
            return Err("device_conflict".into());
        }
        ids.insert(device.id.clone());
        self.others.insert(device.id.clone(), (grant, host));
        Ok(device)
    }

    fn close_listener(&mut self, id: &str) -> Result<(), String> {
        if !self.listeners.contains_key(id) {
            return Err("not_found".into());
        }
        self.control
            .as_ref()
            .ok_or_else(|| "not_found".to_owned())?
            .close_listener(id)?;
        if let Some(peers) = self.listeners.remove(id) {
            for peer in peers {
                self.others.remove(&peer);
            }
        }
        Ok(())
    }

    fn close_device(&mut self, id: &str) -> Result<(), String> {
        if !id.starts_with("provisioned-")
            || !(self.others.contains_key(id) || self.typed.contains_key(id))
        {
            return Err("permission_denied".into());
        }
        let r = self
            .control
            .as_ref()
            .ok_or_else(|| "not_found".to_owned())?
            .close(id);
        if r.is_ok() {
            self.others.remove(id);
            self.typed.remove(id);
            self.ble_services.remove(id);
            for peers in self.listeners.values_mut() {
                peers.remove(id);
            }
        }
        r
    }

    fn device_status(&mut self, id: &str) -> Result<(), String> {
        if self.typed.contains_key(id) {
            return self
                .control
                .as_ref()
                .ok_or("disconnected")?
                .typed(id, typed_ui::Call::Status)
                .map(|_| ());
        }
        self.authorized_host(id, false, false).map(|_| ())
    }
    fn read_from(&mut self, id: &str, max: usize, ms: u64) -> Result<Vec<u8>, String> {
        self.authorized_host(id, true, false)?.read(max, ms)
    }
}
fn ble_catalog(service: &AppService, key: SessionKey) -> serde_json::Value {
    let mut services = std::collections::BTreeMap::<u128, Vec<serde_json::Value>>::new();
    for c in service.ble_channels(key) {
        services.entry(c.path.service).or_default().push(serde_json::json!({
            "characteristic_uuid": format!("{:032x}",c.path.characteristic),
            "notify": c.notify,"write": c.write, "write_without_response": c.write_without_response,
        }));
    }
    serde_json::Value::Array(
        services
            .into_iter()
            .map(|(service, characteristics)| {
                serde_json::json!({
                    "service_uuid":format!("{service:032x}"),"characteristics":characteristics
                })
            })
            .collect(),
    )
}

fn ble_read_reply(value: &[u8]) -> serde_json::Value {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut hex = String::with_capacity(value.len() * 2);
    for &byte in value {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    serde_json::json!({ "value_hex": hex })
}

fn parse_ble_read(
    params: &serde_json::Value,
) -> Result<(janus_services::ble::Path, u64), &'static str> {
    use serde_json::Value;

    fn uuid(value: &str) -> Option<u128> {
        let dashed = match value.len() {
            32 => false,
            36 => true,
            _ => return None,
        };
        let mut result = 0;
        for (i, byte) in value.bytes().enumerate() {
            if dashed && matches!(i, 8 | 13 | 18 | 23) {
                if byte != b'-' {
                    return None;
                }
                continue;
            }
            result = (result << 4) | u128::from(char::from(byte).to_digit(16)?);
        }
        Some(result)
    }

    let fields = params
        .as_object()
        .filter(|fields| fields.len() == 2)
        .ok_or("invalid_argument")?;
    let path = fields
        .get("path")
        .and_then(Value::as_object)
        .filter(|path| path.len() == 2)
        .ok_or("invalid_argument")?;
    let guid = |name| {
        path.get(name)
            .and_then(Value::as_str)
            .and_then(uuid)
            .ok_or("invalid_argument")
    };
    let opts = fields
        .get("opts")
        .and_then(Value::as_object)
        .filter(|opts| opts.keys().all(|key| key == "timeout_ms"))
        .ok_or("invalid_argument")?;
    let timeout = match opts.get("timeout_ms") {
        None => 1000,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=600_000).contains(n))
            .ok_or("invalid_argument")?,
    };
    Ok((
        janus_services::ble::Path {
            service: guid("service_uuid")?,
            characteristic: guid("characteristic_uuid")?,
        },
        timeout,
    ))
}

fn parse_body_hex(value: Option<&serde_json::Value>) -> Result<Vec<u8>, String> {
    let body = value
        .and_then(serde_json::Value::as_str)
        .filter(|b| {
            b.len() <= 131_072
                && b.len().is_multiple_of(2)
                && b.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .ok_or_else(|| "invalid_argument".to_owned())?;
    Ok((0..body.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&body[i..i + 2], 16).expect("validated hex"))
        .collect())
}

fn packet_timeout(params: &serde_json::Value) -> Result<u64, String> {
    let opts = params
        .get("opts")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "invalid_argument".to_owned())?;
    if opts.keys().any(|key| key != "timeout_ms") {
        return Err("invalid_argument".into());
    }
    match opts.get("timeout_ms") {
        None => Ok(1000),
        Some(ms) => ms
            .as_u64()
            .filter(|ms| *ms <= 600_000)
            .ok_or_else(|| "invalid_argument".to_owned()),
    }
}

fn packet_result(
    packet: janus_services::Packet,
    operation: &str,
) -> Result<serde_json::Value, String> {
    let value_hex = bytes(&packet.payload);
    let timestamp_unix_ms = janus_core::time::unix_ms_at_capture(packet.timestamp);
    match packet.route {
        Wire::Topic(topic) if operation == "next_message" => {
            use janus_services::mqtt::MqttQos;
            let qos = packet.mqtt_qos.map(|qos| match qos {
                MqttQos::AtMostOnce => 0,
                MqttQos::AtLeastOnce => 1,
                MqttQos::ExactlyOnce => 2,
            });
            Ok(
                serde_json::json!({ "topic": topic, "qos": qos, "retain": packet.retain,
                "value_hex": value_hex, "timestamp_unix_ms": timestamp_unix_ms }),
            )
        }
        Wire::Gatt {
            service,
            characteristic,
        } if operation == "next_notification" => Ok(
            serde_json::json!({ "service_uuid": format!("{service:032x}"),
                "characteristic_uuid": format!("{characteristic:032x}"),
                "value_hex": value_hex, "timestamp_unix_ms": timestamp_unix_ms }),
        ),
        _ => Err("invalid_route".into()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Check,
    Preview,
    Live,
}
fn approved_secondary_ble(options: &Options) -> Option<(String, janus_services::ble::Path)> {
    let p = &options.params;
    let alias = p.get("ble_notify_alias")?.as_str()?.trim();
    if !alias.starts_with("ble:") {
        return None;
    }
    let (path, _) = parse_ble_read(&serde_json::json!({
        "path": {"service_uuid":p.get("ble_notify_service_uuid")?.as_str()?.trim(),
                 "characteristic_uuid":p.get("ble_notify_characteristic_uuid")?.as_str()?.trim()},
        "opts": {}
    }))
    .ok()?;
    Some((alias.to_owned(), path))
}

fn parse_parameters(text: &str, options: &mut Options) -> Result<(), ()> {
    use serde_json::Value;
    if text.len() > 16384 {
        return Err(());
    }
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        let (key, value) = line.split_once('=').ok_or(())?;
        let (key, ty) = key.split_once(':').unwrap_or((key, "string"));
        let key = key.trim();
        if key.is_empty() || options.params.contains_key(key) {
            return Err(());
        }
        let field = match ty.trim() {
            "string" => Value::String(value.to_owned()),
            "int" => Value::from(value.trim().parse::<i64>().map_err(|_| ())?),
            "number" => Value::Number(
                serde_json::Number::from_f64(value.trim().parse().map_err(|_| ())?).ok_or(())?,
            ),
            "bool" => Value::from(value.trim().parse::<bool>().map_err(|_| ())?),
            "hex" => {
                let s = value.split_ascii_whitespace().collect::<String>();
                if !s.len().is_multiple_of(2) || !s.bytes().all(|v| v.is_ascii_hexdigit()) {
                    return Err(());
                }
                Value::Array(
                    (0..s.len())
                        .step_by(2)
                        .map(|i| {
                            u8::from_str_radix(&s[i..i + 2], 16)
                                .map(Value::from)
                                .map_err(|_| ())
                        })
                        .collect::<Result<_, _>>()?,
                )
            }
            _ => return Err(()),
        };
        options.params.insert(key.to_owned(), field);
    }
    Ok(())
}
fn lua_failure(
    operation: janus_core::diagnostic::Operation,
    reason: janus_core::diagnostic::Reason,
) -> janus_core::diagnostic::DiagnosticId {
    use janus_core::diagnostic::{Domain, Incident, Severity, report};
    report(Incident::new(
        Domain::Lua,
        operation,
        reason,
        Severity::Warn,
    ))
}

fn worker_failure(error: &str) -> Option<janus_core::diagnostic::Reason> {
    use janus_core::diagnostic::Reason;
    Some(match error {
        "cancelled" => return None,
        "timeout" => Reason::Timeout,
        WORKER_MISMATCH => Reason::WorkerMismatch,
        _ => Reason::Failed,
    })
}

fn publish_lua_launch_failure(app: &mut JanusApp, origin: AnyWindowHandle) {
    if let Some(ws) = app.toolbox.automation.as_mut() {
        let note = take_operation_failure(&mut ws.notice);
        let incident = ws.lua.diagnostic;
        publish_failure(app, origin, note, incident);
    }
}

fn launch(app: &mut JanusApp, action: Action, origin: AnyWindowHandle, cx: &mut Context<JanusApp>) {
    use janus_core::diagnostic::{Operation, Reason};
    let Some(path) = worker_path() else {
        if let Some(ws) = app.toolbox.automation.as_mut() {
            ws.lua.diagnostic = Some(lua_failure(Operation::Launch, Reason::Unavailable));
            ws.notice = Some(("Lua 组件不可用", "Lua worker unavailable"));
            publish_lua_launch_failure(app, origin);
            cx.notify();
        }
        return;
    };
    let Some(owner) = app.toolbox.automation.as_ref().map(|ws| ws.owner) else {
        return;
    };
    if current_editor(app, owner).is_none() {
        return;
    }
    if action == Action::Live
        && let Some(ws) = app.toolbox.automation.as_mut()
        && !ws.saved_library_current()
    {
        ws.refresh_saved_library();
        ws.lua.diagnostic = Some(lua_failure(Operation::Launch, Reason::Unavailable));
        ws.notice = Some(("无法启动", "Could not start"));
        publish_lua_launch_failure(app, origin);
        cx.notify();
        return;
    }
    let Some(ws) = app.toolbox.automation.as_ref() else {
        return;
    };
    if ws.lua.cancel.is_some() {
        return;
    }
    let script = ws.lua.source.read(cx).value().to_string();
    let sample = ws.lua.sample.read(cx).value().to_string();
    let key = ws.key;
    let rights = &ws.lua.grant;
    let valid = rights.current(&script, key);
    let mut options = Options {
        read: action == Action::Preview || valid && rights.read,
        write: action == Action::Preview || valid && rights.write,
        check_only: action == Action::Check,
        ..Default::default()
    };
    if action != Action::Check {
        let params = ws.lua.parameters.read(cx).value();
        if parse_parameters(&params, &mut options).is_err() {
            app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                Some(lua_failure(Operation::Launch, Reason::Invalid));
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("参数无效", "Invalid parameters"));
            publish_lua_launch_failure(app, origin);
            cx.notify();
            return;
        }
        if let Some(command) = &ws.lua.command {
            let Ok(bytes) = command.compile() else { return };
            options.commands.insert("selected".to_string(), bytes);
        }
    }
    let opening = rights.opening.clone();
    let mut live = None;
    if action == Action::Live {
        let Some((key, (request, rx))) = key.zip(ws.routes(app, cx)) else {
            return;
        };
        let bound = ws.lua.selected.as_ref().and_then(|(id, rev)| {
            ws.library
                .scripts
                .iter()
                .find(|s| s.id == *id && s.revision == *rev && !s.archived)
        });
        // A manual, explicitly granted launch may use an unbound draft. A
        // saved binding must still match exactly; a removed revision is stale.
        if ws.lua.selected.is_some() && bound.is_none()
            || bound
                .and_then(|s| s.binding.as_ref())
                .is_some_and(|binding| {
                    app.service
                        .automation_validate_device_binding(key, &request.route, &rx, Some(binding))
                        .is_err()
                })
        {
            app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                Some(lua_failure(Operation::Launch, Reason::Unavailable));
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("会话不可用", "Session unavailable"));
            publish_lua_launch_failure(app, origin);
            cx.notify();
            return;
        }
        if ws
            .lua
            .command
            .as_ref()
            .and_then(|cmd| cmd.binding.as_ref())
            .is_some_and(|binding| {
                app.service
                    .automation_validate_device_binding(key, &request.route, &rx, Some(binding))
                    .is_err()
            })
        {
            app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                Some(lua_failure(Operation::Launch, Reason::Unavailable));
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("会话不可用", "Session unavailable"));
            publish_lua_launch_failure(app, origin);
            cx.notify();
            return;
        }
        if rights.routes.as_ref() != Some(&(request.route.clone(), rx.clone()))
            || (!options.read
                && !options.write
                && !rights.opening.iter().any(|g| {
                    g.candidate.purpose().is_some()
                        || matches!(g.candidate, open_ui::Candidate::ModbusSimulator)
                }))
        {
            return;
        }
        let targets = app.devices_ui.automation_targets(&app.service);
        let build_meta = |key, id, read, write| {
            let transport = device_transport(&app.service, key)?;
            if transport == "rtt" && write && !app.devices_ui.rtt_automation_write_allowed(key) {
                return None;
            }
            Some(Device {
                id,
                name: targets.iter().find(|(k, _)| *k == key)?.1.clone(),
                transport: transport.into(),
                read,
                write,
            })
        };
        let planned = (|| {
            let primary = build_meta(key, "current".into(), options.read, options.write)?;
            let mut metadata = vec![primary];
            let mut requests = vec![(key, request, rx)];
            for grant in &rights.additional {
                let (req, candidates) = app.devices_ui.automation_routes(grant.key, cx)?;
                let rx = chosen_rx(ws.lua.extra_rx.get(&grant.key), &candidates)?;
                if (&req.route, &rx) != (&grant.route.0, &grant.route.1) {
                    return None;
                }
                metadata.push(build_meta(
                    grant.key,
                    metadata.len().to_string(),
                    grant.read,
                    grant.write,
                )?);
                requests.push((grant.key, req, rx));
            }
            Some((metadata, requests))
        })();
        let extras = rights.additional.clone();
        let Some((metadata, requests)) = planned else {
            app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                Some(lua_failure(Operation::Launch, Reason::Unavailable));
            app.toolbox.automation.as_mut().unwrap().notice =
                Some(("会话不可用", "Session unavailable"));
            publish_lua_launch_failure(app, origin);
            cx.notify();
            return;
        };
        let primary_tx = requests[0].1.route.clone();
        let ble_services = metadata
            .iter()
            .zip(requests.iter())
            .filter(|(dev, _)| dev.transport == "ble")
            .map(|(dev, (key, _, _))| (dev.id.clone(), ble_catalog(&app.service, *key)))
            .collect();
        match app
            .service
            .automation_external_batch(requests, Instant::now())
        {
            Ok(hosts) => {
                let mut hosts = hosts.into_iter();
                let primary = hosts.next().expect("validated nonempty roster");
                let others = metadata
                    .iter()
                    .skip(1)
                    .map(|dev| dev.id.clone())
                    .zip(extras.into_iter().zip(hosts))
                    .collect();
                options.transport = metadata[0].transport.clone();
                options.devices = metadata;
                live = Some(Live {
                    primary,
                    primary_read: options.read,
                    primary_write: options.write,
                    primary_tx,
                    ble_services,
                    control: None,
                    typed: Default::default(),
                    listeners: Default::default(),
                    others,
                });
            }
            Err(_) => {
                app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                    Some(lua_failure(Operation::Launch, Reason::Unavailable));
                app.toolbox.automation.as_mut().unwrap().notice =
                    Some(("会话不可用", "Session unavailable"));
                publish_lua_launch_failure(app, origin);
                cx.notify();
                return;
            }
        }
    }
    let cancel = live.as_ref().map_or_else(
        || Arc::new(AtomicBool::new(false)),
        |h| h.primary.cancellation(),
    );
    if let Some(host) = live.as_mut() {
        options.listen_aliases = opening
            .iter()
            .filter(|grant| matches!(grant.candidate, open_ui::Candidate::Listen(_)))
            .map(|grant| grant.candidate.alias())
            .collect();
        options.connect_aliases = opening
            .iter()
            .filter(|grant| {
                !matches!(
                    grant.candidate,
                    open_ui::Candidate::Listen(_) | open_ui::Candidate::ModbusSimulator
                )
            })
            .map(|grant| grant.candidate.alias())
            .collect();
        options.modbus_simulator = opening.iter().any(|g| {
            matches!(g.candidate, open_ui::Candidate::ModbusSimulator) && g.read && !g.write
        });
        options.typed_aliases = opening
            .iter()
            .filter_map(|g| {
                g.candidate
                    .purpose()
                    .map(|purpose| (g.candidate.alias(), purpose))
            })
            .collect();
        let candidates_valid = opening.iter().all(|grant| match &grant.candidate {
            open_ui::Candidate::ModbusSimulator => grant.read && !grant.write,
            open_ui::Candidate::Udp(config) => {
                typed_ui::udp_profile(
                    &ws.lua.udp_bind.read(cx).value(),
                    &ws.lua.udp_peer.read(cx).value(),
                )
                .as_ref()
                    == Some(config)
            }
            open_ui::Candidate::ModbusTcp(addr) | open_ui::Candidate::ModbusTcpWrite(addr) => {
                typed_ui::modbus_endpoint(&ws.lua.modbus_tcp.read(cx).value()) == Some(*addr)
            }
            open_ui::Candidate::Uart(params)
            | open_ui::Candidate::ModbusRtu(params)
            | open_ui::Candidate::ModbusRtuWrite(params) => {
                let current = janus_services::ConnectParams {
                    port_name: params.port_name.clone(),
                    ..app.serial_params.clone()
                };
                &current == params
                    && app
                        .available_ports
                        .iter()
                        .any(|p| p.port_name == params.port_name)
                    && !app
                        .live_configs
                        .values()
                        .any(|p| p.port_name == params.port_name)
            }
            open_ui::Candidate::Tcp(host, port) => app
                .devices_ui
                .lua_tcp_profiles()
                .any(|(h, p)| h == host && p == *port),
            open_ui::Candidate::Ble(..) => app
                .devices_ui
                .lua_ble_profiles(cx)
                .into_iter()
                .map(|(peer, rx, tx)| open_ui::Candidate::Ble(peer, rx, tx))
                .any(|candidate| candidate.same(&grant.candidate)),
            open_ui::Candidate::Listen(addr) => {
                app.devices_ui.lua_tcp_listeners().any(|a| a == *addr)
            }
            open_ui::Candidate::Mqtt(profile, tx, rx) => {
                app.devices_ui.lua_mqtt_profiles().contains(profile)
                    && ws.lua.mqtt_tx.read(cx).value().as_str() == tx
                    && ws.lua.mqtt_rx.read(cx).value().as_str() == rx
            }
        });
        let control = if candidates_valid {
            open_ui::start(
                opening,
                cancel.clone(),
                Instant::now() + Duration::from_millis(options.timeout_ms),
                approved_secondary_ble(&options),
                cx,
            )
        } else {
            Err("profile_unavailable".into())
        };
        match control {
            Ok(control) => host.control = control,
            Err(_) => {
                cancel.store(true, Ordering::Release);
                host.finish(Err("profile unavailable".into()));
                app.toolbox.automation.as_mut().unwrap().lua.diagnostic =
                    Some(lua_failure(Operation::Launch, Reason::Unavailable));
                app.toolbox.automation.as_mut().unwrap().notice =
                    Some(("会话不可用", "Session unavailable"));
                publish_lua_launch_failure(app, origin);
                cx.notify();
                return;
            }
        }
    }
    let ws = app.toolbox.automation.as_mut().unwrap();
    ws.lua.cancel = Some(cancel.clone());
    ws.lua.grant = Grant::default();
    ws.lua.output.clear();
    ws.lua.diagnostic = None;
    ws.notice = None;
    let owner = ws.owner;
    let expected_cancel = cancel.clone();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                let mut preview = Preview {
                    rx: sample.into_bytes().into(),
                    tx: vec![],
                };
                let result = if let Some(mut host) = live {
                    let result = run(&path, &script, &options, &cancel, &mut host);
                    host.finish(
                        result
                            .as_ref()
                            .map_err(|_| "script failed".to_owned())
                            .and_then(|report| {
                                if failed(report) {
                                    Err("script failed".to_owned())
                                } else {
                                    Ok(())
                                }
                            }),
                    );
                    result
                } else {
                    run(&path, &script, &options, &cancel, &mut preview)
                };
                result.map(|report| (failed(&report), output(report, preview)))
            })
            .await;
        let diagnostic = match &result {
            Ok((true, _)) => Some(lua_failure(Operation::Execute, Reason::Failed)),
            Err(error) => {
                worker_failure(error).map(|reason| lua_failure(Operation::Execute, reason))
            }
            _ => None,
        };
        let _ = this.update(cx, |app, cx| {
            if let Some(ws) = app.toolbox.editor_for_mut(owner)
                && ws
                    .lua
                    .cancel
                    .as_ref()
                    .is_some_and(|cancel| Arc::ptr_eq(cancel, &expected_cancel))
            {
                ws.lua.cancel = None;
                ws.lua.diagnostic = diagnostic;
                match result {
                    Ok((failure, rows)) => {
                        ws.lua.output = rows;
                        ws.notice = Some(if failure {
                            ("脚本执行失败", "Script failed")
                        } else if action == Action::Check {
                            ("检查通过", "Check passed")
                        } else {
                            ("已完成", "Completed")
                        });
                    }
                    Err(e) => {
                        ws.notice = Some(if e == "cancelled" {
                            ("已停止", "Stopped")
                        } else if e == "timeout" {
                            ("超时", "Timeout")
                        } else if e == WORKER_MISMATCH {
                            ("Lua 组件版本不匹配", "Lua worker version mismatch")
                        } else {
                            ("脚本执行失败", "Script failed")
                        });
                    }
                }
                let note = take_operation_failure(&mut ws.notice);
                publish_failure(app, origin, note, diagnostic);
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}
fn failed(report: &Report) -> bool {
    report.results.get("ok").and_then(|v| v.as_bool()) == Some(false)
}
fn output(report: Report, preview: Preview) -> Vec<String> {
    let mut rows = report
        .results
        .into_iter()
        .map(|(k, v)| {
            format!(
                "{k}: {}",
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            )
        })
        .collect::<Vec<_>>();
    for b in preview.tx {
        rows.push(format!(
            "TX  {}",
            b.iter()
                .map(|n| format!("{n:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    rows
}
pub(super) fn run_button(ws: &Workspace, en: bool, cx: &mut Ctx<'_>) -> Button {
    let owner = ws.owner;
    let e = &ws.lua;
    let source = e.source.read(cx).value();
    let disabled = e.cancel.is_some()
        || source.trim().is_empty()
        || !e.grant.current(&source, ws.key)
        || !(e.grant.read
            || e.grant.write
            || e.grant.opening.iter().any(|g| {
                g.candidate.purpose().is_some()
                    || matches!(g.candidate, open_ui::Candidate::ModbusSimulator)
            }));
    regular_button(Button::new("lua-run"))
        .label(tr(en, "运行", "Run"))
        .primary()
        .disabled(disabled)
        .on_click(cx.listener(move |app, _, w, cx| {
            if current_editor(app, owner).is_some() {
                launch(app, Action::Live, w.window_handle(), cx)
            }
        }))
}
pub(super) fn view(
    ctx: &PageContext<'_>,
    _area: f32,
    t: Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let tr = |zh, eng| if en { eng } else { zh };
    let ws = ctx.toolbox.automation.as_ref().unwrap();
    let owner = ws.owner;
    let e = &ws.lua;
    let busy = e.cancel.is_some();
    let source = e.source.read(cx).value();
    let blank = source.trim().is_empty();
    let valid = e.grant.current(&source, ws.key);
    let row = || {
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(space::SM))
    };
    let entries = std::iter::once((
        ScriptChoice::Original,
        tr("原草稿", "Original draft").into(),
    ))
    .chain(
        ws.library
            .scripts
            .iter()
            .filter(|s| !s.archived)
            .rev()
            .map(|s| {
                (
                    ScriptChoice::Managed(s.id.clone(), s.revision),
                    format!("{} · v{}", s.name, s.revision),
                )
            }),
    )
    .chain(
        ws.catalog[3]
            .iter()
            .cloned()
            .map(|f| (ScriptChoice::File(f.clone()), f.name)),
    )
    .collect();
    let label = tr("脚本文件", "Script file");
    let selector = select(
        format!("lua-files-{owner}"),
        label,
        label,
        Some(e.file_choice()),
        entries,
        move |app, choice, w, cx| {
            let Some(ws) = current_editor(app, owner) else {
                return;
            };
            let source = match &choice {
                ScriptChoice::Original => Some(Script::default()),
                ScriptChoice::Managed(id, rev) => ws
                    .library
                    .scripts
                    .iter()
                    .find(|s| &s.id == id && s.revision == *rev && !s.archived)
                    .cloned(),
                ScriptChoice::File(file) => ws
                    .file
                    .as_deref()
                    .and_then(|root| load_local_file(root, 3, file).ok())
                    .and_then(|lib| lib.scripts.into_iter().next()),
            };
            if let Some(s) = source {
                ws.lua.choose_file(choice, s, w, cx);
                ws.notice = None;
            } else {
                ws.notice = Some(("导入失败", "Import failed"));
            }
            publish_current_failure(app, w.window_handle());
            cx.notify()
        },
        cx,
    );
    let controls = row()
        .justify_end()
        .child(
            div().min_w(px(MS)).flex_1().child(
                regular_input(&e.name)
                    .aria_label(tr("脚本名称", "Script name"))
                    .w_full(),
            ),
        )
        .child(
            regular_button(Button::new("lua-new"))
                .label(tr("新建", "New"))
                .neutral_outline()
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if let Some(ws) = current_editor(app, owner) {
                        ws.lua.load(Script::default(), w, cx);
                    }
                })),
        )
        .child(
            regular_button(Button::new("lua-save"))
                .label(tr("保存版本", "Save version"))
                .neutral_outline()
                .disabled(blank)
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        save(app, w.window_handle(), cx)
                    }
                })),
        );
    let file_row = row()
        .justify_end()
        .child(div().flex_1().min_w(px(MS)).child(selector))
        .child(refresh_file_button(ws, en, cx))
        .child(
            regular_button(Button::new("lua-import"))
                .neutral_outline()
                .label(tr("导入", "Import"))
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        import_script(app, w, cx)
                    }
                })),
        )
        .child(
            regular_button(Button::new("lua-export"))
                .neutral_outline()
                .label(tr("导出", "Export"))
                .disabled(blank)
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        export_script(app, w.window_handle(), cx)
                    }
                })),
        );
    let mut actions = row().justify_end();
    for (id, label, write) in [
        ("lua-read", tr("读取", "Read"), false),
        ("lua-write", tr("写入", "Write"), true),
    ] {
        actions = actions.child(
            Checkbox::new(id)
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .label(label)
                .checked(valid && if write { e.grant.write } else { e.grant.read })
                .disabled(busy || ws.key.is_none())
                .on_change(cx.listener(move |app, v: &bool, _, cx| {
                    let routes = app
                        .toolbox
                        .automation
                        .as_ref()
                        .and_then(|ws| ws.routes(app, cx))
                        .map(|(req, rx)| (req.route, rx));
                    if let Some(ws) = current_editor(app, owner) {
                        let source = ws.lua.source.read(cx).value().to_string();
                        let g = &mut ws.editor.lua.grant;
                        if !g.current(&source, ws.key) || routes != g.routes {
                            *g = Grant {
                                source,
                                key: ws.key,
                                routes,
                                ..Default::default()
                            };
                        }
                        if write {
                            g.write = *v;
                        } else {
                            g.read = *v;
                        }
                        cx.notify();
                    }
                })),
        );
    }
    for (id, label, action) in [
        ("lua-check", tr("检查", "Check"), Action::Check),
        ("lua-preview", tr("预览", "Preview"), Action::Preview),
    ] {
        actions = actions.child(
            regular_button(Button::new(id))
                .label(label)
                .neutral_outline()
                .disabled(busy || blank)
                .on_click(cx.listener(move |app, _, w, cx| {
                    if current_editor(app, owner).is_some() {
                        launch(app, action, w.window_handle(), cx)
                    }
                })),
        );
    }
    if let Some(cancel) = e.cancel.clone() {
        actions = actions.child(
            regular_button(Button::new("lua-stop"))
                .label(tr("停止", "Stop"))
                .neutral_outline()
                .on_click(move |_, _, _| cancel.store(true, Ordering::Release)),
        );
    }
    if let Some(i) = e.selected.as_ref().and_then(|(id, rev)| {
        ws.library
            .scripts
            .iter()
            .position(|s| s.id == *id && s.revision == *rev)
    }) {
        actions = actions.child(binding_buttons(ws, 3, i, en, cx));
    }
    let mut choices = vec![(None, tr("无", "None").to_owned())];
    choices.extend(
        ws.library
            .commands
            .iter()
            .map(|c| (Some(c.clone()), format!("{} · v{}", c.name, c.revision))),
    );
    let binding = select(
        format!("lua-command-{owner}"),
        tr("命令", "Command"),
        "",
        Some(e.command.clone()),
        choices,
        move |app, cmd, _, cx| {
            if let Some(ws) = current_editor(app, owner) {
                ws.lua.command = cmd;
                ws.lua.grant = Grant::default();
                cx.notify();
            }
        },
        cx,
    );
    let additional = additional_devices(ctx, ws, en, cx);
    let opening = opening_devices(ctx, ws, en, cx);
    let mut page = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .child(file_row)
        .child(controls)
        .child(
            crate::ui::input_surface(Textarea::new(&e.source))
                .aria_label("Lua")
                .w_full()
                .h(px(control::FORM * 6.)),
        )
        .child(tr("预览输入", "Preview input"))
        .child(
            crate::ui::input_surface(Textarea::new(&e.sample))
                .aria_label(tr("预览输入", "Preview input"))
                .w_full()
                .h(px(control::FORM * 2.)),
        )
        .child(tr("命令", "Command"))
        .child(binding)
        .child(tr("参数", "Parameters"))
        .child(
            crate::ui::input_surface(Textarea::new(&e.parameters))
                .aria_label(tr("参数", "Parameters"))
                .w_full()
                .h(px(control::FORM * 2.)),
        )
        .child(actions)
        .children(additional)
        .children(opening);
    for v in e.output.iter().take(64) {
        page = page.child(div().min_w_0().truncate().child(v.clone()));
    }
    card(&t, None, page.into_any_element())
}

fn additional_devices(
    ctx: &PageContext<'_>,
    ws: &Workspace,
    en: bool,
    cx: &mut Ctx<'_>,
) -> Option<Div> {
    let primary = ws.key?;
    let editor = &ws.lua;
    let owner = ws.owner;
    let busy = editor.cancel.is_some();
    let mut targets = ctx.devices_ui.automation_targets(ctx.service);
    targets.retain(|(key, _)| *key != primary && !ctx.service.is_typed_lua_session(*key));
    targets.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.session_id.cmp(&b.0.session_id)));
    if targets.is_empty() {
        return None;
    }
    let mut panel = col().child(tr(en, "联动设备", "Linked devices"));
    for (key, name) in targets {
        let routes = ctx.devices_ui.automation_routes(key, cx);
        let resolved = routes.as_ref().and_then(|(req, candidates)| {
            chosen_rx(editor.extra_rx.get(&key), candidates).map(|rx| (req.route.clone(), rx))
        });
        let granted = editor
            .grant
            .additional
            .iter()
            .find(|g| g.key == key && Some(&g.route) == resolved.as_ref());
        let mut item = line().child(div().flex_1().min_w_0().truncate().child(name));
        if let Some((_, candidates)) = routes
            && candidates.len() > 1
            && !busy
        {
            let entries = candidates
                .into_iter()
                .map(|r| (r.clone(), route_label(&r)))
                .collect();
            item = item.child(select(
                format!("lua-linked-rx-{}-{}", key.session_id, key.epoch),
                "RX",
                "RX",
                editor.extra_rx.get(&key).cloned(),
                entries,
                move |app, selected, _, cx| {
                    if let Some(ws) = current_editor(app, owner)
                        && ws.lua.cancel.is_none()
                    {
                        ws.lua.grant.additional.retain(|g| g.key != key);
                        ws.lua.extra_rx.insert(key, selected);
                        cx.notify();
                    }
                },
                cx,
            ));
        }
        for (write, label) in [
            (false, tr(en, "读取", "Read")),
            (true, tr(en, "写入", "Write")),
        ] {
            item = item.child(
                Checkbox::new(format!(
                    "lua-linked-{}-{}-{write}",
                    key.session_id, key.epoch
                ))
                .label(label)
                .checked(granted.is_some_and(|g| if write { g.write } else { g.read }))
                .disabled(
                    busy || resolved.is_none()
                        || granted.is_none()
                            && editor.grant.additional.len() + editor.grant.opening.len()
                                >= MAX_LUA_DEVICES - 1,
                )
                .on_change(cx.listener(move |app, selected: &bool, _, cx| {
                    let Some(active) = app.toolbox.automation.as_ref().filter(|ws| {
                        ws.owner == owner && ws.key == Some(primary) && ws.lua.cancel.is_none()
                    }) else {
                        return;
                    };
                    let Some((primary_req, primary_rx)) = active.routes(app, cx) else {
                        return;
                    };
                    if app.service.is_typed_lua_session(key) {
                        return;
                    }
                    let Some((req, candidates)) = app.devices_ui.automation_routes(key, cx) else {
                        return;
                    };
                    let Some(rx) = chosen_rx(active.lua.extra_rx.get(&key), &candidates) else {
                        return;
                    };
                    let route = (req.route, rx);
                    let Some(ws) = current_editor(app, owner) else {
                        return;
                    };
                    let source = ws.lua.source.read(cx).value().to_string();
                    let primary_route = (primary_req.route, primary_rx);
                    let grant = &mut ws.lua.grant;
                    if !grant.current(&source, Some(primary))
                        || grant.routes.as_ref() != Some(&primary_route)
                    {
                        *grant = Grant {
                            source,
                            key: Some(primary),
                            routes: Some(primary_route),
                            ..Grant::default()
                        };
                    }
                    grant
                        .additional
                        .retain(|g| g.key != key || g.route == route);
                    if let Some(extra) = grant.additional.iter_mut().find(|g| g.key == key) {
                        if write {
                            extra.write = *selected;
                        } else {
                            extra.read = *selected;
                        }
                    } else if *selected
                        && grant.additional.len() + grant.opening.len() < MAX_LUA_DEVICES - 1
                    {
                        grant.additional.push(ExtraGrant {
                            key,
                            route,
                            read: !write,
                            write,
                        });
                    }
                    grant.additional.retain(|g| g.read || g.write);
                    cx.notify();
                })),
            );
        }
        panel = panel.child(item);
    }
    Some(panel)
}

fn opening_devices(
    ctx: &PageContext<'_>,
    ws: &Workspace,
    en: bool,
    cx: &mut Ctx<'_>,
) -> Option<Div> {
    let primary = ws.key?;
    let editor = &ws.lua;
    let owner = ws.owner;
    let busy = editor.cancel.is_some();
    let has_mqtt = !ctx.devices_ui.lua_mqtt_profiles().is_empty() && !ctx.mock();
    let (tx, rx) = (
        editor.mqtt_tx.read(cx).value(),
        editor.mqtt_rx.read(cx).value(),
    );
    let modbus = editor.modbus_tcp.read(cx).value();
    let bind = editor.udp_bind.read(cx).value();
    let peer = editor.udp_peer.read(cx).value();
    let mut items = open_ui::candidates(ctx, cx, (&tx, &rx), (&modbus, &bind, &peer));
    items.sort_by_key(open_ui::Candidate::alias);
    items.dedup_by(|a, b| a.alias() == b.alias());
    if ctx.mock() {
        return None;
    }
    let mut panel = col().child(tr(en, "可主动连接", "Connectable devices"));
    if has_mqtt {
        let mqtt_topic = |state, label| {
            col().flex_1().min_w(px(MS)).child(label).child(
                regular_input(state)
                    .aria_label(label)
                    .disabled(busy)
                    .w_full(),
            )
        };
        panel = panel.child(
            line()
                .child(mqtt_topic(
                    &editor.mqtt_tx,
                    tr(en, "MQTT 发布主题", "MQTT publish topic"),
                ))
                .child(mqtt_topic(
                    &editor.mqtt_rx,
                    tr(en, "MQTT 订阅主题", "MQTT subscription topic"),
                )),
        );
    }
    let typed_field = |state, label| {
        col().flex_1().min_w(px(MS)).child(label).child(
            regular_input(state)
                .aria_label(label)
                .disabled(busy)
                .w_full(),
        )
    };
    panel = panel.child(
        col()
            .child(tr(
                en,
                "专用连接（仅本地网段）",
                "Typed connections (local networks only)",
            ))
            .child(typed_field(
                &editor.modbus_tcp,
                tr(en, "Modbus TCP 数字地址", "Modbus TCP numeric endpoint"),
            ))
            .child(
                line()
                    .child(typed_field(
                        &editor.udp_bind,
                        tr(en, "UDP 本地地址", "UDP local endpoint"),
                    ))
                    .child(typed_field(
                        &editor.udp_peer,
                        tr(en, "UDP 固定对端（可空）", "UDP fixed peer (optional)"),
                    )),
            ),
    );
    for candidate in items {
        let label = candidate.label();
        let alias = candidate.alias();
        let granted = editor
            .grant
            .opening
            .iter()
            .find(|g| g.candidate.same(&candidate));
        let mut row = line().child(div().min_w_0().flex_1().truncate().child(label));
        let choices: Vec<_> = match candidate.purpose() {
            Some(janus_automation_lua::TypedPurpose::UdpFixedPeer) => {
                vec![(false, tr(en, "固定对端收发", "Fixed-peer I/O"))]
            }
            Some(janus_automation_lua::TypedPurpose::UdpReceiveOnly) => {
                vec![(false, tr(en, "仅接收", "Receive only"))]
            }
            Some(
                janus_automation_lua::TypedPurpose::ModbusTcpWrite
                | janus_automation_lua::TypedPurpose::ModbusRtuWrite,
            ) => {
                vec![(
                    false,
                    tr(en, "读 / 逐笔确认写", "Read / confirm each write"),
                )]
            }
            Some(_) => vec![(false, tr(en, "只读查询", "Read-only queries"))],
            None if matches!(candidate, open_ui::Candidate::ModbusSimulator) => {
                vec![(false, tr(en, "管理本地模拟器", "Manage local simulator"))]
            }
            None => vec![
                (false, tr(en, "读取", "Read")),
                (true, tr(en, "写入", "Write")),
            ],
        };
        for (write, label) in choices {
            let candidate = candidate.clone();
            row = row.child(
                Checkbox::new(format!("lua-open-{alias}-{write}"))
                    .label(label)
                    .checked(granted.is_some_and(|g| if write { g.write } else { g.read }))
                    .disabled(
                        busy || write
                            && candidate.requires_read()
                            && !granted.is_some_and(|g| g.read)
                            || granted.is_none()
                                && editor.grant.additional.len() + editor.grant.opening.len()
                                    >= MAX_LUA_DEVICES - 1,
                    )
                    .on_change(cx.listener(move |app, set: &bool, _, cx| {
                        let Some((req, rx)) = app
                            .toolbox
                            .automation
                            .as_ref()
                            .filter(|ws| {
                                ws.owner == owner
                                    && ws.key == Some(primary)
                                    && ws.lua.cancel.is_none()
                            })
                            .and_then(|active| active.routes(app, cx))
                        else {
                            return;
                        };
                        let Some(ws) = current_editor(app, owner) else {
                            return;
                        };
                        let source = ws.lua.source.read(cx).value().to_string();
                        let routes = (req.route, rx);
                        let grant = &mut ws.lua.grant;
                        if !grant.current(&source, Some(primary))
                            || grant.routes.as_ref() != Some(&routes)
                        {
                            *grant = Grant {
                                source,
                                key: Some(primary),
                                routes: Some(routes),
                                ..Grant::default()
                            };
                        }
                        grant.opening.retain(|g| {
                            g.candidate.alias() != candidate.alias() || g.candidate.same(&candidate)
                        });
                        if let Some(g) = grant
                            .opening
                            .iter_mut()
                            .find(|g| g.candidate.same(&candidate))
                        {
                            if write {
                                g.write = *set;
                            } else {
                                g.read = *set;
                                if !*set && g.candidate.requires_read() {
                                    g.write = false;
                                }
                            }
                        } else if *set
                            && grant.additional.len() + grant.opening.len() < MAX_LUA_DEVICES - 1
                        {
                            grant.opening.push(open_ui::Grant {
                                candidate: candidate.clone(),
                                read: !write,
                                write,
                            });
                        }
                        grant.opening.retain(|g| g.read || g.write);
                        cx.notify();
                    })),
            );
        }
        panel = panel.child(row);
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::{Options, parse_parameters};

    #[test]
    fn secondary_notification_permission_requires_a_typed_alias_and_exact_uuid_pair() {
        use super::{Options, approved_secondary_ble, parse_parameters};
        let mut valid = Options::default();
        parse_parameters(
            concat!(
                "ble_notify_alias=ble:fixture\n",
                "ble_notify_service_uuid=0000180f-0000-1000-8000-00805f9b34fb\n",
                "ble_notify_characteristic_uuid=00002a1900001000800000805f9b34fb"
            ),
            &mut valid,
        )
        .unwrap();
        let (alias, path) = approved_secondary_ble(&valid).unwrap();
        assert_eq!(alias, "ble:fixture");
        assert_ne!(path.service, 0);
        assert_ne!(path.characteristic, 0);
        valid.params.insert(
            "ble_notify_alias".to_owned(),
            serde_json::json!("tcp:fixture"),
        );
        assert!(approved_secondary_ble(&valid).is_none());
        valid.params.insert(
            "ble_notify_alias".to_owned(),
            serde_json::json!("ble:fixture"),
        );
        valid.params.insert(
            "ble_notify_service_uuid".to_owned(),
            serde_json::json!("180f"),
        );
        assert!(approved_secondary_ble(&valid).is_none());
    }

    #[test]
    fn ble_read_reply_preserves_binary_and_empty_values() {
        use super::ble_read_reply;
        use serde_json::json;
        assert_eq!(
            ble_read_reply(&[0, 127, 255, 0]),
            json!({"value_hex":"007FFF00"})
        );
        assert_eq!(ble_read_reply(&[]), json!({"value_hex":""}));
    }

    #[test]
    fn ble_read_requires_exact_uuid_shapes_options_and_timeout() {
        use super::parse_ble_read;
        use serde_json::json;

        let path = json!({
            "service_uuid": "0000180f-0000-1000-8000-00805F9B34FB",
            "characteristic_uuid": "00002a1900001000800000805f9b34fb"
        });
        let (parsed, default_timeout) = parse_ble_read(&json!({"path":path,"opts":{}})).unwrap();
        assert_eq!(parsed.service, 0x0000180f00001000800000805f9b34fb);
        assert_eq!(parsed.characteristic, 0x00002a1900001000800000805f9b34fb);
        assert_eq!(default_timeout, 1000);
        assert_eq!(
            parse_ble_read(&json!({"path":path,"opts":{"timeout_ms":600000}}))
                .unwrap()
                .1,
            600000
        );
        for invalid in [
            json!({ "path": path }),
            json!({ "path": path, "opts": {}, "route": "override" }),
            json!({ "path": path, "opts": { "cache": true } }),
            json!({ "path": path, "opts": { "timeout_ms": 0 } }),
            json!({ "path": path, "opts": { "timeout_ms": 600001 } }),
            json!({ "path": path, "opts": { "timeout_ms": 1.5 } }),
            json!({ "path": path, "opts": { "timeout_ms": "123" } }),
            json!({
                "path": {"service_uuid":"180f","characteristic_uuid":path["characteristic_uuid"]},
                "opts":{}
            }),
            json!({
                "path": {"service_uuid":"0000180-f0000-1000-8000-00805F9B34FB","characteristic_uuid":path["characteristic_uuid"]},
                "opts":{}
            }),
            json!({
                "path": {"service_uuid":path["service_uuid"],"characteristic_uuid":path["characteristic_uuid"],"index":1},
                "opts":{}
            }),
        ] {
            assert_eq!(
                parse_ble_read(&invalid),
                Err("invalid_argument"),
                "{invalid}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "explicit Windows COM9/COM10 virtual loopback fixture only"]
    fn worker_uses_both_virtual_uart_routes() {
        use super::*;
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let path = std::path::PathBuf::from(std::env::var_os("JANUS_TEST_LUA_WORKER").unwrap());
        let mut app = AppService::new();
        let key = ["COM9", "COM10"].map(|port| {
            let dev = app
                .connect(janus_services::ConnectParams {
                    port_name: port.into(),
                    ..Default::default()
                })
                .unwrap();
            app.session_key(dev).unwrap()
        });
        let now = Instant::now();
        let requests = key
            .iter()
            .map(|&k| (k, SendRequest::bytes(Vec::new()), Wire::Default))
            .collect();
        let mut hosts = app
            .automation_external_batch(requests, now)
            .unwrap()
            .into_iter();
        let primary = hosts.next().unwrap();
        let other = hosts.next().unwrap();
        let cancel = primary.cancellation();
        let mut live = Live {
            primary,
            primary_read: true,
            primary_write: true,
            primary_tx: Wire::Default,
            ble_services: Default::default(),
            control: None,
            typed: Default::default(),
            listeners: Default::default(),
            others: [(
                "1".into(),
                (
                    ExtraGrant {
                        key: key[1],
                        route: (Wire::Default, Wire::Default),
                        read: true,
                        write: true,
                    },
                    other,
                ),
            )]
            .into_iter()
            .collect(),
        };
        let options = Options {
            read: true,
            write: true,
            transport: "uart".into(),
            devices: [("current", "COM9"), ("1", "COM10")]
                .into_iter()
                .map(|(id, name)| Device {
                    id: id.into(),
                    name: name.into(),
                    transport: "uart".into(),
                    read: true,
                    write: true,
                })
                .collect(),
            ..Options::default()
        };
        let script = r#"
assert(#janus.serial.list() == 2)
local a = janus.device.current()
local b = assert(janus.device.attach(assert(janus.device.find("COM10"))))
assert(a:send_text("一"))
assert(b:read(3, 2000) == janus.from_hex("E4B880"))
assert(b:set_encoding("GBK"))
assert(b:send_text("一"))
assert(a:read(2, 2000) == janus.from_hex("D2BB"))
janus.finish(true, "uart_pair")
"#;
        let worker = std::thread::spawn(move || {
            let result = run(&path, script, &options, &cancel, &mut live);
            live.finish(result.as_ref().map(|_| ()).map_err(Clone::clone));
            result
        });
        let deadline = now + Duration::from_secs(6);
        while !worker.is_finished() {
            app.pump();
            app.automation_tick(Instant::now());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(worker.join().unwrap().unwrap().results["code"], "uart_pair");
    }

    #[test]
    #[ignore = "requires the separately built Lua worker and local TCP loopback"]
    fn two_tcp_sessions_are_isolated_through_the_worker() {
        two_stream_sessions_through_worker(false);
    }

    #[test]
    #[ignore = "requires the separately built Lua worker and local TCP loopback"]
    fn rtt_and_tcp_sessions_are_isolated_through_the_worker() {
        two_stream_sessions_through_worker(true);
    }

    fn two_stream_sessions_through_worker(primary_rtt: bool) {
        use super::*;
        use std::{
            io::{Read, Write},
            net::{Ipv4Addr, TcpListener},
            time::Duration,
        };

        let path = std::path::PathBuf::from(std::env::var_os("JANUS_TEST_LUA_WORKER").unwrap());
        let mut app = AppService::new();
        let mut pairs = Vec::new();
        for index in 0..2 {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let addr = socket.local_addr().unwrap();
            let id = if primary_rtt && index == 0 {
                let target = janus_services::NetworkTarget::RttBridge(addr)
                    .open()
                    .unwrap();
                app.attach_network(target).unwrap().session_id
            } else {
                app.connect_tcp(addr).unwrap()
            };
            let (peer, _) = socket.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            pairs.push((app.session_key(id).unwrap(), peer));
        }
        let until = Instant::now() + Duration::from_secs(5);
        while !pairs.iter().all(|(k, _)| {
            app.live_session(*k)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
        }) {
            app.pump();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(3));
        }
        let requests = pairs
            .iter()
            .map(|(k, _)| (*k, SendRequest::bytes(Vec::new()), Wire::Default))
            .collect();
        let mut hosts = app
            .automation_external_batch(requests, Instant::now())
            .unwrap()
            .into_iter();
        let first = hosts.next().unwrap();
        let second = hosts.next().unwrap();
        let cancel = first.cancellation();
        let mut host = Live {
            primary: first,
            primary_read: true,
            primary_write: true,
            primary_tx: Wire::Default,
            ble_services: Default::default(),
            control: None,
            typed: Default::default(),
            listeners: Default::default(),
            others: [(
                "1".into(),
                (
                    ExtraGrant {
                        key: pairs[1].0,
                        route: (Wire::Default, Wire::Default),
                        read: true,
                        write: true,
                    },
                    second,
                ),
            )]
            .into_iter()
            .collect(),
        };
        let transport = device_transport(&app, pairs[0].0).unwrap();
        assert_eq!(transport, if primary_rtt { "rtt" } else { "tcp" });
        if primary_rtt {
            assert!(app.live_device_identity(pairs[0].0).is_none());
        }
        let device = |id: &str, name: &str, transport: &str| Device {
            id: id.to_owned(),
            name: name.to_owned(),
            transport: transport.to_owned(),
            read: true,
            write: true,
        };
        let options = Options {
            read: true,
            write: true,
            transport: transport.into(),
            devices: vec![
                device("current", "primary", transport),
                device("1", "secondary", "tcp"),
            ],
            ..Options::default()
        };
        let script = r#"
local primary = janus.device.current()
local ref = assert(janus.device.find("secondary"))
local secondary = assert(janus.device.attach(ref))
assert(primary:get_encoding() == "UTF-8")
secondary:set_encoding("GBK")
janus.send_text("一")
secondary:send_text("一")
local a = assert(primary:read(2, 2000))
local b = assert(secondary:read(2, 2000))
assert(a == "P1" and b == "P2")
local proto = assert(janus.protocol.bind(primary, "line-delimited", {pattern=",", mapping="1:x,2:y"}))
assert(proto:send_frame({text="REQUEST"}))
local frame = assert(proto:next_frame({timeout_ms=2000}))
assert(frame.fields[1][1] == "x" and frame.fields[1][2] == 12)
assert(frame.fields[2][1] == "y" and frame.fields[2][2] == 34)
janus.finish(true, "two_tcp")
"#;
        let worker = std::thread::spawn(move || {
            let result = run(&path, script, &options, &cancel, &mut host);
            host.finish(result.as_ref().map(|_| ()).map_err(Clone::clone));
            result
        });
        let peers: Vec<_> = pairs
            .into_iter()
            .zip([(&[0xE4, 0xB8, 0x80][..], b"P1"), (&[0xD2, 0xBB][..], b"P2")])
            .map(|((_, mut peer), (expected, response))| {
                std::thread::spawn(move || {
                    let mut actual = vec![0; expected.len()];
                    peer.read_exact(&mut actual).unwrap();
                    assert_eq!(actual, expected);
                    peer.write_all(response).unwrap();
                    if response == b"P1" {
                        let mut command = [0; 8];
                        peer.read_exact(&mut command).unwrap();
                        assert_eq!(&command, b"REQUEST\n");
                        peer.write_all(b"12,34\n").unwrap();
                    }
                    peer
                })
            })
            .collect();
        let until = Instant::now() + Duration::from_secs(6);
        while !worker.is_finished() {
            app.pump();
            app.automation_tick(Instant::now());
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(3));
        }
        let report = worker.join().unwrap().unwrap();
        assert_eq!(report.results["code"], "two_tcp");
        for peer in peers {
            drop(peer.join().unwrap());
        }
    }
    #[test]
    fn typed_lua_input() {
        let mut o = Options::default();
        parse_parameters(
            "msg=A=B\nx:int=-2\ny:number=0.2\nflag:bool=true\ndata:hex=00 ff",
            &mut o,
        )
        .unwrap();
        assert_eq!(o.params["msg"], "A=B");
        assert_eq!(o.params["x"], -2);
        assert_eq!(o.params["y"], 0.2);
        assert_eq!(o.params["flag"], true);
        assert_eq!(o.params["data"], serde_json::json!([0, 255]));
        for invalid in [
            "k:hex=0",
            "k:int=2.3",
            "k:bool=yes",
            "k:number=NaN",
            "a=1\na=2",
            "=nil",
        ] {
            assert!(parse_parameters(invalid, &mut Options::default()).is_err());
        }
    }
}
