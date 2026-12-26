//! Operator-owned loopback Modbus TCP simulator. Separate from attached sessions.
use super::*;
use janus_services::{
    ModbusSimulatorConfig as Config, ModbusSimulatorTable as Table, ModbusSimulatorValue as Value,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[test]
fn simulator_draft_is_loopback_only_and_readonly_by_default() {
    let c = parse_config("127.0.0.1:0", "1", "256", false).unwrap();
    assert_eq!(c, Config::default());
    assert!(!c.allow_writes);
    assert!(
        parse_config("[::1]:0", "255", "4096", true)
            .unwrap()
            .allow_writes
    );
    for bind in [
        "0.0.0.0:0",
        "127.0.0.2:0",
        "[::]:0",
        "192.168.1.1:502",
        "localhost:502",
    ] {
        assert!(parse_config(bind, "1", "256", false).is_none());
    }
    assert!(parse_config("127.0.0.1:0", "0", "256", false).is_none());
    assert!(parse_config("127.0.0.1:0", "248", "256", false).is_none());
    assert!(parse_config("127.0.0.1:0", "1", "4097", false).is_none());
    assert_eq!(local_value(Table::Coils, "1"), Some(Value::Bit(true)));
    assert_eq!(
        local_value(Table::DiscreteInputs, "0"),
        Some(Value::Bit(false))
    );
    assert_eq!(
        local_value(Table::InputRegisters, "0xFFFF"),
        Some(Value::Register(65535))
    );
    assert_eq!(local_value(Table::HoldingRegisters, "-1"), None);
    assert_eq!(local_value(Table::Coils, "2"), None);
}
const PAGE_SIZE: u16 = 64;
fn parse_config(bind: &str, unit: &str, size: &str, allow_writes: bool) -> Option<Config> {
    let bind: SocketAddr = bind.trim().parse().ok()?;
    if !matches!(bind.ip(),IpAddr::V4(ip) if ip==Ipv4Addr::LOCALHOST)
        && !matches!(bind.ip(),IpAddr::V6(ip) if ip==Ipv6Addr::LOCALHOST)
    {
        return None;
    }
    let unit_id = decimal(unit).filter(|v| matches!(*v, 1..=247 | 255))?;
    let table_size = decimal(size).filter(|v| (1..=4096).contains(v))?;
    Some(Config {
        bind,
        unit_id,
        table_size,
        allow_writes,
    })
}
fn bit_table(table: Table) -> bool {
    matches!(table, Table::Coils | Table::DiscreteInputs)
}
fn local_value(table: Table, text: &str) -> Option<Value> {
    if bit_table(table) {
        match text.trim() {
            "0" => Some(Value::Bit(false)),
            "1" => Some(Value::Bit(true)),
            _ => None,
        }
    } else {
        unsigned_word(text.trim()).map(Value::Register)
    }
}
fn table_name(table: Table, lang: Language) -> &'static str {
    let (zh, en) = match table {
        Table::Coils => ("线圈", "Coils"),
        Table::DiscreteInputs => ("离散输入", "Discrete inputs"),
        Table::HoldingRegisters => ("保持寄存器", "Holding registers"),
        Table::InputRegisters => ("输入寄存器", "Input registers"),
    };
    wf(lang, zh, en)
}
#[derive(Clone, Copy)]
enum Notice {
    Config,
    Start,
    Stop,
    NetworkWrites,
    Value,
    Set,
    Load,
}
impl Notice {
    fn label(self, lang: Language) -> &'static str {
        let (zh, en) = match self {
            Self::Config => (
                "仅支持 127.0.0.1 或 [::1]；站号 1–247/255，表大小 1–4096。",
                "Use 127.0.0.1 or [::1]; unit 1–247/255 and table size 1–4096.",
            ),
            Self::Start => (
                "启动失败，请检查绑定端口。",
                "Start failed; check the bind port.",
            ),
            Self::Stop => ("停止失败", "Stop failed"),
            Self::NetworkWrites => (
                "设置客户端写入权限失败",
                "Cannot change client write permission",
            ),
            Self::Value => ("地址或值无效", "Invalid address or value"),
            Self::Set => ("设置本地模拟值失败", "Cannot set local simulated value"),
            Self::Load => ("读取模拟表失败", "Cannot load simulator table"),
        };
        wf(lang, zh, en)
    }
}

pub(super) struct Editor {
    bind: Entity<InputState>,
    unit: Entity<InputState>,
    size: Entity<InputState>,
    allow_writes: bool,
    table: Table,
    page: u16,
    address: Entity<InputState>,
    value: Entity<InputState>,
}
impl Editor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let mut input = |v| cx.new(|cx| InputState::new(w, cx).default_value(v));
        Self {
            bind: input("127.0.0.1:0"),
            unit: input("1"),
            size: input("256"),
            allow_writes: false,
            table: Table::HoldingRegisters,
            page: 0,
            address: input("0"),
            value: input("0"),
        }
    }
    fn config(&self, cx: &Context<JanusApp>) -> Option<Config> {
        parse_config(
            &self.bind.read(cx).value(),
            &self.unit.read(cx).value(),
            &self.size.read(cx).value(),
            self.allow_writes,
        )
    }
}
fn current(app: &JanusApp, w: &Window, revision: u64) -> bool {
    context_current(app, w, revision, true) && app.protocol_panel.modbus.tool == ToolMode::Simulator
}
fn mark(app: &mut JanusApp, window: &Window, cx: &mut Context<JanusApp>, notice: Option<Notice>) {
    let e = &mut app.protocol_panel.modbus;
    e.invalidate();
    if let Some(notice) = notice {
        app.enqueue_notice(
            crate::operation_notice::Notice::new(
                crate::operation_notice::NoticeKind::Error,
                wf(app.language, "Modbus 模拟器", "Modbus simulator"),
                notice.label(app.language),
            )
            .scope(crate::operation_notice::NoticeScope::Window(
                window.window_handle(),
            )),
        );
    }
    cx.notify();
}

pub(super) fn start(
    app: &mut JanusApp,
    window: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
) {
    if !current(app, window, revision) || app.service.modbus_simulator_status().is_some() {
        return;
    }
    let config = app.protocol_panel.modbus.simulator.config(cx);
    let notice = match config {
        None => Some(Notice::Config),
        Some(config) => app
            .service
            .modbus_simulator_start(config)
            .err()
            .map(|_| Notice::Start),
    };
    app.protocol_panel.modbus.simulator.page = 0;
    mark(app, window, cx, notice);
}
pub(super) fn stop(
    app: &mut JanusApp,
    window: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    generation: u64,
) {
    if current(app, window, revision) && app.service.modbus_simulator_status().is_some() {
        let notice = app
            .service
            .modbus_simulator_stop_for(generation)
            .err()
            .map(|_| Notice::Stop);
        mark(app, window, cx, notice);
    }
}
pub(super) fn render(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let lang = app.language;
    let w = |zh, en| wf(lang, zh, en);
    let editor = &app.protocol_panel.modbus;
    let e = &editor.simulator;
    let revision = editor.revision;
    let status = app.service.modbus_simulator_status();
    let running = status.as_ref().is_some_and(|s| s.stats.running);
    let mut card = panel(t)
        .gap(px(space::MD))
        .child(heading(w(
            "Modbus TCP 本机模拟器",
            "Local Modbus TCP simulator",
        )))
        .child(hint(
            w(
                "仅本机回环；无真实设备或桥接。默认禁止客户端写入。",
                "Loopback only; no real device or bridge. Client writes are disabled by default.",
            ),
            t,
        ));
    let endpoint = w("绑定地址（端口 0 自动）", "Bind endpoint (port 0 = auto)");
    let unit = w("站号", "Unit ID");
    let size = w("每表大小", "Entries per table");
    if status.is_none() {
        card = card
            .child(field(
                endpoint,
                regular_input(&e.bind).aria_label(endpoint),
                t,
            ))
            .child(
                row()
                    .flex_wrap()
                    .child(field(unit, regular_input(&e.unit).aria_label(unit), t))
                    .child(field(size, regular_input(&e.size).aria_label(size), t)),
            );
        let toggle =
            regular_button(Button::new("modbus-simulator-allow-writes")).label(if e.allow_writes {
                w("客户端写入：已允许", "Client writes: allowed")
            } else {
                w("客户端写入：禁止", "Client writes: disabled")
            });
        let toggle = if e.allow_writes {
            toggle.primary()
        } else {
            toggle.neutral_outline()
        };
        card = card.child(
            row()
                .flex_wrap()
                .child(
                    toggle.on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        if current(app, window, revision)
                            && app.service.modbus_simulator_status().is_none()
                        {
                            let e = &mut app.protocol_panel.modbus.simulator;
                            e.allow_writes = !e.allow_writes;
                            mark(app, window, cx, None);
                        }
                    })),
                )
                .child(
                    regular_button(Button::new("modbus-simulator-start"))
                        .primary()
                        .label(w("启动", "Start"))
                        .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                            start(app, window, cx, revision);
                        })),
                ),
        );
    } else if let Some(s) = status.as_ref() {
        let generation = s.generation;
        card = card
            .child(
                plain(format!(
                    "{} · {}",
                    s.endpoint,
                    if running {
                        w("运行中", "Running")
                    } else {
                        w("已停止", "Stopped")
                    }
                ))
                .text_color(rgb(if running { t.ok } else { t.warn })),
            )
            .child(hint(
                format!(
                    "{} {} · {} {} · {}",
                    unit,
                    s.config.unit_id,
                    size,
                    s.config.table_size,
                    if s.config.allow_writes {
                        w("客户端写入：允许", "Client writes allowed")
                    } else {
                        w("客户端写入：禁止", "Client writes disabled")
                    }
                ),
                t,
            ))
            .child(
                regular_button(Button::new("modbus-simulator-stop"))
                    .neutral_outline()
                    .label(w("停止", "Stop"))
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        stop(app, window, cx, revision, generation);
                    })),
            );
        if s.owned {
            let bound = s.endpoint;
            let allow = s.config.allow_writes;
            card = card
                .child(hint(
                    w(
                        "由 AI 或 Lua 管理；网络写入仅可由本机用户开启。",
                        "Managed by AI or Lua; only the local operator may enable network writes.",
                    ),
                    t,
                ))
                .child(
                    regular_button(Button::new("modbus-simulator-owned-write-toggle"))
                        .neutral_outline()
                        .label(if allow {
                            w("禁止客户端写入", "Disable client writes")
                        } else {
                            w(
                                "允许客户端写入模拟数据",
                                "Allow client writes to simulated data",
                            )
                        })
                        .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                            if current(app, window, revision)
                                && window.is_window_active()
                                && app.service.modbus_simulator_status().is_some_and(|s| {
                                    s.owned
                                        && s.generation == generation
                                        && s.endpoint == bound
                                        && s.config.allow_writes == allow
                                })
                            {
                                let notice = app
                                    .service
                                    .modbus_simulator_set_network_writes_for(generation, !allow)
                                    .err()
                                    .map(|_| Notice::NetworkWrites);
                                mark(app, window, cx, notice);
                            }
                        })),
                );
        }
        let stats = &s.stats;
        card = card
            .child(
                row()
                    .flex_wrap()
                    .child(hint(
                        format!(
                            "{} {}",
                            w("活动连接", "Active clients"),
                            stats.active_clients
                        ),
                        t,
                    ))
                    .child(hint(
                        format!(
                            "{} {} / {} {}",
                            w("已接收连接", "Accepted"),
                            stats.accepted_clients,
                            w("拒绝连接", "Rejected"),
                            stats.rejected_clients
                        ),
                        t,
                    )),
            )
            .child(
                row()
                    .flex_wrap()
                    .child(hint(
                        format!("{} {}", w("请求", "Requests"), stats.requests),
                        t,
                    ))
                    .child(hint(
                        format!("{} {}", w("异常", "Exceptions"), stats.exceptions),
                        t,
                    ))
                    .child(hint(
                        format!("{} {}", w("客户端写入", "Client writes"), stats.writes),
                        t,
                    )),
            );
    }
    let mut root = stack().gap(px(space::MD)).child(card);
    if let Some(s) = status.as_ref().filter(|s| s.stats.running) {
        let config = s.config.clone();
        let bound = s.endpoint;
        let generation = s.generation;
        let table = e.table;
        let selected = select(
            "modbus-simulator-table",
            w("表", "Table"),
            w("表", "Table"),
            Some(table),
            [
                Table::Coils,
                Table::DiscreteInputs,
                Table::HoldingRegisters,
                Table::InputRegisters,
            ]
            .into_iter()
            .map(|x| (x, table_name(x, lang).into()))
            .collect(),
            move |app, table, window, cx| {
                if current(app, window, revision)
                    && app
                        .service
                        .modbus_simulator_status()
                        .is_some_and(|s| s.stats.running)
                {
                    let e = &mut app.protocol_panel.modbus.simulator;
                    e.table = table;
                    e.page = 0;
                    mark(app, window, cx, None);
                }
            },
            cx,
        );
        let addr = w("零基地址", "Zero-based address");
        let value = w("本地模拟值", "Local simulated value");
        let mut panel=panel(t).child(heading(w("模拟数据表","Simulator data tables"))).child(selected).child(hint(w("本地编辑独立于客户端写入权限；只修改模拟器数据。","Local editing is independent of client write permission; changes simulator data only."),t));
        let page = e.page.min(config.table_size.saturating_sub(1) / PAGE_SIZE);
        let start = page * PAGE_SIZE;
        let count = (config.table_size - start).min(PAGE_SIZE);
        let data = app.service.modbus_simulator_page(table, start, count);
        match data {
            Ok(data) => {
                let mut rows = stack().gap_0().child(
                    row()
                        .px(px(space::SM))
                        .py(px(space::XS))
                        .bg(crate::theme::glass::fill(
                            t,
                            t.surface_hover,
                            crate::theme::glass::Layer::Preview,
                        ))
                        .child(div().flex_1().child(addr))
                        .child(div().flex_1().child(w("值", "Value")))
                        .children((!bit_table(table)).then(|| div().flex_1().child("HEX"))),
                );
                for (i, v) in data.iter().enumerate() {
                    let address = usize::from(start) + i;
                    let (value, hex) = match v {
                        Value::Bit(v) => (u8::from(*v).to_string(), None),
                        Value::Register(v) => (v.to_string(), Some(format!("0x{v:04X}"))),
                    };
                    rows = rows.child(
                        row()
                            .px(px(space::SM))
                            .py(px(space::XS))
                            .border_b_1()
                            .border_color(rgb(t.line))
                            .child(div().flex_1().child(address.to_string()))
                            .child(div().flex_1().child(value))
                            .children(hex.map(|v| div().flex_1().child(v))),
                    );
                }
                panel = panel.child(rows);
            }
            Err(_) => {
                panel = panel.child(plain(Notice::Load.label(lang)).text_color(rgb(t.danger)))
            }
        }
        let mut nav = row().flex_wrap().child(hint(
            format!("{}–{} / {}", start, start + count - 1, config.table_size),
            t,
        ));
        for (id, label, next, off) in [
            (
                "modbus-sim-prev",
                w("上一页", "Previous"),
                page.saturating_sub(1),
                start == 0,
            ),
            (
                "modbus-sim-next",
                w("下一页", "Next"),
                page + 1,
                start + count >= config.table_size,
            ),
        ] {
            nav = nav.child(
                regular_button(Button::new(id))
                    .label(label)
                    .disabled(off)
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        if current(app, window, revision)
                            && app
                                .service
                                .modbus_simulator_status()
                                .is_some_and(|s| s.stats.running && s.endpoint == bound)
                        {
                            app.protocol_panel.modbus.simulator.page = next;
                            mark(app, window, cx, None);
                        }
                    })),
            );
        }
        panel = panel
            .child(nav)
            .child(
                row()
                    .flex_wrap()
                    .child(field(addr, regular_input(&e.address).aria_label(addr), t))
                    .child(field(value, regular_input(&e.value).aria_label(value), t)),
            )
            .child(hint(
                if bit_table(table) {
                    w("输入 0 或 1。", "Enter 0 or 1.")
                } else {
                    w("输入 0–65535 或 0xHEX。", "Enter 0–65535 or 0xHEX.")
                },
                t,
            ))
            .child(
                regular_button(Button::new("modbus-sim-set-local"))
                    .primary()
                    .label(w("设置本地值", "Set local value"))
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        if !current(app, window, revision)
                            || app.protocol_panel.modbus.simulator.table != table
                            || !app.service.modbus_simulator_status().is_some_and(|s| {
                                s.stats.running
                                    && s.generation == generation
                                    && s.endpoint == bound
                                    && s.config == config
                            })
                        {
                            return;
                        }
                        let e = &app.protocol_panel.modbus.simulator;
                        let address = decimal::<u16>(&e.address.read(cx).value())
                            .filter(|n| *n < config.table_size);
                        let value = local_value(table, &e.value.read(cx).value());
                        let notice = match (address, value) {
                            (Some(a), Some(v)) => app
                                .service
                                .modbus_simulator_set_local_for(generation, table, a, v)
                                .err()
                                .map(|_| Notice::Set),
                            _ => Some(Notice::Value),
                        };
                        if notice.is_none() {
                            app.protocol_panel.modbus.simulator.page = address.unwrap() / PAGE_SIZE;
                        }
                        mark(app, window, cx, notice);
                    })),
            );
        root = root.child(panel);
    }
    root
}
