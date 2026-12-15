//! R6 real sessions. Editor values are drafts, never transport operations.
use super::parity::{heading, hint, panel, row, stack};
use super::*;
use crate::{Route, pages::choice::select};
use janus_services::{
    CommandPreview, ProtocolCommand, ProtocolConfig, ProtocolSnapshot, StreamBinding,
    TransportState,
    line_rules::{LineKind, LineRule, LineSource},
    simple_schema::{self, Rule},
};

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

fn defaults(id: &str) -> (String, String) {
    let Some(form) = simple_schema::builtin(id) else {
        return Default::default();
    };
    let [pattern, mapping] = form.fields.as_slice() else {
        return Default::default();
    };
    (pattern.default.clone(), mapping.default.clone())
}
fn bind_simple(
    service: &mut janus_services::AppService,
    b: StreamBinding,
    id: &str,
    pattern: &str,
    mapping: &str,
) -> Result<StreamBinding, String> {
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
fn preview_line(
    id: &str,
    pattern: &str,
    mapping: &str,
    sample: &str,
) -> Result<ProtocolSnapshot, String> {
    if sample.is_empty() || sample.len() > MAX_PREVIEW_TEXT {
        return Err("1–4096 B".into());
    }
    let mut bytes = if id == "json-lines" {
        sample.as_bytes().to_vec()
    } else {
        expand_input(sample)
    };
    if bytes.last() != Some(&b'\n') {
        bytes.push(b'\n');
    }
    if id == "json-lines" {
        let Rule::Json { pointer, channel } =
            simple_schema::parse(id, pattern, mapping).map_err(|err| err.to_string())?
        else {
            return Err("Invalid JSON mapping".into());
        };
        janus_services::preview_json_lines(&pointer, &channel, &bytes)
            .map_err(|err| err.to_string())
    } else {
        janus_services::preview_protocol(config(id, pattern, mapping)?, &bytes)
            .map_err(|err| err.to_string())
    }
}
fn config(id: &str, pattern: &str, mapping: &str) -> Result<ProtocolConfig, String> {
    let line = if matches!(id, "line-delimited" | "line-regex") {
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

#[path = "declaration.rs"]
mod declaration;
#[cfg(debug_assertions)]
#[path = "fixture.rs"]
mod fixture;
#[path = "profile.rs"]
mod profile;
#[path = "workspace.rs"]
mod workspace;

pub(super) struct Editor {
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
    sample: Entity<InputState>,
    command: Entity<InputState>,
    params: Entity<InputState>,
    preview: Option<CommandPreview>,
    field: Option<(String, String)>,
    feedback: Option<String>,
    result: Vec<String>,
    message: Option<String>,
    applied: std::collections::HashMap<u64, (StreamBinding, String, String)>,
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
            sample: input(""),
            command: input(""),
            params: input(""),
            preview: None,
            field: None,
            feedback: None,
            result: vec![],
            message: None,
            applied: Default::default(),
        }
    }
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.preview = None;
        self.feedback = None;
        self.result.clear();
        self.message = None;
    }
    fn draft(&self, cx: &Context<JanusApp>) -> Result<ProtocolConfig, String> {
        config(
            self.id,
            &self.pattern.read(cx).value(),
            &self.mapping.read(cx).value(),
        )
    }
    fn choose(&mut self, id: &'static str, w: &mut Window, cx: &mut Context<JanusApp>) {
        self.declaration = None;
        self.show_declaration = false;
        self.id = id;
        self.invalidate();
        let (mut pattern, mut mapping) = defaults(id);
        if let Some(b) = self.target
            && id == b.protocol.id
            && let Some((old, p, m)) = self.applied.get(&b.device_id)
            && *old == b
        {
            pattern = p.clone();
            mapping = m.clone();
        }
        for (field, value) in [
            (&self.pattern, pattern),
            (&self.mapping, mapping),
            (&self.command, String::new()),
            (&self.params, String::new()),
            (&self.sample, String::new()),
        ] {
            field.update(cx, |f, cx| f.set_value(value, w, cx));
        }
    }
    fn decode(&self, cx: &Context<JanusApp>, lang: Language) -> Result<Vec<String>, String> {
        let input = self.sample.read(cx).value();
        if input.is_empty() || input.len() > MAX_PREVIEW_TEXT {
            return Err("1–4096 B".into());
        }
        let snap = if binary(self.id) {
            let data = decode_hex(&input).map_err(|e| e.to_string())?;
            janus_services::preview_protocol(self.draft(cx)?, &data).map_err(|e| e.to_string())?
        } else {
            preview_line(
                self.id,
                &self.pattern.read(cx).value(),
                &self.mapping.read(cx).value(),
                &input,
            )?
        };
        Ok(preview_lines(&snap, lang))
    }
    fn command(&self, cx: &Context<JanusApp>) -> Result<ProtocolCommand, String> {
        let key = self.command.read(cx).value().to_string();
        let params = self.params.read(cx).value();
        if key.len() > MAX_PREVIEW_TEXT || params.len() > MAX_PREVIEW_TEXT {
            return Err("4096 B".into());
        }
        Ok(match self.id {
            "gh-uprotocol" => ProtocolCommand::Version,
            "rpc" | "gh-rpc" => ProtocolCommand::Rpc {
                key,
                params: if params.trim().is_empty() {
                    vec![]
                } else {
                    decode_hex(&params).map_err(|e| e.to_string())?
                },
            },
            _ => ProtocolCommand::Line(key),
        })
    }
}
impl ProtocolPanel {
    pub(crate) fn dismiss_previews(&mut self) {
        self.live.preview = None;
        self.live.desk.clear_tickets();
    }
    pub(crate) fn retire_live(&mut self, id: u64) {
        self.live.desk.disconnect(id);
        self.live.applied.remove(&id);
        if self.live.target.is_some_and(|b| b.device_id == id) {
            self.live.invalidate();
            self.live.field = None;
        }
    }
}
fn binary(id: &str) -> bool {
    matches!(id, "rpc" | "gh-rpc" | "gh-uprotocol")
}
fn preview_lines(snap: &ProtocolSnapshot, lang: Language) -> Vec<String> {
    let mut lines = vec![summary(snap, lang)];
    for r in snap.records.iter().take(8) {
        let mut parts: Vec<_> = r.fields.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        parts.extend(r.text.iter().map(|(k, v)| format!("{k} = {v}")));
        lines.push(parts.join(" · ").chars().take(256).collect());
    }
    lines
}
fn summary(s: &ProtocolSnapshot, l: Language) -> String {
    let w = |zh, en| wf(l, zh, en);
    format!(
        "{} {} · {} {} · {} {} · {} {} · {} {} · {} {}",
        w("记录", "Records"),
        s.cursor,
        w("控制帧", "Control"),
        s.replies,
        w("未匹配", "Unmatched"),
        s.unmatched,
        w("未知", "Unknown"),
        s.unknown,
        w("错误", "Errors"),
        s.errors,
        w("丢弃", "Dropped"),
        s.dropped
    )
}
impl JanusApp {
    pub(crate) fn binding_open(&self, b: StreamBinding) -> bool {
        self.service
            .session_key(b.device_id)
            .and_then(|k| self.service.live_session(k))
            .is_some_and(|s| s.state == TransportState::Open)
            && self.service.stream_binding(b.device_id).ok() == Some(b)
    }
    fn apply_protocol(
        &mut self,
        b: StreamBinding,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.binding_open(b) || self.protocol_panel.live.target != Some(b) {
            return;
        }
        let e = &mut self.protocol_panel.live;
        e.invalidate();
        let cfg = if reset {
            config("plain-text", "", "")
        } else {
            e.draft(cx)
        };
        let result = if !reset && b.transport == janus_services::TransportType::BleNative {
            (|| -> Result<StreamBinding, String> {
                let paths = e
                    .ble_paths(&self.service, b)
                    .ok_or_else(|| "Missing BLE route".to_string())?;
                if e.id == "json-lines" {
                    let Rule::Json { pointer, channel } = simple_schema::parse(
                        e.id,
                        &e.pattern.read(cx).value(),
                        &e.mapping.read(cx).value(),
                    )
                    .map_err(|err| err.to_string())?
                    else {
                        return Err("Invalid JSON mapping".into());
                    };
                    self.service
                        .bind_ble_protocol(
                            b,
                            paths,
                            ProtocolConfig {
                                id: e.id.into(),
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
                    let yaml = e
                        .declaration
                        .as_ref()
                        .map(|d| d.profile.declaration.as_str());
                    self.service
                        .bind_ble_protocol(b, paths, cfg?, None, yaml)
                        .map_err(|err| err.to_string())
                }
            })()
        } else if !reset && simple_schema::builtin(e.id).is_some() {
            bind_simple(
                &mut self.service,
                b,
                e.id,
                &e.pattern.read(cx).value(),
                &e.mapping.read(cx).value(),
            )
        } else {
            cfg.and_then(|cfg| {
                if !reset && let Some(d) = &e.declaration {
                    if d.profile.protocol != cfg.id {
                        return Err("Protocol mismatch".into());
                    }
                    self.service
                        .bind_profile(b, &d.profile.declaration)
                        .map_err(|err| err.to_string())
                } else {
                    self.service
                        .bind_protocol_config(b, cfg)
                        .map_err(|e| e.to_string())
                }
            })
        };
        match result {
            Err(err) => e.feedback = Some(err),
            Ok(next) => {
                e.desk.disconnect(b.device_id);
                e.target = Some(next);
                e.id = next.protocol.id;
                if reset {
                    e.choose(next.protocol.id, window, cx);
                    e.declaration = None;
                    e.show_declaration = false;
                }
                e.field = None;
                e.applied.insert(
                    b.device_id,
                    (
                        next,
                        e.pattern.read(cx).value().to_string(),
                        e.mapping.read(cx).value().to_string(),
                    ),
                );
                if let Some(v) = self.views.get_mut(&b.device_id) {
                    v.plot_generation = next.generation;
                    v.channels.clear();
                    v.latest_plot = None;
                    v.plot_samples = 0;
                    v.plot_points.clear();
                }
                e.feedback = Some(wf(self.language, "已应用", "Applied").to_owned());
                if !reset {
                    workspace::open_after_binding(self, next, window, cx);
                }
            }
        }
    }
}
fn targets(app: &JanusApp) -> Vec<(StreamBinding, String)> {
    let mut out = vec![];
    for route in [Route::Uart, Route::Ble, Route::Tcp] {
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
                out.push((b, format!("{} · {label}  #{id}", route.title(app.language))));
            }
        }
    }
    out.sort_by_key(|(b, _)| b.device_id);
    out
}
fn labeled(label: &'static str, control: impl gpui_kit::IntoElement, t: Tokens) -> Div {
    stack()
        .flex_1()
        .min_w(px(182.))
        .max_w(px(292.))
        .child(hint(label, t))
        .child(control)
}

pub(crate) fn live_library(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let lang = app.language;
    let w = |zh, en| wf(lang, zh, en);
    let e = &app.protocol_panel.live;
    if let Some(tab) = e.desk.current() {
        return workspace::render(app, tab, t, cx);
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
    let empty = options.is_empty();
    let gh_sources: Vec<_> = options
        .iter()
        .filter(|(b, _)| b.protocol.id == "gh-uprotocol")
        .cloned()
        .collect();
    let target = w("设备与接收路由", "Device and RX route");
    let protocol = w("协议", "Protocol");
    let choose_target = select(
        "live-device",
        target,
        if empty {
            w("暂无可用连接", "No available sessions")
        } else {
            w("选择会话", "Select session")
        },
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
    let choose_protocol = select(
        "live-codec",
        protocol,
        protocol,
        Some(e.id),
        [
            ("plain-text", w("纯文本", "Plain text")),
            ("line-delimited", w("分隔符", "Delimited")),
            ("line-regex", w("正则表达式", "Regular expression")),
            ("json-lines", "JSON Lines"),
            ("gh-uprotocol", "GH µProtocol"),
            ("gh-rpc", "GH RPC"),
            ("rpc", "RPC"),
        ]
        .into_iter()
        .filter(|(id, _)| {
            app.service
                .protocol_catalog()
                .iter()
                .any(|d| d.id == *id && d.version == 1)
        })
        .map(|(id, label)| (id, format!("{label} · v1")))
        .collect(),
        |app, id, w, cx| app.protocol_panel.live.choose(id, w, cx),
        cx,
    );
    let mut card = panel(t)
        .gap_3()
        .child({
            let mut bar = row()
                .flex_wrap()
                .child(heading(w("协议绑定", "Protocol binding")))
                .child(div().flex_1());
            if let Some(b) = active {
                let kind = match b.transport {
                    janus_services::TransportType::BleNative => "BLE",
                    janus_services::TransportType::Serial => "UART",
                    _ => "TCP",
                };
                bar = bar.child(hint(format!("{} {}", kind, w("草稿", "draft")), t));
                for (id, label, save) in [
                    ("live-load", w("读取", "Load"), false),
                    ("live-save", w("保存", "Save"), true),
                ] {
                    bar = bar.child(
                        Button::new(id)
                            .ghost()
                            .label(label)
                            .disabled(e.busy || (save && e.id == "json-lines"))
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.protocol_profile(b, save, w, cx)
                            })),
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
        && let Some(key) = app.service.session_key(b.device_id)
    {
        let channels = app.service.ble_channels(key);
        let mut routes = row().flex_wrap();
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
                format!("protocol-gatt-{}-{index}", b.device_id),
                label,
                label,
                Some(paths[index]),
                options,
                move |app, path, _, cx| {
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
        card = card.child(routes);
    }
    if active.is_none() {
        card = card.child(hint(
            if e.target.is_some() {
                w(
                    "原会话已断开或绑定已更改，请重新选择。",
                    "Session closed or binding changed. Select again.",
                )
            } else if empty {
                w(
                    "请先连接串口、蓝牙或 TCP 设备。",
                    "Connect a serial, BLE or TCP device first.",
                )
            } else {
                w(
                    "选择设备后可应用配置。",
                    "Choose a device to apply changes.",
                )
            },
            t,
        ));
    }
    if let Some(form) = simple_schema::builtin(e.id) {
        card = card.child(workspace::simple::fields(
            form, &e.pattern, &e.mapping, lang, t,
        ));
    }
    let mut actions = row().flex_wrap();
    for (id, label, reset) in [
        ("live-apply", w("应用绑定", "Apply"), false),
        ("live-reset", w("恢复纯文本", "Restore plain text"), true),
    ] {
        let button = Button::new(id)
            .label(label)
            .disabled(
                active.is_none()
                    || (reset && active.is_some_and(|b| b.protocol.id == "plain-text")),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                if let Some(b) = active {
                    app.apply_protocol(b, reset, window, cx);
                    cx.notify();
                }
            }));
        actions = actions.child(if reset {
            button.outline()
        } else {
            button.primary()
        });
    }
    if let Some(b) = active {
        actions = actions.child(hint(
            format!(
                "{}  {} · v{} · r{}",
                w("生效", "Active"),
                b.protocol.name,
                b.protocol.version,
                b.generation
            ),
            t,
        ));
    }
    card = card.child(actions);
    if matches!(e.id, "gh-uprotocol" | "gh-rpc") {
        card = card.child(declaration::controls(app, t, cx));
    }
    if let Some(msg) = &e.feedback {
        card = card.child(plain(msg.clone()));
    }
    let mut root = stack().w_full().gap_3().child(card);
    if !gh_sources.is_empty() {
        let mut bar = row()
            .flex_wrap()
            .child(heading(w("实时绘图", "Live plots")));
        for (by_function, label) in [
            (false, w("按设备", "By device")),
            (true, w("按功能", "By function")),
        ] {
            let button = Button::new(format!("gh-view-{by_function}"))
                .label(label)
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.protocol_panel.live.by_function = by_function;
                    cx.notify();
                }));
            bar = bar.child(if e.by_function == by_function {
                button.primary()
            } else {
                button.outline()
            });
        }
        let mut functions = panel(t).gap_2().child(bar);
        if e.by_function {
            functions = functions.child(app.cross_device_functions(
                gh_sources,
                lang == Language::English,
                cx,
            ));
        } else if let Some(b) = active.filter(|b| b.protocol.id == "gh-uprotocol") {
            if let Ok(s) = app.service.protocol_summary(b) {
                functions = functions.child(hint(
                    format!(
                        "{} {} · {} {} · {} {}",
                        w("记录", "Records"),
                        s.records,
                        w("控制帧", "Control"),
                        s.replies,
                        w("错误", "Errors"),
                        s.errors
                    ),
                    t,
                ));
            }
            functions = functions.child(app.function_buttons(b, lang == Language::English, cx));
        } else {
            functions = functions.child(hint(
                w(
                    "请在上方选择已绑定 GH µProtocol 的设备",
                    "Choose a GH µProtocol session above",
                ),
                t,
            ));
        }
        root = root.child(functions);
    }
    if let Some(b) = active.filter(|b| !matches!(b.protocol.id, "gh-uprotocol" | "raw"))
        && let Ok(s) = app.service.protocol_snapshot(b, 0)
    {
        let fields = route_fields(&s);
        let selected = e.field.clone().filter(|f| fields.contains(f));
        let label = w("绘图字段", "Plot field");
        let plot = Button::new("live-plot")
            .primary()
            .label(w("打开绘图", "Open plot"))
            .disabled(selected.is_none())
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some((route, field)) = selected.clone()
                    && app.protocol_panel.live.target == Some(b)
                    && app.binding_open(b)
                {
                    app.open_protocol_plot(b, name.clone(), route, field);
                    cx.notify();
                }
            }));
        let chooser = select(
            "live-field",
            label,
            w("选择数值字段", "Select a numeric field"),
            e.field.clone(),
            fields
                .into_iter()
                .map(|f| {
                    let name = format!("{} · {}", f.1, f.0);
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
                .child(hint(summary(&s, lang), t))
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
        w("文本行（自动补 LF）", "Text line (LF appended)")
    };
    let mut preview = panel(t).child(heading(w("试解", "Decode preview"))).child(
        row()
            .child(hint(sample, t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&e.sample).aria_label(sample)),
            )
            .child(
                Button::new("live-preview")
                    .label(w("试解", "Decode"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let e = &mut app.protocol_panel.live;
                        e.result = e.decode(cx, lang).unwrap_or_else(|err| vec![err]);
                        cx.notify();
                    })),
            ),
    );
    for line in &e.result {
        preview = preview.child(plain(line.clone()));
    }
    root = root.child(preview);
    if let Some(b) = active
        && b.protocol.id == e.id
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
                .child(Input::new(&e.command).aria_label(name));
            if binary(e.id) {
                cmd = cmd
                    .child(hint("HEX", t))
                    .child(Input::new(&e.params).aria_label("HEX"));
            }
        }
        cmd =
            cmd.child(
                row()
                    .flex_wrap()
                    .child(
                        Button::new("live-encode")
                            .label(w("预览编码", "Preview bytes"))
                            .on_click(cx.listener(move |app, _, _, cx| {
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
                                        .map_err(|err| err.to_string())
                                }) {
                                    Ok(preview) => e.preview = Some(preview),
                                    Err(err) => e.message = Some(err),
                                }
                                cx.notify();
                            })),
                    )
                    .child(Button::new("live-send").label(w("发送", "Send")).on_click(
                        cx.listener(move |app, _, _, cx| {
                            if !app.binding_open(b) {
                                return;
                            }
                            let e = &mut app.protocol_panel.live;
                            if e.target != Some(b) || e.id != b.protocol.id {
                                return;
                            }
                            e.preview = None;
                            e.message = Some(
                                match e.command(cx).and_then(|cmd| {
                                    let preview = app
                                        .service
                                        .preview_command(b, cmd)
                                        .map_err(|err| err.to_string())?;
                                    app.service
                                        .send_command(preview)
                                        .map_err(|err| err.to_string())
                                }) {
                                    Ok(_) => wf(lang, "已提交发送", "Send submitted").into(),
                                    Err(err) => err,
                                },
                            );
                            cx.notify();
                        }),
                    )),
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
        if let Some(msg) = &e.message {
            cmd = cmd.child(plain(msg.clone()));
        }
        root = root.child(cmd);
    }
    root.child(workspace::list(app, t, cx))
}

fn route_fields(s: &ProtocolSnapshot) -> Vec<(String, String)> {
    let mut fields = std::collections::BTreeSet::new();
    for r in &s.records {
        for (name, v) in &r.fields {
            if v.is_finite() {
                fields.insert((r.route.clone(), name.clone()));
            }
        }
    }
    fields.into_iter().collect()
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
            e.result = e.decode(cx, self.language).expect("preview");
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
