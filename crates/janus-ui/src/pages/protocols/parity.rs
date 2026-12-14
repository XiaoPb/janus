//! One protocol workspace: library, per-route editor, and read-only example sheets.
//! Fixture navigation is shared by buttons and the hidden parity harness.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum View {
    #[default]
    Library,
    Binding,
    Map,
    Test,
    Invalid,
    Apply,
    Rollback,
    Raw,
}
use View::*;
const SCENES: [(&str, View, usize); 11] = [
    ("protocols", Library, 0),
    ("protocols-uart", Binding, 0),
    ("protocols-ble", Binding, 1),
    ("protocols-tcp", Binding, 2),
    ("protocols-mqtt", Binding, 3),
    ("protocols-map", Map, 0),
    ("protocols-test", Test, 0),
    ("protocols-invalid", Invalid, 0),
    ("protocols-apply", Apply, 0),
    ("protocols-rollback", Rollback, 0),
    ("protocols-raw", Raw, 0),
];

// Extra QA fixture, not part of the eleven original prototype scenes.
const BOUND: &str = "protocols-bound";
fn bound_scope() -> Result<Scope, ActionError> {
    let mut scope = Scope::default();
    // Use real mock publish operations, never static binding labels.
    for (index, field, tx) in [
        (0, Field::Temperature, true),
        (1, Field::HeartRate, false),
        (2, Field::Voltage, true),
        (3, Field::Temperature, false),
    ] {
        scope.select(index);
        scope.apply(scope.version(), tx, field)?;
    }
    scope.select(0);
    Ok(scope)
}

fn scene(id: &str) -> Option<(View, usize)> {
    if id == BOUND {
        return Some((Library, 0));
    }
    SCENES
        .iter()
        .find(|(name, _, _)| *name == id)
        .map(|&(_, view, target)| (view, target))
}

impl ProtocolPanel {
    pub fn supports_scene(id: &str) -> bool {
        scene(id).is_some()
    }

    pub fn stage_scene(
        &mut self,
        id: &str,
        _window: &mut Window,
        _cx: &mut Context<JanusApp>,
    ) -> bool {
        let Some((view, target)) = scene(id) else {
            return false;
        };
        if id == BOUND {
            let Ok(bound) = bound_scope() else {
                return false;
            };
            self.scope = bound;
        }
        self.select(target);
        self.view = view;
        true
    }
}

fn go(
    label: &'static str,
    id: &'static str,
    dest: View,
    ix: Option<usize>,
    cx: &mut Context<JanusApp>,
) -> Button {
    Button::new(id)
        .label(label)
        .on_click(cx.listener(move |app, _, _, cx| {
            let p = &mut app.protocol_panel;
            if let Some(index) = ix {
                p.select(index);
            }
            p.view = dest;
            cx.notify();
        }))
}

fn arrow(t: Tokens) -> Icon {
    Icon::new(IconId::Right)
        .size(px(14.))
        .text_color(rgb(t.accent))
}
fn preview_link(
    label: &'static str,
    id: &'static str,
    view: View,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Button {
    go(label, id, view, Some(0), cx)
        .link()
        .text_color(rgb(t.accent))
        .child(arrow(t))
}

fn row() -> Div {
    div().flex().items_center().min_w_0().gap_2()
}
fn stack() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}
fn heading(text: &'static str) -> Div {
    div()
        .text_base()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .child(text)
}
fn panel(t: Tokens) -> Div {
    stack()
        .p_3()
        .border_1()
        .border_color(rgb(t.line))
        .rounded_lg()
        .bg(rgb(t.surface))
}
fn hint(text: impl Into<gpui_kit::SharedString>, t: Tokens) -> Div {
    plain(text).text_color(rgb(t.ink_muted))
}
fn cells<'a>(items: impl IntoIterator<Item = &'a str>, header: bool, t: Tokens) -> Div {
    let mut r = row().px_2().py(px(t.density.padding(8.)));
    r = if header {
        r.bg(rgb(t.surface_hover))
            .rounded_md()
            .text_color(rgb(t.ink_muted))
    } else {
        r.border_b_1().border_color(rgb(t.line))
    };
    for item in items {
        r = r.child(plain(item.to_owned()).flex_1().min_w_0().truncate());
    }
    r
}
fn table<const N: usize>(t: Tokens, head: [&str; N], rows: &[[&str; N]]) -> Div {
    let mut root = div().flex().flex_col().child(cells(head, true, t));
    for r in rows {
        root = root.child(cells(*r, false, t));
    }
    root
}

/// Reuse the R6 library components without the mock registry, fixtures or mutations.
pub(crate) fn live_library(app: &JanusApp, t: Tokens) -> Div {
    let w = |zh, en| wf(app.language, zh, en);
    let mut list = stack().child(cells(
        [
            w("目标设备", "Target"),
            w("协议", "Protocol"),
            w("版本", "Version"),
            w("帧上限", "Frame limit"),
        ],
        true,
        t,
    ));
    let mut devices = stack();
    let mut count = 0;
    for route in [crate::Route::Uart, crate::Route::Tcp, crate::Route::Mqtt] {
        let mut tabs = if route == crate::Route::Uart {
            app.live_configs
                .iter()
                .map(|(&id, p)| (id, p.port_name.clone()))
                .collect()
        } else {
            app.devices_ui.tabs(route.key(), app.language)
        };
        tabs.sort_by_key(|(id, _)| *id);
        for (id, name) in tabs {
            let Some(key) = app.service.session_key(id) else {
                continue;
            };
            if app
                .service
                .live_session(key)
                .is_none_or(|live| live.state != janus_services::TransportState::Open)
            {
                continue;
            }
            count += 1;
            let endpoint = format!("{} · {name}", route.title(app.language));
            let mut item = panel(t).child(plain(endpoint.clone()));
            if let Ok(binding) = app.service.stream_binding(id) {
                let p = binding.protocol;
                list = list.child(cells(
                    [
                        endpoint.as_str(),
                        p.name,
                        &format!("v{}", p.version),
                        &format!("{} B", p.max_frame_bytes),
                    ],
                    false,
                    t,
                ));
                item = item.child(hint(
                    format!("{} · v{} · r{}", p.id, p.version, binding.generation),
                    t,
                ));
            } else {
                let reason = w("无可用的流协议绑定", "No stream binding available");
                item = item.child(hint(reason, t));
                list = list.child(cells([endpoint.as_str(), "—", "—", "—"], false, t));
            }
            devices = devices.child(item);
        }
    }
    if count == 0 {
        list = list.child(hint(w("暂无已连接设备", "No connected devices"), t).p_2());
        devices = devices.child(panel(t).child(hint(
            w(
                "连接串口或 TCP 后可查看当前绑定。",
                "Connect UART or TCP to inspect its binding.",
            ),
            t,
        )));
    }
    stack()
        .w_full()
        .gap_3()
        .child(
            row()
                .justify_between()
                .child(
                    div().flex_1().min_w_0().child(page_header(
                        w("协议库", "Protocol library"),
                        Some(
                            w(
                                "实时绑定只读，暂不支持从此处切换协议。",
                                "Live bindings are read-only. Editing is not available here.",
                            )
                            .into(),
                        ),
                        &t,
                    )),
                )
                .child(
                    Button::new("protocol-manage")
                        .label(w("配置设备绑定", "Configure binding"))
                        .disabled(true),
                ),
        )
        .child(panel(t).child(list))
        .child(
            row()
                .child(Icon::new(IconId::Protocols).text_color(rgb(t.accent)))
                .child(heading(w("设备配置", "Device profiles")))
                .child(hint(count.to_string(), t)),
        )
        .child(devices)
}

pub(super) fn library(
    p: &ProtocolPanel,
    t: Tokens,
    lang: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| wf(lang, zh, en);
    let templates = [
        [
            w("JSON 遥测", "JSON telemetry"),
            w("行 / 独立消息", "Line / message"),
            w("字段与时基", "Fields & time"),
            w("只读示例", "Example only"),
        ],
        [
            w("单键数值", "Key / value"),
            "LF / CRLF",
            w("数值采样", "Numeric samples"),
            "UTF-8 · 64 KiB",
        ],
        [
            "GH3036",
            w("二进制帧", "Binary"),
            w("设备指令", "Commands"),
            w("需匹配设备", "Device required"),
        ],
        [
            "GH3220",
            w("二进制帧", "Binary"),
            w("独立通道", "Channels"),
            w("需匹配设备", "Device required"),
        ],
        [
            w("Lua 扩展", "Lua extension"),
            w("脚本定义", "Script"),
            w("解析钩子", "Parser hooks"),
            w("隔离与限额", "Sandbox limits"),
        ],
    ];
    let mut list = div().flex().flex_col().child(cells(
        [
            w("协议模板", "Protocol"),
            w("输入边界", "Framing"),
            w("能力", "Capability"),
            w("运行约束", "Constraints"),
            w("预览", "Preview"),
        ],
        true,
        t,
    ));
    for (i, cols) in templates.iter().enumerate() {
        let mut r = row()
            .px_2()
            .py_1()
            .min_h(px(38.))
            .border_b_1()
            .border_color(rgb(t.line));
        for col in cols {
            r = r.child(plain(*col).flex_1().min_w_0().truncate());
        }
        let action = match i {
            0 => div().child(preview_link(
                w("字段映射", "Field map"),
                "protocol-open-map",
                Map,
                t,
                cx,
            )),
            1 => div().child(preview_link(
                w("离线试解", "Try codec"),
                "protocol-try",
                Binding,
                t,
                cx,
            )),
            _ => div().child(hint(w("暂未接入", "Unavailable"), t)),
        };
        list = list.child(r.child(action.flex_1().min_w_0()));
    }
    let sources = p.plot_sources();
    let mut devices = div().flex().flex_wrap().gap_2();
    for (ix, (name, media)) in [
        ("COM3", w("UART · 字节流", "UART · stream")),
        ("Sensor A", "BLE · GATT"),
        ("192.0.2.24:9000", w("TCP · 字节流", "TCP · stream")),
        (
            "broker.example.org",
            w("MQTT · 2 个主题", "MQTT · 2 topics"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut device = panel(t)
            .flex_1()
            .min_w(px(135.))
            .child(
                Button::new(("protocol-target-card", ix))
                    .ghost()
                    .compact()
                    .accessibility_label(name)
                    .child(
                        row()
                            .w_full()
                            .child(plain(name).truncate().flex_1())
                            .child(arrow(t)),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.protocol_panel.select(ix);
                        app.protocol_panel.view = Binding;
                        cx.notify();
                    })),
            )
            .child(hint(media, t));
        let mut bound = false;
        for source in sources.iter().filter(|s| s.endpoint == TARGETS[ix].id) {
            bound = true;
            if ix == 3 {
                device = device.child(hint(source.route.clone(), t));
            }
            device = device.child(
                plain(format!(
                    "{} v1 · {} · r{}",
                    w("单键", "Text"),
                    source.channel,
                    source.revision
                ))
                .text_color(rgb(t.accent)),
            );
        }
        if !bound {
            device = device.child(hint(w("未绑定", "Unbound"), t));
        }
        if ix == 0 {
            device = device
                .child(hint(w("只读示例", "Examples only"), t).text_xs())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(preview_link(
                            w("字段与命令", "Fields"),
                            "protocol-card-map",
                            Map,
                            t,
                            cx,
                        ))
                        .child(preview_link(
                            w("发布与回退", "Revisions"),
                            "protocol-card-revisions",
                            Apply,
                            t,
                            cx,
                        )),
                );
        }
        devices = devices.child(device);
    }
    stack()
        .w_full()
        .gap_3()
        .child(
            row()
                .justify_between()
                .child(hint(
                    w(
                        "5 个模板   /   4 个设备配置",
                        "5 templates   /   4 device profiles",
                    ),
                    t,
                ))
                .child(hint(
                    w("离线模拟 · 不写入设备", "Offline · no device I/O"),
                    t,
                )),
        )
        .child(
            row()
                .justify_between()
                .child(
                    div().flex_1().min_w_0().child(page_header(
                        w("协议库", "Protocol library"),
                        Some(
                            w(
                                "按端点独立配置。更新模板不会覆盖已绑定的版本。",
                                "Each route retains its published version.",
                            )
                            .into(),
                        ),
                        &t,
                    )),
                )
                .child(
                    go(
                        w("配置设备绑定", "Configure binding"),
                        "protocol-manage",
                        Binding,
                        None,
                        cx,
                    )
                    .primary(),
                ),
        )
        .child(panel(t).child(list))
        .child(
            row()
                .child(Icon::new(IconId::Protocols).text_color(rgb(t.accent)))
                .child(heading(w("设备配置", "Device profiles")))
                .child(hint(
                    w("按设备与端点区分", "Scoped by device and endpoint"),
                    t,
                )),
        )
        .child(devices)
}

fn nav(
    example: bool,
    t: Tokens,
    title: &'static str,
    lang: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| wf(lang, zh, en);
    let mut bar = row()
        .flex_wrap()
        .border_b_1()
        .border_color(rgb(t.line))
        .pb_1()
        .child(
            go(
                w("协议库", "Library"),
                "protocol-library",
                Library,
                None,
                cx,
            )
            .ghost(),
        )
        .child(Icon::new(IconId::Right).text_color(rgb(t.ink_muted)));
    if example {
        bar = bar
            .child(
                go(
                    w("COM3 绑定", "COM3 binding"),
                    "protocol-breadcrumb-com3",
                    Binding,
                    Some(0),
                    cx,
                )
                .link()
                .text_color(rgb(t.accent)),
            )
            .child(Icon::new(IconId::Right).text_color(rgb(t.ink_muted)));
    }
    bar.child(plain(title)).child(div().flex_1()).child(hint(
        w("离线模拟 · 不写入设备", "Offline · no device I/O"),
        t,
    ))
}

pub(super) fn route_details(
    p: &ProtocolPanel,
    t: Tokens,
    lang: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| wf(lang, zh, en);
    let target = p.scope.target();
    let (identity, framing, note) = match p.scope.index() {
        0 => (
            "bench-01  /  COM3",
            "UART · LF / CRLF · 64 KiB",
            w(
                "按端点缓冲。超长帧丢弃至下一行。",
                "Buffer per route. Discard overflow through LF.",
            ),
        ),
        1 => (
            "sensor-a  /  FFF0",
            "GATT · FFF1 Notify → FFF2 Write",
            w(
                "仅匹配所选通知实例。GH3036 尚未接入。",
                "Only the selected notify instance. GH3036 unavailable.",
            ),
        ),
        2 => (
            "bridge-24  /  192.0.2.24:9000",
            "TCP · Socket RX · LF",
            w(
                "读取块不是帧。重连不延续半帧。",
                "Read boundaries are not frames. Reset fragments on reconnect.",
            ),
        ),
        _ => (
            "broker.example.org  /  lab/+/data",
            "MQTT · QoS 1 · Retain 0 · DUP 0",
            w(
                "按实际主题隔离载荷。当前路由只读。",
                "Isolate actual topics. Read-only route.",
            ),
        ),
    };
    let mut header = nav(false, t, w("设备绑定", "Device binding"), lang, cx);
    if p.from_plot {
        header = header.child(
            Button::new("protocol-back-to-plot")
                .ghost()
                .label(w("返回绘图", "Back to plot"))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.goto(crate::Route::Plot);
                    cx.notify();
                })),
        );
    }
    stack()
        .child(header)
        .child(
            row()
                .flex_wrap()
                .child(heading(w("设备绑定", "Device binding")))
                .child(hint(identity, t))
                .child(div().flex_1())
                .child(
                    go(
                        w("字段与命令示例", "Field map example"),
                        "proto-example",
                        Map,
                        None,
                        cx,
                    )
                    .outline(),
                ),
        )
        .child(
            row()
                .flex_wrap()
                .child(plain(framing).text_color(rgb(t.accent)))
                .child(hint(note, t)),
        )
        .child(hint(format!("{}  ·  plain-text v1", target.label), t))
}

const NORMAL: &str =
    r#"{"ts":1797143538170,"ppg":{"g":18208,"r":16021,"ir":19134},"acc":{"x":122,"y":-9}}"#;
const BAD: &str = r#"{"ts":1797143538170,"ppg":{"g":"NaN"}}"#;
const SECOND: &str =
    r#"{"ts":1797143538210,"ppg":{"g":18214,"r":16012,"ir":19130},"acc":{"x":125,"y":-8}}"#;

// Local validation of the two immutable UI examples, not a registered codec.
// No sample is emitted for a malformed row; LF starts an independent frame.
#[derive(Debug, PartialEq)]
struct FrameCheck {
    timestamp: Option<u64>,
    values: Result<[String; 5], &'static str>,
}

fn check_frame(line: &str) -> FrameCheck {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(line) else {
        return FrameCheck {
            timestamp: None,
            values: Err("JSON"),
        };
    };
    let timestamp = json["ts"].as_u64();
    let count = |key: &str, path| {
        json["ppg"][key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(|n| n.to_string())
            .ok_or(path)
    };
    let gravity = |key: &str, path| {
        json["acc"][key]
            .as_f64()
            .map(|n| (n / 1000.) as f32)
            .filter(|n| n.is_finite())
            .map(|n| format!("{n:.3}").replace('-', "−"))
            .ok_or(path)
    };
    let values = (|| {
        timestamp.ok_or("$.ts")?;
        Ok([
            count("g", "$.ppg.g")?,
            count("r", "$.ppg.r")?,
            count("ir", "$.ppg.ir")?,
            gravity("x", "$.acc.x")?,
            gravity("y", "$.acc.y")?,
        ])
    })();
    FrameCheck { timestamp, values }
}

fn sample_row(t: Tokens, frame: &FrameCheck) -> Div {
    let mut r = row()
        .px_2()
        .py(px(t.density.padding(4.)))
        .border_b_1()
        .border_color(rgb(t.line))
        .child(
            plain(
                frame
                    .timestamp
                    .map_or_else(|| "—".into(), |v| v.to_string()),
            )
            .w(px(114.))
            .flex_shrink_0(),
        );
    for i in 0..5 {
        let value = frame.values.as_ref().map_or("—", |v| v[i].as_str());
        r = r.child(plain(value.to_owned()).min_w_0().flex_1());
    }
    r
}

// The same tracks serve both headings and records. Only the byte preview
// expands, so longer data or translated status text cannot shift the columns.
fn rx_history_row(t: Tokens, cells: [&str; 5], valid: Option<bool>) -> Div {
    let [number, time, direction, prefix, status] = cells;
    let mut r = row().px_1();
    let mut state = plain(status.to_owned()).w(px(92.)).flex_shrink_0();
    if let Some(ok) = valid {
        state = state.text_color(rgb(if ok { t.ok } else { t.danger }));
    } else {
        r = r
            .py_1()
            .rounded_md()
            .bg(rgb(t.surface_hover))
            .text_color(rgb(t.ink_muted));
    }
    r.child(plain(number.to_owned()).w(px(34.)).flex_shrink_0())
        .child(plain(time.to_owned()).w(px(120.)).flex_shrink_0())
        .child(plain(direction.to_owned()).w(px(60.)).flex_shrink_0())
        .child(hint(prefix.to_owned(), t).flex_1().min_w_0().truncate())
        .child(state)
}

fn rx_record(number: usize, line: &str, lang: Language) -> ([String; 5], bool) {
    let frame = check_frame(line);
    let ok = frame.values.is_ok();
    let mut prefix = line
        .bytes()
        .take(12)
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    if line.len() > 12 {
        prefix.push_str(" …");
    }
    let status = if ok {
        wf(lang, "通过", "Passed")
    } else {
        wf(lang, "字段异常", "Invalid field")
    };
    (
        [
            format!("{number:02}"),
            frame
                .timestamp
                .map_or_else(|| "—".to_owned(), |v| v.to_string()),
            "RX".to_owned(),
            prefix,
            status.to_owned(),
        ],
        ok,
    )
}

// A matching caption is not a binding: the JSON sheet never publishes a source.
fn uart_demo(sources: &[LiveSource]) -> Option<&LiveSource> {
    let uart = TARGETS.iter().find(|t| t.id == "uart")?;
    let mut matches = sources
        .iter()
        .filter(|s| s.endpoint == uart.id && s.route == uart.rx);
    let source = matches.next()?;
    matches.next().is_none().then_some(source)
}

fn mock_status(source: Option<&LiveSource>, lang: Language) -> String {
    let Some(source) = source else {
        return wf(lang, "UART 模拟源 · 未绑定", "UART mock · unbound").into();
    };
    let unit = Field::ALL
        .into_iter()
        .find(|f| f.key() == source.channel)
        .map_or("—", |f| f.unit());
    format!(
        "{} r{} · {} ({})",
        wf(lang, "UART 模拟源 · 已应用", "UART mock · applied"),
        source.revision,
        source.channel,
        unit
    )
}

pub(super) fn example(
    p: &ProtocolPanel,
    v: View,
    t: Tokens,
    lang: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| wf(lang, zh, en);
    let title = match v {
        Map => w("字段与命令", "Fields and commands"),
        Test | Invalid => w("解析测试", "Decoder test"),
        Apply => w("发布与回退", "Publish and roll back"),
        Rollback => w("回退确认", "Confirm rollback"),
        Raw => w("原始诊断", "Raw diagnostics"),
        _ => unreachable!(),
    };
    let mut actions = row()
        .flex_wrap()
        .child(heading(title))
        .child(div().flex_1());
    let mut body = stack().gap_2();
    let map = go(w("字段与命令", "Field map"), "proto-fields", Map, None, cx);
    let test = go(w("测试解析", "Test decoding"), "proto-test", Test, None, cx);
    let invalid = go(
        w("切换到异常帧", "Show invalid frame"),
        "proto-invalid",
        Invalid,
        None,
        cx,
    );
    let publish = go(
        w("发布与回退", "Publish & rollback"),
        "proto-publish",
        Apply,
        None,
        cx,
    );
    match v {
        Map => {
            actions = actions.child(publish.outline()).child(test.primary());
            let raw = w("原值", "Raw");
            let yes = w("已选择", "Selected");
            let no = w("未选择", "Not selected");
            body = body
                .child(
                    panel(t)
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .child(heading(w("采样字段", "Sample fields")))
                                .child(hint(
                                    w(
                                        "$.ts · Unix 毫秒，缺失时取接收时间",
                                        "$.ts · Unix ms; fallback: receive time",
                                    ),
                                    t,
                                )),
                        )
                        .child(table(
                            t,
                            [
                                "JSON",
                                w("样本名", "Field"),
                                w("类型", "Type"),
                                w("单位", "Unit"),
                                w("转换", "Scale"),
                                w("绘图默认", "Plot"),
                            ],
                            &[
                                ["$.ppg.g", "Green", "u32", "ADC", raw, yes],
                                ["$.ppg.r", "Red", "u32", "ADC", raw, no],
                                ["$.ppg.ir", "IR", "u32", "ADC", raw, no],
                                ["$.acc.x", "AccX", "f32", "g", "÷ 1000", yes],
                                ["$.acc.y", "AccY", "f32", "g", "÷ 1000", no],
                            ],
                        )),
                )
                .child(
                    panel(t)
                        .child(heading(w("命令映射", "Command map")))
                        .child(table(
                            t,
                            [
                                w("命令键", "Command"),
                                w("参数", "Parameter"),
                                "UTF-8 + LF",
                                w("响应字段", "Response"),
                            ],
                            &[
                                [
                                    "sample.start",
                                    "rate · u16",
                                    r#"{"cmd":"start","rate":25}"#,
                                    "$.ack",
                                ],
                                ["sample.stop", "—", r#"{"cmd":"stop"}"#, "$.ack"],
                            ],
                        ))
                        .child(hint(
                            w(
                                "编码样例只读，不执行命令。",
                                "Example payloads only. No command is sent.",
                            ),
                            t,
                        )),
                );
        }
        Test | Invalid => {
            let bad = v == Invalid;
            actions = actions
                .child(go(w("原始诊断", "Raw diagnostics"), "proto-raw", Raw, None, cx).outline())
                .child(if bad {
                    go(
                        w("切换到正常帧", "Show valid frame"),
                        "proto-normal",
                        Test,
                        None,
                        cx,
                    )
                    .primary()
                } else {
                    invalid.outline()
                });
            let first = if bad { BAD } else { NORMAL };
            let frames = [first, SECOND].map(check_frame);
            let recovered = frames[0].values.is_err() && frames[1].values.is_ok();
            let valid = frames.iter().all(|f| f.values.is_ok());
            let outcome = if recovered {
                w(
                    "已跳过第 1 帧 · 第 2 帧恢复",
                    "Frame 1 skipped · frame 2 recovered",
                )
            } else if valid {
                w(
                    "示例通过 · 2 帧，10 个样本",
                    "Example passed · 2 frames, 10 samples",
                )
            } else {
                w("示例校验失败", "Example validation failed")
            };
            let explanation = if let Some(path) =
                frames.iter().find_map(|f| f.values.as_ref().err())
            {
                if *path == "$.ppg.g" && first == BAD {
                    w("第 1 帧 · $.ppg.g 需要 u32，收到字符串。保留原始字节，从下一行继续。",
                        "Frame 1 · $.ppg.g requires u32, not a string. Bytes retained; continuing at LF.").to_string()
                } else {
                    format!("{}: {path}", w("字段或语法错误", "Invalid field or syntax"))
                }
            } else {
                w(
                    "已校验时间戳、数值范围和字段类型；不会应用到设备。",
                    "Timestamp, ranges and types checked. No device changes.",
                )
                .to_string()
            };
            let mut headers = row()
                .px_2()
                .py_1()
                .bg(rgb(t.surface_hover))
                .rounded_md()
                .child(plain("Unix ms").w(px(114.)).flex_shrink_0());
            for key in [
                "Green · ADC",
                "Red · ADC",
                "IR · ADC",
                "AccX · g",
                "AccY · g",
            ] {
                headers = headers.child(plain(key).flex_1().min_w_0());
            }
            body = body
                .child(
                    panel(t)
                        .gap_1()
                        .child(heading(w(
                            "原始输入 · JSON Lines / UTF-8 / LF",
                            "Input · JSON Lines / UTF-8 / LF",
                        )))
                        .child(plain(format!("01   {first}")))
                        .child(plain(format!("02   {SECOND}"))),
                )
                .child(
                    panel(t)
                        .gap_1()
                        .child(heading(outcome).text_color(rgb(if valid {
                            t.ok
                        } else {
                            t.danger
                        })))
                        .child(hint(explanation, t))
                        .child(headers)
                        .child(sample_row(t, &frames[0]))
                        .child(sample_row(t, &frames[1])),
                );
            let mut links = row().flex_wrap().child(map.outline());
            if valid {
                links = links.child(publish.primary());
            }
            body = body.child(links);
        }
        Raw => {
            let sources = p.plot_sources();
            let demo = if let Some(source) = uart_demo(&sources).cloned() {
                Button::new("proto-raw-source")
                    .outline()
                    .label(w("串口模拟源", "UART mock source"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if uart_demo(&app.protocol_panel.plot_sources()) == Some(&source)
                            && app.plot_workspace.show_bound_source(&source)
                        {
                            app.goto(crate::Route::Plot);
                        }
                        cx.notify();
                    }))
            } else {
                Button::new("proto-raw-source")
                    .outline()
                    .disabled(true)
                    .label(w("串口模拟源未绑定", "UART mock unbound"))
            };
            actions = actions
                .child(
                    Button::new("proto-raw-uart")
                        .outline()
                        .label(w("返回串口工作区", "UART workspace"))
                        .on_click(cx.listener(|app, _, _, cx| {
                            // Preserve the current UART tab and the protocol preview.
                            app.goto(crate::Route::Uart);
                            cx.notify();
                        })),
                )
                .child(demo)
                .child(
                    go(
                        w("查看异常解析", "Inspect failed frame"),
                        "proto-raw-error",
                        Invalid,
                        None,
                        cx,
                    )
                    .outline(),
                );
            let mut history = panel(t)
                .gap_1()
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(heading(w(
                            "接收记录 · 固定样本 S-041",
                            "RX history · Fixed sample S-041",
                        )))
                        .child(hint(mock_status(uart_demo(&sources), lang), t)),
                )
                .child(rx_history_row(
                    t,
                    [
                        w("序号", "No."),
                        w("设备时间 · ms", "Device time · ms"),
                        w("方向", "Direction"),
                        w("字节前缀 · HEX", "Byte prefix · HEX"),
                        w("解析状态", "Decode status"),
                    ],
                    None,
                ));
            for (i, line) in [BAD, SECOND].into_iter().enumerate() {
                let (cells, ok) = rx_record(i + 1, line, lang);
                history = history.child(rx_history_row(
                    t,
                    cells.each_ref().map(String::as_str),
                    Some(ok),
                ));
            }
            body = body.child(history);
            let raw = format!("{BAD}\n");
            let mut details = panel(t)
                .gap_1()
                .child(heading(w("第 1 帧 · ASCII / HEX", "Frame 1 · ASCII / HEX")))
                .child(plain(format!("ASCII   {BAD}  ␊")));
            for chunk in raw.as_bytes().chunks(16) {
                details = details.child(
                    plain(
                        chunk
                            .iter()
                            .map(|b| format!("{b:02X}"))
                            .collect::<Vec<_>>()
                            .join("  "),
                    )
                    .text_color(rgb(t.accent)),
                );
            }
            body = body.child(details.child(hint(
                w(
                    "本帧没有绘图样本。查看日志不会回放或重发。",
                    "No plot samples. Inspection never replays or transmits.",
                ),
                t,
            )));
        }
        Apply | Rollback => {
            let back = v == Rollback;
            actions = actions.child(if back {
                go(
                    w("取消回退", "Cancel rollback"),
                    "proto-cancel",
                    Apply,
                    None,
                    cx,
                )
                .outline()
            } else {
                go(
                    w("查看回退方案", "Review rollback"),
                    "proto-rollback",
                    Rollback,
                    None,
                    cx,
                )
                .outline()
            });
            actions = actions.child(Button::new("protocol-no-commit").disabled(true).label(
                if back {
                    w("确认回退 · 未接入", "Rollback unavailable")
                } else {
                    w("应用 r4 · 未接入", "Apply r4 unavailable")
                },
            ));
            let device = w("设备时间优先", "Device first");
            body = body
                .child(
                    panel(t)
                        .child(heading(w("版本差异", "Revision comparison")))
                        .child(table(
                            t,
                            [
                                w("配置项", "Setting"),
                                w("生效示例 · r3", "Active example · r3"),
                                if back {
                                    w("回退目标 · r2", "Restore · r2")
                                } else {
                                    w("候选版本 · r4", "Candidate · r4")
                                },
                            ],
                            &[
                                [
                                    w("绘图默认字段", "Default series"),
                                    "Green, AccX",
                                    if back { "Green" } else { "Green, AccX" },
                                ],
                                [
                                    w("时间来源", "Time source"),
                                    device,
                                    if back {
                                        w("主机时间", "Host time")
                                    } else {
                                        device
                                    },
                                ],
                                [w("采样字段", "Fields"), "5", if back { w("3 项 · 无加速度", "3 · no acceleration") } else { "5" }],
                                [
                                    w("命令映射", "Commands"),
                                    "sample.start",
                                    if back {
                                        "—"
                                    } else {
                                        "sample.start / sample.stop"
                                    },
                                ],
                            ],
                        )),
                )
                .child(
                    panel(t)
                        .child(heading(w("影响与恢复", "Impact and recovery")))
                        .child(plain(if back {
                            w(
                                "回退将停止追加 AccX、AccY，历史数据保留。",
                                "Rollback stops AccX and AccY; history is retained.",
                            )
                        } else {
                            w(
                                "新帧使用 r4，历史样本保留原版本。",
                                "New frames use r4; historical revisions remain intact.",
                            )
                        }))
                        .child(hint(
                            w(
                                "仅影响当前端点。加载失败保留 r3 与原始输入。",
                                "Only this endpoint switches at a frame boundary. Failure keeps r3 and raw input.",
                            ),
                            t,
                        )),
                )
                .child(
                    row()
                        .flex_wrap()
                        .child(map.outline())
                        .child(test.outline())

                );
        }
        _ => unreachable!(),
    }
    stack()
        .gap_1()
        .w_full()
        .child(nav(true,t, title, lang, cx))
        .child(actions)
        .child(
            row()
                .flex_wrap()
                .justify_between()
                .child(hint(
                    w(
                        "COM3 / bench-01 / uart:main   ·   Telemetry v2 · r3 只读样本，不写入设备",
                        "COM3 / bench-01 / uart:main   ·   Telemetry v2 · r3 read-only fixture, no device changes",
                    ),
                    t,
                ))
                .child(
                    go(
                        w("编辑单键绑定", "Edit text binding"),
                        "proto-real-editor",
                        Binding,
                        Some(0),
                        cx,
                    )
                    .ghost(),
                ),
        )
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_scene_uses_mock_sources_not_example_data() {
        assert_eq!(scene("protocols-bound"), Some((Library, 0)));
        assert!(!ProtocolPanel::supports_scene("protocols-bound-extra"));
        let mut scope = bound_scope().unwrap();
        let sources = scope.plot_sources();
        assert_eq!(sources.len(), 4);
        assert_eq!(sources[0].revision, 1);
        assert_eq!(sources[0].channel, "temp");
        assert_eq!(sources[3].route, "lab/a/data");
        assert_eq!(sources[3].revision, 4);
        scope.clear(1).unwrap();
        assert_eq!(scope.plot_sources(), sources[1..]);
    }
    #[test]
    fn diagnostic_source_is_only_a_unique_uart_rx_binding() {
        let mut sources = bound_scope().unwrap().plot_sources();
        let uart = sources.remove(0);
        assert!(uart_demo(&sources).is_none());
        let mut wrong = uart.clone();
        wrong.route = "uart:main".into();
        sources.push(wrong);
        assert!(uart_demo(&sources).is_none());
        sources.push(uart.clone());
        assert_eq!(uart_demo(&sources), Some(&uart));
        sources.push(uart);
        assert!(uart_demo(&sources).is_none());
    }
    #[test]
    fn raw_history_keeps_device_time_and_decode_result_in_separate_columns() {
        let (first, valid) = rx_record(1, BAD, Language::English);
        assert!(!valid);
        assert_eq!(
            first,
            [
                "01",
                "1797143538170",
                "RX",
                "7B 22 74 73 22 3A 31 37 39 37 31 34 …",
                "Invalid field"
            ]
        );
        let (second, valid) = rx_record(2, SECOND, Language::English);
        assert!(valid);
        assert_eq!(second[0], "02");
        assert_eq!(second[1], "1797143538210");
        assert_eq!(second[4], "Passed");
        let (short, valid) = rx_record(3, "{}", Language::English);
        assert!(!valid);
        assert_eq!(short[1], "—");
        assert_eq!(short[3], "7B 7D");
    }
    #[test]
    fn raw_status_uses_applied_metadata_not_the_fixture() {
        let mut uart = bound_scope().unwrap().plot_sources().remove(0);
        let en = Language::English;
        assert_eq!(mock_status(None, en), "UART mock · unbound");
        assert_eq!(
            mock_status(Some(&uart), en),
            "UART mock · applied r1 · temp (°C)"
        );
        uart.revision = 42;
        uart.channel = Field::Voltage.key().into();
        assert_eq!(
            mock_status(Some(&uart), en),
            "UART mock · applied r42 · voltage (V)"
        );
    }
    #[test]
    fn exact_protocol_scene_routes() {
        let mut seen = std::collections::HashSet::new();
        for (id, view, index) in SCENES {
            assert!(seen.insert(id));
            assert_eq!(scene(id), Some((view, index)));
            assert!(index < TARGETS.len());
            assert!(ProtocolPanel::supports_scene(id));
        }
        assert_eq!(seen.len(), 11);
        for id in [
            "protocols-json",
            "protocols-map--compact",
            "protocols-send",
            "protocols-fake",
            "protocols-raw-old",
            "uart",
        ] {
            assert!(!ProtocolPanel::supports_scene(id));
        }
    }
    #[test]
    fn sample_validation_skips_invalid_rows_and_recovers_after_lf() {
        let lines = format!("{BAD}\n{SECOND}\n");
        let rows: Vec<_> = lines.lines().map(check_frame).collect();
        assert_eq!(rows[0].timestamp, Some(1797143538170));
        assert_eq!(rows[0].values, Err("$.ppg.g"));
        assert_eq!(
            rows[1].values.as_ref().unwrap(),
            &["18214", "16012", "19130", "0.125", "−0.008"]
        );
        assert_eq!(check_frame(NORMAL).values.unwrap()[0], "18208");
        assert_eq!(check_frame("{").values, Err("JSON"));
        assert_eq!(check_frame("{}").values, Err("$.ts"));
        for value in ["4294967296", "-1", "1.2"] {
            assert_eq!(
                check_frame(&NORMAL.replace("18208", value)).values,
                Err("$.ppg.g")
            );
        }
        assert_eq!(
            check_frame(&NORMAL.replace("122", "1e100")).values,
            Err("$.acc.x")
        );
    }
    #[test]
    fn fixture_expectations_do_not_mutate_real_catalog() {
        let sample = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(sample(NORMAL)["ppg"]["g"], 18208);
        assert_eq!(sample(SECOND)["acc"]["y"], -8);
        assert!(sample(BAD)["ppg"]["g"].is_string());
        assert_eq!(MockFacade::default().protocols().len(), 1);
        assert_eq!(MockFacade::default().protocols()[0].id, "plain-text");
    }
}
