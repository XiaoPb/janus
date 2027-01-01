//! R6 real sessions. Editor values are drafts, never transport operations.
use super::parity::{heading, hint, panel, row, stack};
use super::*;
use crate::operation_notice::{Notice as OperationNotice, NoticeKind, NoticeScope};
use crate::{Route, pages::choice::select};
use janus_services::{
    CommandPreview, ProtocolCommand, ProtocolConfig, ProtocolDescriptor, ProtocolSnapshot,
    StreamBinding, TransportState,
    line_rules::{
        DelimitedFormat, LineKind, LineRule, LineSource, PayloadSelector, TextPayloadBase,
    },
    simple_schema::{self, Rule},
};

use advanced::{Options, Prefix};

const FIELD_MIN_WIDTH: f32 = 182.;
const FIELD_MAX_WIDTH: f32 = 292.;

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

fn protocol_operation_error(
    app: &mut JanusApp,
    window: gpui_kit::AnyWindowHandle,
    detail: impl Into<String>,
) {
    app.enqueue_notice(
        OperationNotice::new(
            NoticeKind::Error,
            wf(app.language, "协议", "Protocol"),
            detail,
        )
        .scope(NoticeScope::Window(window)),
    );
}

fn defaults(id: &str) -> (String, String) {
    let Some(form) = simple_schema::builtin(id) else {
        return Default::default();
    };
    let Some(pattern) = form.fields.first() else {
        return Default::default();
    };
    (
        pattern.default.clone(),
        form.fields
            .get(1)
            .map(|f| f.default.clone())
            .unwrap_or_default(),
    )
}
fn bind_simple(
    service: &mut janus_services::AppService,
    b: StreamBinding,
    id: &str,
    pattern: &str,
    mapping: &str,
    options: &Options,
) -> Result<StreamBinding, String> {
    if advanced::supported(id) && (options.named || options.prefix != Prefix::None) {
        return service
            .bind_protocol_config(b, config_with_options(id, pattern, mapping, options)?)
            .map_err(|err| err.to_string());
    }
    let rule = simple_schema::parse(id, pattern, mapping).map_err(|err| err.to_string())?;
    match rule {
        Rule::Json { pointer, channel } => service.bind_protocol(
            b,
            id,
            1,
            Some(janus_services::NumericMapping {
                pointer: &pointer,
                channel: &channel,
            }),
        ),
        Rule::Plain => service.bind_protocol(b, id, 1, None),
        Rule::Line(line) => service.bind_protocol_config(
            b,
            ProtocolConfig {
                id: id.into(),
                version: 1,
                line: Some(line),
            },
        ),
    }
    .map_err(|err| err.to_string())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    SampleSize,
    HexBytes,
    InvalidRule,
    Decode,
    Apply,
    CommandSize,
    Encode,
    Send,
    Submitted,
}

impl Notice {
    fn label(self, language: Language) -> &'static str {
        let (zh, en) = match self {
            Self::SampleSize => ("1–4096 B", "1–4096 B"),
            Self::HexBytes => (
                "请输入完整的十六进制字节",
                "Enter complete hexadecimal bytes",
            ),
            Self::InvalidRule => ("解析规则无效", "Invalid parsing rule"),
            Self::Decode => ("试解失败", "Decode failed"),
            Self::Apply => (
                "无法应用规则，请检查配置和连接",
                "Cannot apply the rule; check settings and connection",
            ),
            Self::CommandSize => ("4096 B", "4096 B"),
            Self::Encode => ("无法编码，请检查命令", "Cannot encode; check the command"),
            Self::Send => ("发送失败，请检查连接", "Send failed; check the connection"),
            Self::Submitted => ("已提交发送", "Send submitted"),
        };
        wf(language, zh, en)
    }
}

#[cfg(test)]
fn preview_line(
    id: &str,
    pattern: &str,
    mapping: &str,
    sample: &str,
) -> Result<ProtocolSnapshot, Notice> {
    preview_with_options(id, pattern, mapping, sample, &Options::default())
}

fn preview_with_options(
    id: &str,
    pattern: &str,
    mapping: &str,
    sample: &str,
    options: &Options,
) -> Result<ProtocolSnapshot, Notice> {
    if sample.is_empty() || sample.len() > MAX_PREVIEW_TEXT {
        return Err(Notice::SampleSize);
    }
    let config =
        || config_with_options(id, pattern, mapping, options).map_err(|_| Notice::InvalidRule);
    if binary(id) {
        let bytes = decode_hex(sample).map_err(|_| Notice::HexBytes)?;
        return janus_services::preview_protocol(config()?, &bytes).map_err(|_| Notice::Decode);
    }
    let mut bytes = if id == "json-lines" {
        sample.as_bytes().to_vec()
    } else {
        expand_input(sample)
    };
    if bytes.last() != Some(&b'\n') {
        bytes.push(b'\n');
    }
    if id == "json-lines" && options.prefix == Prefix::None {
        let Rule::Json { pointer, channel } =
            simple_schema::parse(id, pattern, mapping).map_err(|_| Notice::InvalidRule)?
        else {
            return Err(Notice::InvalidRule);
        };
        janus_services::preview_json_lines(&pointer, &channel, &bytes).map_err(|_| Notice::Decode)
    } else {
        janus_services::preview_protocol(config()?, &bytes).map_err(|_| Notice::Decode)
    }
}
fn config(id: &str, pattern: &str, mapping: &str) -> Result<ProtocolConfig, String> {
    config_with_options(id, pattern, mapping, &Options::default())
}

fn config_with_options(
    id: &str,
    pattern: &str,
    mapping: &str,
    options: &Options,
) -> Result<ProtocolConfig, String> {
    if advanced::supported(id) && (options.named || options.prefix != Prefix::None) {
        let selector = options.selector();
        let rule = if id == "line-delimited" {
            simple_schema::parse_log_delimited(selector, pattern, mapping, options.named)
        } else {
            simple_schema::parse_text_payload(id, selector, pattern, mapping)
        }
        .map_err(|err| err.to_string())?;
        let Rule::Line(line) = rule else {
            return Err("Invalid payload configuration".into());
        };
        return Ok(ProtocolConfig {
            id: id.into(),
            version: 1,
            line: Some(line),
        });
    }
    let line = if matches!(
        id,
        "line-delimited" | "line-regex" | "wave-regex" | "wave-binary" | "native-frame"
    ) {
        let Rule::Line(rule) =
            simple_schema::parse(id, pattern, mapping).map_err(|err| err.to_string())?
        else {
            return Err("Invalid field mapping".into());
        };
        Some(rule)
    } else if id == "json-lines" {
        return Err("JSON Lines requires an explicit pointer and channel".into());
    } else {
        None
    };
    Ok(ProtocolConfig {
        id: id.into(),
        version: 1,
        line,
    })
}

#[path = "advanced.rs"]
mod advanced;
#[path = "declaration.rs"]
mod declaration;
#[cfg(debug_assertions)]
#[path = "fixture.rs"]
mod fixture;
#[path = "profile.rs"]
mod profile;
#[path = "workspace.rs"]
mod workspace;
pub(crate) use workspace::publish_local;
pub(crate) use workspace::{dashboard as board_fields, local_path};

#[path = "sidebar.rs"]
mod sidebar;
pub(crate) use sidebar::{applied_protocol_name, protocol_sidebar, waveform_action};

type AppliedDraft = (StreamBinding, String, String, Options);

pub(super) struct Editor {
    sidebars: std::collections::HashMap<u64, sidebar::Draft>,
    popups: std::collections::HashMap<u64, sidebar::Popup>,
    revision: u64,
    declaration: Option<declaration::Draft>,
    show_declaration: bool,
    desk: workspace::Desk,
    by_function: bool,
    busy: bool,
    target: Option<StreamBinding>,
    gatt: Option<(StreamBinding, [janus_services::ble::Path; 2])>,
    id: &'static str,
    pattern: Entity<InputState>,
    mapping: Entity<InputState>,
    prefix: Prefix,
    named: bool,
    parameter: Entity<InputState>,
    sample: Entity<InputState>,
    command: Entity<InputState>,
    params: Entity<InputState>,
    preview: Option<CommandPreview>,
    field: Option<(String, String)>,
    feedback: Option<String>,
    result: Option<Result<Vec<String>, Notice>>,
    message: Option<Notice>,
    applied: std::collections::HashMap<u64, AppliedDraft>,
}
impl Editor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let mut input = |value: &'static str| {
            let field = cx.new(|cx| InputState::new(w, cx).default_value(value));
            cx.subscribe_in(&field, w, |app, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    app.protocol_panel.live.invalidate();
                    cx.notify();
                }
            })
            .detach();
            field
        };
        Self {
            revision: 0,
            sidebars: Default::default(),
            popups: Default::default(),
            declaration: None,
            show_declaration: false,
            desk: workspace::Desk::default(),
            by_function: false,
            busy: false,
            target: None,
            gatt: None,
            id: "plain-text",
            pattern: input(""),
            mapping: input(""),
            prefix: Prefix::None,
            named: false,
            parameter: input(""),
            sample: input(""),
            command: input(""),
            params: input(""),
            preview: None,
            field: None,
            feedback: None,
            result: None,
            message: None,
            applied: Default::default(),
        }
    }
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.preview = None;
        self.feedback = None;
        self.result = None;
        self.message = None;
    }
    fn options(&self, cx: &Context<JanusApp>) -> Options {
        Options {
            named: self.named,
            prefix: self.prefix,
            parameter: self.parameter.read(cx).value().to_string(),
        }
    }
    fn draft(&self, cx: &Context<JanusApp>) -> Result<ProtocolConfig, String> {
        config_with_options(
            self.id,
            &self.pattern.read(cx).value(),
            &self.mapping.read(cx).value(),
            &self.options(cx),
        )
    }
    fn choose(&mut self, id: &'static str, w: &mut Window, cx: &mut Context<JanusApp>) {
        self.declaration = None;
        self.show_declaration = false;
        self.id = id;
        self.invalidate();
        let (mut pattern, mut mapping) = defaults(id);
        let mut options = Options::default();
        if let Some(b) = self.target
            && id == b.protocol.id
            && let Some((old, p, m, opts)) = self.applied.get(&b.device_id)
            && *old == b
        {
            pattern = p.clone();
            mapping = m.clone();
            options = opts.clone();
        }
        self.named = options.named;
        self.prefix = options.prefix;
        for (field, value) in [
            (&self.pattern, pattern),
            (&self.mapping, mapping),
            (&self.parameter, options.parameter),
            (&self.command, String::new()),
            (&self.params, String::new()),
            (&self.sample, String::new()),
        ] {
            field.update(cx, |f, cx| f.set_value(value, w, cx));
        }
    }
    fn decode(&self, cx: &Context<JanusApp>, lang: Language) -> Result<Vec<String>, Notice> {
        let input = self.sample.read(cx).value();
        if input.is_empty() || input.len() > MAX_PREVIEW_TEXT {
            return Err(Notice::SampleSize);
        }
        let snap = if self
            .target
            .is_some_and(|b| b.transport == janus_services::TransportType::Udp)
        {
            let data = if binary(self.id) {
                decode_hex(&input).map_err(|_| Notice::HexBytes)?
            } else {
                input.as_bytes().to_vec()
            };
            janus_services::preview_udp_protocol(
                self.draft(cx).map_err(|_| Notice::InvalidRule)?,
                &data,
            )
            .map_err(|_| Notice::Decode)?
        } else if binary(self.id) {
            let data = decode_hex(&input).map_err(|_| Notice::HexBytes)?;
            let draft = self.draft(cx).map_err(|_| Notice::InvalidRule)?;
            janus_services::preview_protocol(draft, &data).map_err(|_| Notice::Decode)?
        } else {
            preview_with_options(
                self.id,
                &self.pattern.read(cx).value(),
                &self.mapping.read(cx).value(),
                &input,
                &self.options(cx),
            )?
        };
        Ok(preview_lines(&snap, lang))
    }
    fn command(&self, cx: &Context<JanusApp>) -> Result<ProtocolCommand, Notice> {
        let key = self.command.read(cx).value().to_string();
        let params = self.params.read(cx).value();
        if key.len() > MAX_PREVIEW_TEXT || params.len() > MAX_PREVIEW_TEXT {
            return Err(Notice::CommandSize);
        }
        Ok(match self.id {
            "gh-uprotocol" => ProtocolCommand::Version,
            "rpc" | "gh-rpc" => ProtocolCommand::Rpc {
                key,
                params: if params.trim().is_empty() {
                    vec![]
                } else {
                    decode_hex(&params).map_err(|_| Notice::HexBytes)?
                },
            },
            _ => ProtocolCommand::Line(key),
        })
    }
}
impl ProtocolPanel {
    pub(super) fn is_live_library(&self) -> bool {
        self.live.desk.current().is_none()
    }
    pub(crate) fn dismiss_previews(&mut self) {
        self.live.preview = None;
        self.live.desk.clear_tickets();
    }
    pub(crate) fn retire_live(&mut self, id: u64) {
        self.modbus.retire(id);
        self.live.desk.disconnect(id);
        self.live.applied.remove(&id);
        self.live.sidebars.remove(&id);
        self.live.popups.remove(&id);
        if self.live.target.is_some_and(|b| b.device_id == id) {
            self.live.invalidate();
            self.live.field = None;
        }
    }
}
fn binary(id: &str) -> bool {
    matches!(
        id,
        "rpc" | "gh-rpc" | "gh-uprotocol" | "justfloat" | "wave-binary" | "native-frame"
    )
}
fn preview_lines(snap: &ProtocolSnapshot, _lang: Language) -> Vec<String> {
    let mut lines = Vec::new();
    for r in snap.records.iter().take(8) {
        let mut parts: Vec<_> = r.fields.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        parts.extend(r.text.iter().map(|(k, v)| format!("{k} = {v}")));
        lines.push(parts.join(" · ").chars().take(256).collect());
    }
    lines
}
impl JanusApp {
    pub(crate) fn binding_open(&self, b: StreamBinding) -> bool {
        self.service
            .session_key(b.device_id)
            .and_then(|k| self.service.live_session(k))
            .is_some_and(|s| s.state == TransportState::Open)
            && self.service.binding_is_current(b)
    }
    fn apply_protocol(
        &mut self,
        b: StreamBinding,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.binding_open(b)
            || self.protocol_panel.live.target != Some(b)
            || matches!(b.protocol.id, "ble-gatt" | "modbus-read")
            || b.transport == janus_services::TransportType::Mqtt
        {
            return;
        }
        let e = &mut self.protocol_panel.live;
        e.invalidate();
        let request = BindingRequest {
            id: e.id,
            pattern: e.pattern.read(cx).value().to_string(),
            mapping: e.mapping.read(cx).value().to_string(),
            options: e.options(cx),
            paths: e.ble_paths(&self.service, b),
            declaration: e.declaration.as_ref(),
        };
        let result = request.bind(&mut self.service, b, reset);
        match result {
            Err(_) => protocol_operation_error(
                self,
                window.window_handle(),
                Notice::Apply.label(self.language),
            ),
            Ok(next) => {
                self.finish_protocol_binding(next, reset, None, window, cx);
            }
        }
    }
    fn finish_protocol_binding(
        &mut self,
        next: StreamBinding,
        reset: bool,
        sidebar: Option<(String, String, Options)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = &mut self.protocol_panel.live;
        e.sidebars.remove(&next.device_id);
        e.popups.remove(&next.device_id);
        e.desk.disconnect(next.device_id);
        if sidebar.is_none()
            || e.target
                .is_some_and(|target| target.device_id == next.device_id)
        {
            e.target = Some(next);
            e.id = next.protocol.id;
            e.field = None;
            if reset {
                e.choose(next.protocol.id, window, cx);
            }
            e.feedback = Some(wf(self.language, "已应用", "Applied").to_owned());
        }
        let from_sidebar = sidebar.is_some();
        let (pattern, mapping, options) = sidebar.unwrap_or_else(|| {
            (
                e.pattern.read(cx).value().to_string(),
                e.mapping.read(cx).value().to_string(),
                e.options(cx),
            )
        });
        e.applied
            .insert(next.device_id, (next, pattern, mapping, options));
        if from_sidebar && e.target == Some(next) {
            e.gatt = None;
            e.choose(next.protocol.id, window, cx);
        }
        if let Some(v) = self.views.get_mut(&next.device_id) {
            v.plot_generation = next.generation;
            v.channels.clear();
            v.latest_plot = None;
            v.plot_samples = 0;
            v.plot_points.clear();
        }

        if !reset {
            workspace::open_after_binding(self, next, window, cx);
        }
    }
}
struct BindingRequest<'a> {
    id: &'static str,
    pattern: String,
    mapping: String,
    options: Options,
    paths: Option<[janus_services::ble::Path; 2]>,
    declaration: Option<&'a declaration::Draft>,
}
impl BindingRequest<'_> {
    fn bind(
        &self,
        service: &mut janus_services::AppService,
        b: StreamBinding,
        reset: bool,
    ) -> Result<StreamBinding, String> {
        let cfg = if reset {
            config("plain-text", "", "")
        } else {
            config_with_options(self.id, &self.pattern, &self.mapping, &self.options)
        };
        if !reset && b.transport == janus_services::TransportType::BleNative {
            let paths = self.paths.ok_or_else(|| "Missing BLE route".to_string())?;
            if self.id == "json-lines" && self.options.prefix == Prefix::None {
                let Rule::Json { pointer, channel } =
                    simple_schema::parse(self.id, &self.pattern, &self.mapping)
                        .map_err(|err| err.to_string())?
                else {
                    return Err("Invalid JSON mapping".into());
                };
                service
                    .bind_ble_protocol(
                        b,
                        paths,
                        ProtocolConfig {
                            id: self.id.into(),
                            version: 1,
                            line: None,
                        },
                        Some(janus_services::NumericMapping {
                            pointer: &pointer,
                            channel: &channel,
                        }),
                        None,
                    )
                    .map_err(|err| err.to_string())
            } else {
                let yaml = self.declaration.map(|d| d.profile.declaration.as_str());
                service
                    .bind_ble_protocol(b, paths, cfg?, None, yaml)
                    .map_err(|err| err.to_string())
            }
        } else if !reset && simple_schema::builtin(self.id).is_some() {
            bind_simple(
                service,
                b,
                self.id,
                &self.pattern,
                &self.mapping,
                &self.options,
            )
        } else {
            cfg.and_then(|cfg| {
                if !reset && let Some(d) = self.declaration {
                    if d.profile.protocol != cfg.id {
                        return Err("Protocol mismatch".into());
                    }
                    service
                        .bind_profile(b, &d.profile.declaration)
                        .map_err(|err| err.to_string())
                } else {
                    service
                        .bind_protocol_config(b, cfg)
                        .map_err(|e| e.to_string())
                }
            })
        }
    }
}
/// Stable device text and an untranslated UI transport kind. Never parse or
/// rewrite device names: they may legitimately start with a transport label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TargetCaption {
    route: Route,
    name: String,
    udp: bool,
    auxiliary: Option<&'static str>,
}

impl TargetCaption {
    pub(crate) fn new(route: Route, name: String) -> Self {
        Self {
            route,
            name,
            udp: false,
            auxiliary: None,
        }
    }

    fn udp(name: String) -> Self {
        Self {
            route: Route::Tcp,
            name,
            udp: true,
            auxiliary: None,
        }
    }
    fn auxiliary(mut self, label: &'static str) -> Self {
        self.auxiliary = Some(label);
        self
    }
    pub(crate) fn endpoint(&self) -> &str {
        &self.name
    }

    pub(crate) fn render(&self, language: Language) -> String {
        format!(
            "{} · {}{}",
            if self.udp {
                "UDP".into()
            } else if self.route == Route::Tcp {
                "TCP".into()
            } else {
                self.route.title(language)
            },
            self.endpoint(),
            self.auxiliary
                .map_or_else(String::new, |label| format!(" · {label}"))
        )
    }
}

pub(crate) fn target_captions(app: &JanusApp) -> Vec<(StreamBinding, TargetCaption)> {
    let mut out = vec![];
    for route in [Route::Uart, Route::Ble, Route::Tcp, Route::Rtt, Route::Mqtt] {
        let tabs = if route == Route::Uart {
            app.live_configs
                .iter()
                .map(|(&id, c)| (id, c.port_name.clone()))
                .collect()
        } else {
            app.devices_ui.tabs(route.key(), app.language)
        };
        for (id, label) in tabs {
            if let Ok(b) = app.service.stream_binding(id)
                && app.binding_open(b)
            {
                let caption = if b.transport == janus_services::TransportType::Udp {
                    TargetCaption::udp(label)
                } else {
                    TargetCaption::new(route, label)
                };
                if b.protocol.id == "ble-gatt" {
                    out.push((b, caption.auxiliary("GATT")));
                } else {
                    if let Some(gatt) = app.service.standard_gatt_binding(id)
                        && gatt != b
                        && app.binding_open(gatt)
                    {
                        out.push((gatt, caption.clone().auxiliary("GATT")));
                    }
                    if let Some(modbus) = app.service.modbus_read_binding(id)
                        && app.binding_open(modbus)
                    {
                        out.push((modbus, caption.clone().auxiliary("Modbus")));
                    }
                    out.push((b, caption));
                }
            }
        }
    }
    out.sort_by_key(|(b, _)| (b.device_id, b.protocol.id == "ble-gatt"));
    out
}
pub(crate) fn targets(app: &JanusApp) -> Vec<(StreamBinding, String)> {
    target_captions(app)
        .into_iter()
        .map(|(binding, caption)| (binding, caption.render(app.language)))
        .collect()
}

fn labeled(label: &'static str, control: impl gpui_kit::IntoElement, t: Tokens) -> Div {
    stack()
        .flex_1()
        .min_w(px(FIELD_MIN_WIDTH))
        .max_w(px(FIELD_MAX_WIDTH))
        .child(hint(label, t))
        .child(control)
}

pub(crate) fn protocol_display_name(
    descriptor: ProtocolDescriptor,
    language: Language,
) -> &'static str {
    if let Some(form) =
        simple_schema::builtin(descriptor.id).filter(|form| form.version == descriptor.version)
    {
        return wf(language, &form.title, &form.title_en);
    }
    match descriptor.id {
        "gh-uprotocol" => "GH µProtocol",
        "gh-rpc" => "GH RPC",
        "rpc" => "RPC",
        _ => descriptor.name,
    }
}

fn protocol_choices(app: &JanusApp) -> Vec<(&'static str, &'static str)> {
    [
        "plain-text",
        "line-delimited",
        "line-regex",
        "json-lines",
        "wave-text",
        "wave-regex",
        "justfloat",
        "wave-binary",
        "native-frame",
        "gh-uprotocol",
        "gh-rpc",
        "rpc",
    ]
    .into_iter()
    .filter_map(|id| {
        let descriptor = app
            .service
            .protocol_catalog()
            .iter()
            .find(|d| d.id == id && d.version == 1)?;
        Some((id, protocol_display_name(*descriptor, app.language)))
    })
    .collect()
}
pub(crate) fn live_library(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let lang = app.language;
    let w = |zh, en| wf(lang, zh, en);
    let e = &app.protocol_panel.live;
    if let Some(tab) = e.desk.current() {
        return workspace::render(app, tab, t, cx);
    }
    if app.protocol_panel.modbus.shown {
        return modbus::render(app, t, cx);
    }
    let options = targets(app);
    let active = e
        .target
        .filter(|b| options.iter().any(|(target, _)| target == b));
    let name = options
        .iter()
        .find(|(b, _)| Some(*b) == active)
        .map(|(_, n)| n.clone())
        .unwrap_or_default();
    let gh_sources: Vec<_> = options
        .iter()
        .filter(|(b, _)| b.protocol.id == "gh-uprotocol")
        .cloned()
        .collect();
    let target = w("设备", "Device");
    let protocol = w("协议", "Protocol");
    let choose_target = select(
        "live-device",
        target,
        "",
        active,
        options,
        |app, b, w, cx| {
            if !app.binding_open(b) {
                return;
            }
            let e = &mut app.protocol_panel.live;
            e.target = Some(b);
            e.field = None;
            e.choose(
                if b.protocol.id == "raw" {
                    "plain-text"
                } else {
                    b.protocol.id
                },
                w,
                cx,
            );
        },
        cx,
    );
    if let Some(b) = active.filter(|b| {
        matches!(b.protocol.id, "ble-gatt" | "modbus-read")
            || b.transport == janus_services::TransportType::Mqtt
    }) {
        return stack()
            .w_full()
            .gap(px(space::MD))
            .child(modbus::switcher(app, t, cx))
            .child(
                panel(t)
                    .gap(px(space::MD))
                    .child(heading(w("协议绑定", "Protocol binding")))
                    .child(labeled(target, choose_target, t))
                    .child(sidebar::monitor_controls(app, b, t, cx)),
            )
            .child(workspace::list(app, t, cx));
    }
    let choose_protocol = select(
        "live-codec",
        protocol,
        protocol,
        Some(e.id),
        protocol_choices(app)
            .into_iter()
            .filter(|(id, _)| {
                !active.is_some_and(|b| b.transport == janus_services::TransportType::Udp)
                    || janus_services::MessageProtocol::supports(id)
            })
            .map(|(id, label)| (id, label.to_owned()))
            .collect(),
        |app, id, w, cx| app.protocol_panel.live.choose(id, w, cx),
        cx,
    );
    let mut card = panel(t)
        .gap(px(space::MD))
        .child({
            let mut bar = row()
                .flex_wrap()
                .child(heading(w("协议绑定", "Protocol binding")))
                .child(div().flex_1());
            if let Some(b) = active {
                for (id, label, save) in [
                    ("live-load", w("读取", "Load"), false),
                    ("live-save", w("保存", "Save"), true),
                ] {
                    bar = bar.child(
                        regular_button(Button::new(id))
                            .ghost()
                            .label(label)
                            .disabled(e.busy || (save && e.id == "json-lines"))
                            .on_click(crate::JanusApp::window_listener(
                                cx,
                                move |app, _, w, cx| app.protocol_profile(b, save, w, cx),
                            )),
                    );
                }
            }
            bar
        })
        .child(
            row()
                .flex_wrap()
                .child(labeled(target, choose_target, t))
                .child(labeled(protocol, choose_protocol, t)),
        );
    if let Some(b) = active
        && let Some(paths) = e.ble_paths(&app.service, b)
    {
        let routes = route_controls(app, b, paths, false, t, cx);
        card = card.child(routes);
    }
    if let Some(form) = simple_schema::builtin(e.id) {
        let protocol = e.id;
        card = card.child(advanced::controls(
            workspace::simple::fields(form, &e.pattern, &e.mapping, e.named, lang, t),
            e.id,
            "live",
            e.named,
            e.prefix,
            &e.parameter,
            lang,
            t,
            cx,
            move |app, named| {
                let e = &mut app.protocol_panel.live;
                if e.id == protocol {
                    e.named = named;
                    e.invalidate();
                }
            },
            move |app, prefix| {
                let e = &mut app.protocol_panel.live;
                if e.id == protocol {
                    e.prefix = prefix;
                    e.invalidate();
                }
            },
        ));
    }
    let mut actions = row().flex_wrap();
    for (id, label, reset) in [
        ("live-apply", w("应用绑定", "Apply"), false),
        ("live-reset", w("恢复纯文本", "Restore plain text"), true),
    ] {
        let button = regular_button(Button::new(id))
            .label(label)
            .disabled(
                active.is_none()
                    || (reset && active.is_some_and(|b| b.protocol.id == "plain-text")),
            )
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, window, cx| {
                    if let Some(b) = active {
                        app.apply_protocol(b, reset, window, cx);
                        cx.notify();
                    }
                },
            ));
        actions = actions.child(if reset {
            button.neutral_outline()
        } else {
            button.primary()
        });
    }
    card = card.child(actions);
    if matches!(e.id, "gh-uprotocol" | "gh-rpc") {
        card = card.child(declaration::controls(app, t, cx));
    }
    let mut root = stack()
        .w_full()
        .gap(px(space::MD))
        .child(modbus::switcher(app, t, cx))
        .child(card);
    if !gh_sources.is_empty() {
        let mut bar = row()
            .flex_wrap()
            .child(heading(w("实时绘图", "Live plots")));
        for (by_function, label) in [
            (false, w("按设备", "By device")),
            (true, w("按功能", "By function")),
        ] {
            let button = regular_button(Button::new(format!("gh-view-{by_function}")))
                .label(label)
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| {
                        app.protocol_panel.live.by_function = by_function;
                        cx.notify();
                    },
                ));
            bar = bar.child(if e.by_function == by_function {
                button.primary()
            } else {
                button.neutral_outline()
            });
        }
        let mut functions = panel(t).gap(px(space::SM)).child(bar);
        if e.by_function {
            functions = functions.child(app.cross_device_functions(
                gh_sources,
                lang == Language::English,
                cx,
            ));
        } else {
            for (binding, name) in gh_sources {
                functions = functions.child(
                    stack()
                        .gap(px(space::XS))
                        .child(
                            div()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(app.function_buttons(binding, lang == Language::English, cx)),
                );
            }
        }
        root = root.child(functions);
    }
    if let Some(b) = active.filter(|b| !matches!(b.protocol.id, "gh-uprotocol" | "raw"))
        && let Ok(s) = app.service.protocol_snapshot(b, 0)
    {
        let fields = route_fields(&s);
        let selected = e.field.clone().filter(|f| fields.contains(f));
        let label = w("绘图字段", "Plot field");
        let plot = regular_button(Button::new("live-plot"))
            .primary()
            .label(w("打开绘图", "Open plot"))
            .disabled(selected.is_none())
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, _, cx| {
                    if let Some((route, field)) = selected.clone()
                        && app.protocol_panel.live.target == Some(b)
                        && app.binding_open(b)
                    {
                        app.open_protocol_plot(b, name.clone(), route, field);
                        cx.notify();
                    }
                },
            ));
        let chooser = select(
            "live-field",
            label,
            "",
            e.field.clone(),
            fields
                .into_iter()
                .map(|f| {
                    let name = f.1.clone();
                    (f, name)
                })
                .collect(),
            move |app, f, _, _| {
                if app.protocol_panel.live.target == Some(b) {
                    app.protocol_panel.live.field = Some(f);
                }
            },
            cx,
        );
        root = root.child(
            panel(t)
                .child(heading(w("实时解析", "Live decoding")))
                .child(
                    row()
                        .child(div().flex_1().min_w_0().child(chooser))
                        .child(plot),
                ),
        );
    }
    let sample = if binary(e.id) {
        "HEX"
    } else {
        w("文本行", "Text line")
    };
    let mut preview = panel(t).child(heading(w("试解", "Decode preview"))).child(
        row()
            .child(hint(sample, t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(regular_input(&e.sample).aria_label(sample)),
            )
            .child(
                regular_button(Button::new("live-preview"))
                    .label(w("试解", "Decode"))
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, _, cx| {
                            let e = &mut app.protocol_panel.live;
                            e.result = Some(e.decode(cx, lang));
                            cx.notify();
                        },
                    )),
            ),
    );
    preview = render_preview(preview, e.result.as_ref(), lang);
    root = root.child(preview);
    if let Some(b) = active
        && b.protocol.id == e.id
        && !janus_services::is_waveform(e.id)
        && !matches!(
            b.protocol.id,
            "raw" | "gh-uprotocol" | "gh-rpc" | "json-lines"
        )
        && app.service.capabilities(b.device_id).is_some()
    {
        let mut cmd = panel(t).child(heading(w("发送命令", "Send command")));
        if e.id == "gh-uprotocol" {
            cmd = cmd.child(plain(w("查询固件版本", "Read firmware version")));
        } else {
            let name = if binary(e.id) {
                "RPC key"
            } else {
                w("单行文本 · LF", "Text · LF")
            };
            cmd = cmd
                .child(hint(name, t))
                .child(regular_input(&e.command).aria_label(name));
            if binary(e.id) {
                cmd = cmd
                    .child(hint("HEX", t))
                    .child(regular_input(&e.params).aria_label("HEX"));
            }
        }
        cmd = cmd.child(
            row()
                .flex_wrap()
                .child(
                    regular_button(Button::new("live-encode"))
                        .label(w("预览编码", "Preview bytes"))
                        .on_click(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, window, cx| {
                                if !app.binding_open(b) {
                                    return;
                                }
                                let e = &mut app.protocol_panel.live;
                                if e.target != Some(b) || e.id != b.protocol.id {
                                    return;
                                }
                                e.message = None;
                                e.preview = None;
                                match e.command(cx).and_then(|cmd| {
                                    app.service
                                        .preview_command(b, cmd)
                                        .map_err(|_| Notice::Encode)
                                }) {
                                    Ok(preview) => e.preview = Some(preview),
                                    Err(err) => protocol_operation_error(
                                        app,
                                        window.window_handle(),
                                        err.label(lang),
                                    ),
                                }
                                cx.notify();
                            },
                        )),
                )
                .child(
                    regular_button(Button::new("live-send"))
                        .label(w("发送", "Send"))
                        .on_click(crate::JanusApp::window_listener(
                            cx,
                            move |app, _, window, cx| {
                                if !app.binding_open(b) {
                                    return;
                                }
                                let e = &mut app.protocol_panel.live;
                                if e.target != Some(b) || e.id != b.protocol.id {
                                    return;
                                }
                                e.preview = None;
                                e.message = None;
                                let result = e.command(cx).and_then(|cmd| {
                                    let preview = app
                                        .service
                                        .preview_command(b, cmd)
                                        .map_err(|_| Notice::Encode)?;
                                    app.service.send_command(preview).map_err(|_| Notice::Send)
                                });
                                match result {
                                    Ok(_) => e.message = Some(Notice::Submitted),
                                    Err(err) => protocol_operation_error(
                                        app,
                                        window.window_handle(),
                                        err.label(lang),
                                    ),
                                }
                                cx.notify();
                            },
                        )),
                ),
        );
        if let Some(p) = &e.preview {
            for chunk in p.bytes().chunks(12) {
                cmd = cmd.child(plain(
                    chunk
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                ));
            }
        }
        if let Some(notice) = e.message {
            cmd = cmd.child(plain(notice.label(lang)));
        }
        root = root.child(cmd);
    }
    root.child(workspace::list(app, t, cx))
}

fn render_preview(
    mut container: Div,
    result: Option<&Result<Vec<String>, Notice>>,
    language: Language,
) -> Div {
    match result {
        Some(Ok(lines)) => {
            for line in lines {
                container = container.child(plain(line.clone()));
            }
        }
        Some(Err(notice)) => container = container.child(plain(notice.label(language))),
        None => {}
    }
    container
}

fn route_fields(s: &ProtocolSnapshot) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for r in &s.records {
        for (name, v) in &r.fields {
            if v.is_finite() {
                let pair = (r.route.clone(), name.clone());
                if seen.insert(pair.clone()) {
                    fields.push(pair);
                }
            }
        }
    }
    fields.sort_by_key(|(_, name)| {
        s.fields
            .iter()
            .position(|k| k == name)
            .unwrap_or(usize::MAX)
    });
    fields
}

#[cfg(debug_assertions)]
impl JanusApp {
    /// Only called by the debug-only, local echo probe on its fresh instance.
    pub(crate) fn protocol_probe(
        &mut self,
        step: &mut u16,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if *step == 0 {
            self.goto(Route::Tcp);
            *step = 1;
            cx.notify();
            return false;
        }
        if *step == 1 {
            self.connect_network(Route::Tcp, true, cx);
            *step = 2;
            return false;
        }
        let Some(id) = self.devices_ui.active_tab("tcp") else {
            return false;
        };
        let b = self.service.stream_binding(id).expect("TCP stream");
        if *step > 2 && self.protocol_panel.live.target != Some(b) {
            // Never redirect the synthetic sender if the tab or revision changes.
            return true;
        }
        if *step == 2 {
            if !self.binding_open(b) {
                return false;
            }
            self.goto(Route::Protocols);
            let e = &mut self.protocol_panel.live;
            e.target = Some(b);
            e.choose("line-delimited", w, cx);
            e.sample
                .update(cx, |input, cx| input.set_value("1,2", w, cx));
            self.apply_protocol(b, false, w, cx);
            *step = 3;
        } else if *step == 3 {
            assert_eq!(b.protocol.id, "line-delimited");
            let e = &mut self.protocol_panel.live;
            e.result = Some(Ok(e.decode(cx, self.language).expect("preview")));
            let cmd = self
                .service
                .preview_command(b, ProtocolCommand::Line("1,2".into()))
                .unwrap();
            self.service.send_command(cmd).expect("local command");
            *step = 4;
        } else if *step == 4 {
            let snap = self.service.protocol_snapshot(b, 0).unwrap();
            if snap.records.is_empty() {
                return false;
            }
            let fields = route_fields(&snap);
            assert_eq!(fields.len(), 1);
            self.protocol_panel.live.field = Some(fields[0].clone());
            eprintln!("JANUS_PROTOCOL_LOCAL_BINDING_OK");
            *step = 5;
        } else if *step < 60 {
            let value = (*step as f64 / 3.).sin() * 10.;
            let cmd = self
                .service
                .preview_command(b, ProtocolCommand::Line(format!("{value},2")))
                .unwrap();
            self.service.send_command(cmd).unwrap();
            *step += 1;
        } else if *step == 60 {
            let snap = self.service.protocol_snapshot(b, 0).unwrap();
            if snap.cursor < 56 {
                return false;
            }
            let (route, field) = self.protocol_panel.live.field.clone().unwrap();
            self.open_protocol_plot(b, "TCP".into(), route, field);
            assert_eq!(self.route, Route::Plot);
            assert_ne!(self.plot_workspace.active_tab(), 0);
            eprintln!("JANUS_PROTOCOL_LOCAL_PLOT_OK");
            *step += 1;
        } else if *step < 120 {
            *step += 1;
        } else {
            self.close_network(id, true);
            return true;
        }
        cx.notify();
        false
    }
}

impl Editor {
    fn ble_paths(
        &self,
        service: &janus_services::AppService,
        b: StreamBinding,
    ) -> Option<[janus_services::ble::Path; 2]> {
        let current = service.protocol_ble_paths(b)?;
        Some(
            self.gatt
                .filter(|(target, _)| *target == b)
                .map_or(current, |(_, paths)| paths),
        )
    }
}
fn uuid_text(id: u128) -> String {
    if id & ((1_u128 << 96) - 1) == 0x1000_8000_0080_5f9b_34fb {
        let assigned = id >> 96;
        if assigned <= 0xffff {
            format!("{assigned:04X}")
        } else {
            format!("{assigned:08X}")
        }
    } else {
        let raw = format!("{id:032X}");
        format!(
            "{}-{}-{}-{}-{}",
            &raw[..8],
            &raw[8..12],
            &raw[12..16],
            &raw[16..20],
            &raw[20..]
        )
    }
}

fn route_controls(
    app: &JanusApp,
    b: StreamBinding,
    paths: [janus_services::ble::Path; 2],
    sidebar: bool,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let Some(key) = app.service.session_key(b.device_id) else {
        return div();
    };
    let channels = app.service.ble_channels(key);
    let w = |zh, en| wf(app.language, zh, en);
    let mut routes = if sidebar { stack() } else { row().flex_wrap() };
    for (index, label) in [
        w("接收 UUID · RX", "RX · Notify UUID"),
        w("发送 UUID · TX", "TX · Write UUID"),
    ]
    .into_iter()
    .enumerate()
    {
        let options = channels
            .iter()
            .filter(|c| {
                if index == 0 {
                    c.notify
                } else {
                    c.write || c.write_without_response
                }
            })
            .map(|c| {
                let mut label = uuid_text(c.path.characteristic);
                if channels.iter().any(|other| {
                    other.path != c.path && other.path.characteristic == c.path.characteristic
                }) {
                    label = format!("{label} · {}", uuid_text(c.path.service));
                }
                (c.path, label)
            })
            .collect();
        let picker = crate::pages::choice::searchable_select(
            format!("protocol-gatt-{sidebar}-{}-{index}", b.device_id),
            label,
            label,
            Some(paths[index]),
            options,
            move |app, path, window, cx| {
                if sidebar {
                    sidebar::change_route(app, b, index, path, window, cx);
                    return;
                }
                if !app.binding_open(b) || app.protocol_panel.live.target != Some(b) {
                    return;
                }
                let e = &mut app.protocol_panel.live;
                if let Some(mut draft) = e.ble_paths(&app.service, b) {
                    draft[index] = path;
                    e.gatt = Some((b, draft));
                    e.invalidate();
                    cx.notify();
                }
            },
            cx,
        );
        routes = routes.child(
            stack()
                .min_w_0()
                .flex_1()
                .child(hint(label, t))
                .child(picker),
        );
    }
    routes
}
