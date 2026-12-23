//! Local single-read Modbus tool. The service owns claims, framing and I/O.
use super::parity::{heading, hint, panel, row, stack};
use super::*;
use crate::Route;
use crate::pages::choice::select;
use gpui_kit::AnyWindowHandle;
use janus_services::{
    ModbusMode as Mode, ModbusPhase as Phase, ModbusReadFunction as Function,
    ModbusReadRequest as Request, ModbusReply as Reply, ModbusStatus as Status,
    ModbusTarget as Target, SessionKey,
};

const PAGE_ROWS: usize = 100;
// Two equal-width form fields on normal windows, wrap at this named minimum.
const FIELD_MIN_WIDTH: f32 = 148.;
const TIMEOUT_MAX: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    Unit,
    Address,
    Quantity,
    Timeout,
    Request,
    Service,
    WaitGap,
    FreshConnection,
    Pending,
    Reconnect,
    RawRequired,
    Unavailable,
}

#[test]
fn modbus_draft_uses_decimal_zero_based_address_and_protocol_limits() {
    let (request, timeout) =
        parse_fields(Mode::Rtu, Function::HoldingRegisters, "1", "0", "1", "1000").unwrap();
    assert_eq!(request.address, 0);
    assert_eq!(request.quantity, 1);
    assert_eq!(timeout, 1000);
    assert!(parse_fields(Mode::Rtu, Function::HoldingRegisters, "0", "0", "1", "1000").is_err());
    assert!(
        parse_fields(
            Mode::Rtu,
            Function::HoldingRegisters,
            "248",
            "0",
            "1",
            "1000"
        )
        .is_err()
    );
    assert_eq!(
        parse_fields(Mode::Tcp, Function::Coils, "1", "65535", "2", "1000"),
        Err(Notice::Request)
    );
    assert!(parse_fields(Mode::Tcp, Function::Coils, "1", "0", "2000", "1000").is_ok());
    assert!(parse_fields(Mode::Tcp, Function::Coils, "1", "0", "2001", "1000").is_err());
    assert!(parse_fields(Mode::Tcp, Function::InputRegisters, "1", "0", "125", "1000").is_ok());
    assert!(parse_fields(Mode::Tcp, Function::InputRegisters, "1", "0", "126", "1000").is_err());
    for value in ["0x10", "+1", "-1", "1.5", ""] {
        assert!(
            parse_fields(
                Mode::Tcp,
                Function::HoldingRegisters,
                "1",
                value,
                "1",
                "1000"
            )
            .is_err()
        );
    }
    assert!(parse_fields(Mode::Tcp, Function::HoldingRegisters, "1", "0", "1", "0").is_err());
    assert!(
        parse_fields(
            Mode::Tcp,
            Function::HoldingRegisters,
            "1",
            "0",
            "1",
            "60001"
        )
        .is_err()
    );
}

#[test]
fn modbus_results_are_unsigned_exact_rows_and_paginate_without_loss() {
    let request = Request {
        unit: 1,
        function: Function::HoldingRegisters,
        address: 65534,
        quantity: 2,
    };
    assert_eq!(
        result_row(&request, &Reply::Registers(vec![0x8000, 0xffff]), 0),
        Some((65534, "32768".into(), "8000".into()))
    );
    assert_eq!(
        result_row(&request, &Reply::Registers(vec![0x8000, 0xffff]), 1),
        Some((65535, "65535".into(), "FFFF".into()))
    );
    assert_eq!(
        result_row(&request, &Reply::Bits(vec![false, true]), 0),
        Some((65534, "0".into(), "".into()))
    );
    assert_eq!(
        result_row(&request, &Reply::Bits(vec![false, true]), 1),
        Some((65535, "1".into(), "".into()))
    );
    assert_eq!(result_row(&request, &Reply::Exception(2), 0), None);
    assert_eq!(page_bounds(2000, 19), (1900, 2000));
    assert_eq!(page_bounds(105, 100), (100, 105));
    assert_eq!(page_bounds(0, 100), (0, 0));
    assert!(busy(Phase::Queued));
    assert!(busy(Phase::Transmitted));
    assert!(!busy(Phase::Matched));
}

fn decimal<T: std::str::FromStr>(input: &str) -> Option<T> {
    let input = input.trim();
    if input.is_empty() || input.len() > 10 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    input.parse().ok()
}
fn parse_fields(
    mode: Mode,
    function: Function,
    unit: &str,
    address: &str,
    quantity: &str,
    timeout: &str,
) -> Result<(Request, u64), Notice> {
    let request = Request {
        unit: decimal(unit).ok_or(Notice::Unit)?,
        function,
        address: decimal(address).ok_or(Notice::Address)?,
        quantity: decimal(quantity).ok_or(Notice::Quantity)?,
    };
    let timeout = decimal(timeout)
        .filter(|v| (1..=TIMEOUT_MAX).contains(v))
        .ok_or(Notice::Timeout)?;
    request.validate(mode).map_err(|_| Notice::Request)?;
    Ok((request, timeout))
}
fn reply_len(reply: &Reply) -> usize {
    match reply {
        Reply::Bits(v) => v.len(),
        Reply::Registers(v) => v.len(),
        Reply::Exception(_) => 0,
    }
}
fn result_row(request: &Request, reply: &Reply, index: usize) -> Option<(u16, String, String)> {
    let address = request.address.checked_add(u16::try_from(index).ok()?)?;
    match reply {
        Reply::Bits(v) => Some((address, u8::from(*v.get(index)?).to_string(), String::new())),
        Reply::Registers(v) => {
            let n = v.get(index)?;
            Some((address, n.to_string(), format!("{n:04X}")))
        }
        Reply::Exception(_) => None,
    }
}
fn page_bounds(count: usize, page: usize) -> (usize, usize) {
    let begin = page.min(count.saturating_sub(1) / PAGE_ROWS) * PAGE_ROWS;
    (begin, (begin + PAGE_ROWS).min(count))
}
fn busy(phase: Phase) -> bool {
    matches!(phase, Phase::Queued | Phase::Transmitted)
}
fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Rtu => "Modbus RTU",
        Mode::Tcp => "Modbus TCP",
    }
}
fn function_name(function: Function, lang: Language) -> &'static str {
    let (zh, en) = match function {
        Function::Coils => ("FC01 读线圈", "FC01 Read coils"),
        Function::DiscreteInputs => ("FC02 读离散输入", "FC02 Read discrete inputs"),
        Function::HoldingRegisters => ("FC03 读保持寄存器", "FC03 Read holding registers"),
        Function::InputRegisters => ("FC04 读输入寄存器", "FC04 Read input registers"),
    };
    wf(lang, zh, en)
}
fn phase_name(phase: Phase, lang: Language) -> &'static str {
    let (zh, en) = match phase {
        Phase::Queued => ("已排队", "Queued"),
        Phase::Transmitted => ("已发送，等待回复", "Transmitted; awaiting reply"),
        Phase::Matched => ("已匹配回复", "Matched reply"),
        Phase::Exception => ("设备异常回复", "Exception reply"),
        Phase::TimedOut => ("超时", "Timed out"),
        Phase::Failed => ("失败", "Failed"),
        Phase::Cancelled => ("已取消", "Cancelled"),
        Phase::ReconnectRequired => ("需要重连", "Reconnect required"),
    };
    wf(lang, zh, en)
}
impl Notice {
    fn from_error(error: janus_services::Error) -> Self {
        use janus_services::Error;
        let message = match &error {
            Error::Operation(message) | Error::InvalidConfiguration(message) => message.as_str(),
            Error::Disconnected(_) | Error::DeviceNotFound(_) => return Self::Unavailable,
            _ => return Self::Service,
        };
        match message {
            "Wait for Modbus RTU frame interval" => Self::WaitGap,
            "Modbus requires an idle connection; reconnect if it has already been used" => {
                Self::FreshConnection
            }
            "Modbus read is already pending" => Self::Pending,
            "Reconnect required"
            | "Modbus read pending or reconnect required"
            | "Modbus request identity lost; reconnect"
            | "Release the active Modbus mode or reconnect" => Self::Reconnect,
            "Switch to Raw before reading Modbus" => Self::RawRequired,
            "Modbus session is closed or stale"
            | "Modbus requires an open ordinary TCP client or 8-bit binary-transparent UART" => {
                Self::Unavailable
            }
            "Invalid Modbus timeout" | "Invalid Modbus timing" => Self::Timeout,
            _ => Self::Service,
        }
    }
    fn label(self, lang: Language) -> &'static str {
        let (zh, en) = match self {
            Self::Unit => (
                "站号必须是 0–255 的整数",
                "Unit ID must be an integer (0–255)",
            ),
            Self::Address => (
                "地址必须是 0–65535 的整数",
                "Address must be an integer (0–65535)",
            ),
            Self::Quantity => ("请输入整数数量", "Enter an integer quantity"),
            Self::Timeout => ("超时必须是 1–60000 ms", "Timeout must be 1–60000 ms"),
            Self::Request => (
                "站号、数量或地址范围无效",
                "Invalid unit, quantity or address range",
            ),
            Self::WaitGap => (
                "RTU 帧间隔未到，请稍后读取",
                "Wait for the RTU frame interval before reading",
            ),
            Self::FreshConnection => (
                "需要空闲的新连接；如已发送或有自动化，请停止后重连",
                "An idle, fresh connection is required; stop automation and reconnect if used",
            ),
            Self::Pending => ("已有读取请求正在处理", "A read is already pending"),
            Self::Reconnect => ("需要重新连接设备", "Reconnect the device"),
            Self::RawRequired => ("请先切换原始数据模式", "Switch to Raw before reading"),
            Self::Unavailable => (
                "设备不可用，请重新选择",
                "Device unavailable; select an open device",
            ),
            Self::Service => (
                "操作失败，请检查设备状态",
                "Operation failed; check device state",
            ),
        };
        wf(lang, zh, en)
    }
}

pub(super) struct Editor {
    pub(super) shown: bool,
    owner: AnyWindowHandle,
    revision: u64,
    target: Option<(SessionKey, Mode)>,
    function: Function,
    unit: Entity<InputState>,
    address: Entity<InputState>,
    quantity: Entity<InputState>,
    timeout: Entity<InputState>,
    notice: Option<Notice>,
    page: usize,
}
impl Editor {
    pub(super) fn new(w: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let owner = w.window_handle();
        let mut input = |value| cx.new(|cx| InputState::new(w, cx).default_value(value));
        Self {
            shown: false,
            owner,
            revision: 0,
            target: None,
            function: Function::HoldingRegisters,
            unit: input("1"),
            address: input("0"),
            quantity: input("1"),
            timeout: input("1000"),
            notice: None,
            page: 0,
        }
    }
    pub(super) fn retire(&mut self, id: u64) {
        if self.target.is_some_and(|(key, _)| key.session_id == id) {
            self.target = None;
            self.invalidate();
        }
    }
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.notice = None;
        self.page = 0;
    }
    fn parse(&self, mode: Mode, cx: &Context<JanusApp>) -> Result<(Request, u64), Notice> {
        parse_fields(
            mode,
            self.function,
            &self.unit.read(cx).value(),
            &self.address.read(cx).value(),
            &self.quantity.read(cx).value(),
            &self.timeout.read(cx).value(),
        )
    }
}

fn context_current(app: &JanusApp, w: &Window, revision: u64, shown: bool) -> bool {
    let e = &app.protocol_panel.modbus;
    !app.is_mock()
        && app.route == Route::Protocols
        && !app.in_session_window()
        && app.protocol_panel.is_live_library()
        && e.owner == w.window_handle()
        && e.revision == revision
        && e.shown == shown
}
fn selected_target(app: &JanusApp) -> Option<Target> {
    let (key, mode) = app.protocol_panel.modbus.target?;
    app.service
        .modbus_targets()
        .into_iter()
        .find(|t| t.key == key && t.mode == mode)
}
fn current_target(app: &JanusApp, key: SessionKey, mode: Mode) -> Option<Target> {
    selected_target(app).filter(|t| t.key == key && t.mode == mode)
}
fn blocked(status: Option<&Status>) -> bool {
    status.is_some_and(|s| {
        busy(s.phase) || s.phase == Phase::ReconnectRequired || s.reconnect_required
    })
}

fn set_view(
    app: &mut JanusApp,
    w: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    old: bool,
    shown: bool,
) {
    if context_current(app, w, revision, old) && shown != old {
        let e = &mut app.protocol_panel.modbus;
        e.shown = shown;
        e.invalidate();
        cx.notify();
    }
}
fn choose_target(
    app: &mut JanusApp,
    w: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    chosen: (SessionKey, Mode),
) {
    if !context_current(app, w, revision, true)
        || !app
            .service
            .modbus_targets()
            .iter()
            .any(|t| (t.key, t.mode) == chosen)
    {
        return;
    }
    let e = &mut app.protocol_panel.modbus;
    if e.target != Some(chosen) {
        e.target = Some(chosen);
        e.invalidate();
        cx.notify();
    }
}
fn switch_raw(
    app: &mut JanusApp,
    w: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    key: SessionKey,
    mode: Mode,
) {
    if !context_current(app, w, revision, true)
        || !current_target(app, key, mode).is_some_and(|t| !t.raw && !t.claimed)
        || blocked(app.service.modbus_status(key).as_ref())
    {
        return;
    }
    let result = app.service.modbus_use_raw(key);
    let e = &mut app.protocol_panel.modbus;
    e.invalidate();
    e.notice = result.err().map(Notice::from_error);
    cx.notify();
}
fn read_once(
    app: &mut JanusApp,
    w: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    key: SessionKey,
    mode: Mode,
) {
    if !context_current(app, w, revision, true)
        || !current_target(app, key, mode).is_some_and(|t| t.raw)
        || blocked(app.service.modbus_status(key).as_ref())
    {
        return;
    }
    let args = app.protocol_panel.modbus.parse(mode, cx);
    let result = args.and_then(|(request, timeout)| {
        app.service
            .modbus_read(key, request, timeout)
            .map(|_| ())
            .map_err(Notice::from_error)
    });
    let e = &mut app.protocol_panel.modbus;
    e.invalidate();
    e.notice = result.err();
    cx.notify();
}
fn release(
    app: &mut JanusApp,
    w: &Window,
    cx: &mut Context<JanusApp>,
    revision: u64,
    key: SessionKey,
    mode: Mode,
) {
    if !context_current(app, w, revision, true)
        || !current_target(app, key, mode).is_some_and(|t| t.claimed)
        || blocked(app.service.modbus_status(key).as_ref())
    {
        return;
    }
    let result = app.service.modbus_release(key);
    let e = &mut app.protocol_panel.modbus;
    e.invalidate();
    e.notice = result.err().map(Notice::from_error);
    cx.notify();
}

pub(super) fn switcher(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let e = &app.protocol_panel.modbus;
    let revision = e.revision;
    let old = e.shown;
    let lang = app.language;
    let mut bar = row().flex_wrap();
    for (id, label, show) in [
        (
            "protocol-mode-binding",
            wf(lang, "协议绑定", "Protocol binding"),
            false,
        ),
        ("protocol-mode-modbus", "Modbus RTU / TCP", true),
    ] {
        let b = regular_button(Button::new(id)).label(label);
        let b = if show == old { b.primary() } else { b.ghost() };
        bar = bar.child(
            b.on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                set_view(app, w, cx, revision, old, show);
            })),
        );
    }
    let claims = app
        .service
        .modbus_targets()
        .iter()
        .filter(|t| t.claimed)
        .count();
    if claims > 0 {
        bar = bar.child(hint(
            format!("{} {claims}", wf(lang, "已占用设备数", "Claimed devices:")),
            t,
        ));
    }
    bar
}

fn field(label: &'static str, control: impl gpui_kit::IntoElement, t: Tokens) -> Div {
    stack()
        .flex_1()
        .min_w(px(FIELD_MIN_WIDTH))
        .max_w_full()
        .child(hint(label, t))
        .child(control)
}
const FUNCTIONS: [Function; 4] = [
    Function::Coils,
    Function::DiscreteInputs,
    Function::HoldingRegisters,
    Function::InputRegisters,
];

pub(super) fn render(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let lang = app.language;
    let w = |zh, en| wf(lang, zh, en);
    let e = &app.protocol_panel.modbus;
    let revision = e.revision;
    let targets = app.service.modbus_targets();
    let active = e
        .target
        .and_then(|(key, mode)| targets.iter().find(|t| t.key == key && t.mode == mode));
    let current = active.map(|t| (t.key, t.mode));
    let target_label = w("设备", "Device");
    let target_choice = select(
        "modbus-target",
        target_label,
        w("选择已打开设备", "Select an open device"),
        current,
        targets
            .iter()
            .map(|t| {
                (
                    (t.key, t.mode),
                    format!(
                        "{} · {}{}",
                        t.label,
                        mode_name(t.mode),
                        if t.claimed {
                            w(" · 已占用", " · Claimed")
                        } else {
                            ""
                        }
                    ),
                )
            })
            .collect(),
        move |app, chosen, window, cx| {
            choose_target(app, window, cx, revision, chosen);
        },
        cx,
    );
    let function_label = w("功能码", "Function");
    let functions = select(
        "modbus-function",
        function_label,
        function_label,
        Some(e.function),
        FUNCTIONS
            .into_iter()
            .map(|f| (f, function_name(f, lang).to_owned()))
            .collect(),
        move |app, value, window, cx| {
            if context_current(app, window, revision, true) {
                let e = &mut app.protocol_panel.modbus;
                if e.function != value {
                    e.function = value;
                    e.invalidate();
                    cx.notify();
                }
            }
        },
        cx,
    );
    let unit = w("站号", "Unit ID");
    let address = w("起始地址（从 0 开始）", "Start address (zero-based)");
    let quantity = w("数量", "Quantity");
    let timeout = w("超时 (ms)", "Timeout (ms)");
    let mut card=panel(t).gap(px(space::MD)).child(heading(w("Modbus 单次读取","Modbus single read")))
        .child(target_choice)
        .child(row().flex_wrap().child(field(function_label,functions,t)).child(field(unit,regular_input(&e.unit).aria_label(unit),t)))
        .child(row().flex_wrap().child(field(address,regular_input(&e.address).aria_label(address),t)).child(field(quantity,regular_input(&e.quantity).aria_label(quantity),t)))
        .child(row().flex_wrap().child(field(timeout,regular_input(&e.timeout).aria_label(timeout),t)).child(field(w("传输方式","Transport"),plain(active.map(|d|mode_name(d.mode)).unwrap_or("—")),t)))
        .child(hint(w("仅支持 FC01–FC04，不写入或自动轮询。","FC01–FC04 only. No writes or automatic polling."),t))
        .child(hint(w("首次读取需要新连接。如已发送数据或修改串口参数，请先重新连接。","First read requires a fresh connection. Reconnect after previous sends or serial setting changes."),t));
    if targets.is_empty() {
        card = card.child(hint(
            w(
                "请先打开串口或 TCP 客户端。",
                "Open a serial port or TCP client first.",
            ),
            t,
        ));
    }
    if e.target.is_some() && active.is_none() {
        card = card.child(hint(
            w(
                "原设备已断开，请重新选择。",
                "Previous session is closed; select an open device.",
            ),
            t,
        ));
    }
    if let Some(notice) = e.notice {
        card = card.child(plain(notice.label(lang)).text_color(rgb(t.danger)));
    }
    let mut actions = row().flex_wrap();
    let status = active.and_then(|d| app.service.modbus_status(d.key));
    if let Some(d) = active {
        let key = d.key;
        let mode = d.mode;
        if !d.raw {
            card=card.child(hint(w("读取前需先解绑现有解析规则。","Switch to Raw explicitly before reading; this removes the current parser binding."),t));
            actions = actions.child(
                regular_button(Button::new("modbus-raw"))
                    .outline()
                    .label(w("切换原始数据", "Switch to Raw"))
                    .disabled(d.claimed || blocked(status.as_ref()))
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        switch_raw(app, window, cx, revision, key, mode);
                    })),
            );
        }
        actions = actions.child(
            regular_button(Button::new("modbus-read"))
                .primary()
                .label(w("读取", "Read"))
                .disabled(!d.raw || blocked(status.as_ref()))
                .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                    read_once(app, window, cx, revision, key, mode);
                })),
        );
        if d.claimed {
            card=card.child(hint(w("模式已占用当前连接。切换页面不会解除；释放后需重连才能再次占用。","Modbus claims this connection across page changes. Reconnect before claiming again after release."),t));
            actions = actions.child(
                regular_button(Button::new("modbus-release"))
                    .outline()
                    .label(w("释放", "Release"))
                    .disabled(blocked(status.as_ref()))
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        release(app, window, cx, revision, key, mode);
                    })),
            );
        }
    } else {
        actions = actions.child(
            regular_button(Button::new("modbus-read"))
                .primary()
                .label(w("读取", "Read"))
                .disabled(true),
        );
    }
    card = card.child(actions);
    let mut root = stack()
        .w_full()
        .gap(px(space::MD))
        .child(switcher(app, t, cx))
        .child(card);
    if let (Some(target), Some(status)) = (active, status.as_ref()) {
        root = root.child(result_panel(app, target, status, t, cx));
    }
    root
}

fn reply_error_hint(message: &str, lang: Language) -> Option<&'static str> {
    let (zh, en) = match message {
        "Invalid Modbus RTU CRC" => ("RTU CRC 校验失败", "RTU CRC check failed"),
        "Invalid Modbus frame length or byte count" => (
            "回复长度或字节数无效",
            "Invalid response length or byte count",
        ),
        "Invalid Modbus TCP header" => ("TCP 报文头无效", "Invalid Modbus TCP header"),
        "Unexpected Modbus transaction identifier" => (
            "意外的 Modbus 事务标识",
            "Unexpected Modbus transaction identifier",
        ),
        "Unexpected Modbus response unit" => (
            "回复站号与请求不一致",
            "Response unit does not match request",
        ),
        "Unexpected Modbus response function" => (
            "回复功能码与请求不一致",
            "Response function does not match request",
        ),
        "Nonzero Modbus bit-response padding" => {
            ("位读取回复填充位无效", "Invalid bit-response padding")
        }
        "Unexpected extra Modbus response data" | "Unexpected idle Modbus stream data" => {
            ("收到意外的额外数据", "Unexpected additional data received")
        }
        "Modbus RTU frame interval was not idle" => {
            ("RTU 帧间隔内收到数据", "RTU frame interval was not idle")
        }
        "Unexpected Modbus transmit acknowledgement"
        | "Modbus receive preceded its transmit acknowledgement" => {
            ("发送或回复顺序异常", "Unexpected transmit/reply order")
        }
        _ => return None,
    };
    Some(wf(lang, zh, en))
}
#[test]
fn known_modbus_error_details_are_localized_without_raw_diagnostics() {
    assert_eq!(
        Notice::from_error(janus_services::Error::Operation(
            "Wait for Modbus RTU frame interval".into()
        )),
        Notice::WaitGap
    );
    assert_eq!(
        Notice::from_error(janus_services::Error::Operation(
            "Modbus requires an idle connection; reconnect if it has already been used".into()
        )),
        Notice::FreshConnection
    );
    assert_eq!(
        reply_error_hint("Invalid Modbus RTU CRC", Language::English),
        Some("RTU CRC check failed")
    );
    assert_eq!(
        reply_error_hint("Unexpected Modbus response unit", Language::English),
        Some("Response unit does not match request")
    );
    assert_eq!(
        reply_error_hint("unknown private diagnostic", Language::English),
        None
    );
}

fn result_panel(
    app: &JanusApp,
    target: &Target,
    status: &Status,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let lang = app.language;
    let w = |zh, en| wf(lang, zh, en);
    let phase = status.phase;
    let color = match phase {
        Phase::Matched => t.ok,
        Phase::Exception | Phase::TimedOut | Phase::Failed | Phase::ReconnectRequired => t.danger,
        Phase::Cancelled => t.ink_muted,
        _ => t.warn,
    };
    let request = &status.request;
    let mut result = panel(t)
        .gap(px(space::SM))
        .child(heading(w("读取结果", "Read result")))
        .child(plain(phase_name(phase, lang)).text_color(rgb(color)))
        .child(hint(
            format!(
                "{} · {} {} · FC{:02} · {} {} · {} {} · {} ms{}",
                mode_name(status.mode),
                w("站号", "Unit"),
                request.unit,
                request.function.code(),
                w("地址", "Address"),
                request.address,
                w("数量", "Quantity"),
                request.quantity,
                status.elapsed_ms,
                status
                    .transaction_id
                    .map(|v| format!(" · TID {v}"))
                    .unwrap_or_default()
            ),
            t,
        ));
    if let Some(reason) = status
        .error
        .as_deref()
        .and_then(|message| reply_error_hint(message, lang))
    {
        result = result.child(plain(reason).text_color(rgb(t.danger)));
    }
    if phase == Phase::TimedOut && status.mode == Mode::Tcp {
        result = result.child(hint(
            w(
                "未收到匹配当前事务的回复；检查站号和事务标识",
                "No matching reply; check the unit and transaction ID",
            ),
            t,
        ));
    }
    if status.reconnect_required {
        result = result.child(
            plain(w(
                "连接状态不确定，请重新连接后再读取。",
                "Connection state is uncertain; reconnect before another read.",
            ))
            .text_color(rgb(t.danger)),
        );
    }
    let Some(reply) = &status.reply else {
        return result;
    };
    if let Reply::Exception(code) = reply {
        return result.child(
            plain(format!("{}: 0x{code:02X}", w("异常码", "Exception code")))
                .text_color(rgb(t.danger)),
        );
    }
    if phase != Phase::Matched {
        return result;
    }
    let count = reply_len(reply);
    let (start, end) = page_bounds(count, app.protocol_panel.modbus.page);
    let registers = matches!(reply, Reply::Registers(_));
    let mut table = stack().gap_0().child(
        row()
            .px(px(space::SM))
            .py(px(space::XS))
            .bg(crate::theme::glass::fill(
                t,
                t.surface_hover,
                crate::theme::glass::Layer::Preview,
            ))
            .child(div().flex_1().child(w("地址", "Address")))
            .child(div().flex_1().child(if registers {
                w("无符号十进制", "Unsigned decimal")
            } else {
                w("位", "Bit")
            }))
            .children(registers.then(|| div().flex_1().child("HEX"))),
    );
    for i in start..end {
        if let Some((address, value, hex)) = result_row(request, reply, i) {
            table = table.child(
                row()
                    .px(px(space::SM))
                    .py(px(space::XS))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .child(div().flex_1().child(address.to_string()))
                    .child(div().flex_1().child(value))
                    .children(registers.then(|| div().flex_1().child(format!("0x{hex}")))),
            );
        }
    }
    result = result.child(table);
    if count > PAGE_ROWS {
        let revision = app.protocol_panel.modbus.revision;
        let key = target.key;
        let mode = target.mode;
        let id = status.request_id;
        let page = start / PAGE_ROWS;
        let mut nav = row()
            .flex_wrap()
            .child(hint(format!("{}–{} / {count}", start + 1, end), t));
        for (bid, label, destination, off) in [
            (
                "modbus-prev",
                w("上一页", "Previous"),
                page.saturating_sub(1),
                start == 0,
            ),
            ("modbus-next", w("下一页", "Next"), page + 1, end >= count),
        ] {
            nav = nav.child(
                regular_button(Button::new(bid))
                    .label(label)
                    .disabled(off)
                    .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                        if context_current(app, window, revision, true)
                            && current_target(app, key, mode).is_some()
                            && app
                                .service
                                .modbus_status(key)
                                .is_some_and(|s| s.request_id == id && s.phase == Phase::Matched)
                        {
                            app.protocol_panel.modbus.page = destination;
                            cx.notify();
                        }
                    })),
            );
        }
        result = result.child(nav);
    }
    result
}

/// Offscreen GPUI production library rendering and its actual guarded callbacks
/// against two independent localhost TCP endpoints. No installed app or settings.
#[cfg(all(test, feature = "fixture-driver"))]
#[test]
fn modbus_live_library_reads_and_releases_real_tcp_peer() {
    std::thread::Builder::new()
        .name("modbus-gpui-fixture".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            gpui_kit::run_test(
                1,
                &[],
                0,
                &mut |dispatcher, _seed| {
                    let mut cx = gpui_kit::TestAppContext::build(
                        dispatcher.clone(),
                        Some("modbus_live_library_reads_and_releases_real_tcp_peer"),
                    );
                    let _entity_refcounts = cx.app.borrow().ref_counts_drop_handle();
                    modbus_workspace_fixture(&mut cx);
                    cx.run_until_parked();
                    cx.update(|cx| {
                        cx.background_executor().forbid_parking();
                        cx.quit();
                    });
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                    drop(dispatcher);
                },
                None,
            );
        })
        .expect("start Modbus workspace fixture")
        .join()
        .unwrap();
}
#[cfg(all(test, feature = "fixture-driver"))]
fn modbus_workspace_fixture(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{IntoElement, Render, VisualTestContext, size};
    use janus_services::{AppService, EventFilter, NetworkTarget, ServiceMode, ThemeMode};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    struct Probe {
        owner: Entity<JanusApp>,
        theme: ThemeMode,
        glass: bool,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Tokens::for_theme(self.theme);
            let glass = crate::theme::glass::Glass {
                enabled: self.glass,
                component_transparency: if self.glass { 65 } else { 0 },
                ..Default::default()
            };
            let view = glass.scope(t, 79, || {
                let fill = crate::theme::glass::fill(
                    t,
                    t.surface_hover,
                    crate::theme::glass::Layer::Preview,
                );
                assert_eq!(fill.a < 1.0, self.glass);
                self.owner
                    .update(cx, |app, cx| super::live::live_library(app, t, cx))
            });
            div().size_full().child(view)
        }
    }
    let a = TcpListener::bind("127.0.0.1:0").unwrap();
    let b = TcpListener::bind("127.0.0.1:0").unwrap();
    let ready_a = NetworkTarget::Tcp(a.local_addr().unwrap()).open().unwrap();
    let ready_b = NetworkTarget::Tcp(b.local_addr().unwrap()).open().unwrap();
    let (mut peer_a, _) = a.accept().unwrap();
    let (mut peer_b, _) = b.accept().unwrap();
    peer_a
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    peer_b.set_nonblocking(true).unwrap();
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, visual) = cx.add_window_view(|w, cx| {
        let owner = cx.new(|cx| {
            JanusApp::new(
                w,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        Probe {
            owner,
            theme: ThemeMode::Light,
            glass: false,
        }
    });
    let owner = visual.update(|_, cx| probe.read(cx).owner.clone());
    let (key, other) = visual.update(|w, cx| {
        owner.update(cx, |app, cx| {
            app.service = AppService::new();
            app.events = app.service.subscribe(EventFilter::all());
            app.goto(Route::Protocols);
            let key = app.service.attach_network(ready_a).unwrap();
            let other = app.service.attach_network(ready_b).unwrap();
            // Explicit parser binding only as a fixture precondition; operator must switch to Raw.
            let binding = app.service.stream_binding(key.session_id).unwrap();
            app.service
                .bind_protocol(binding, "plain-text", 1, None)
                .unwrap();
            let revision = app.protocol_panel.modbus.revision;
            set_view(app, w, cx, revision, false, true);
            let revision = app.protocol_panel.modbus.revision;
            choose_target(app, w, cx, revision, (key, Mode::Tcp));
            assert_eq!(app.protocol_panel.modbus.target, Some((key, Mode::Tcp)));
            assert!(!selected_target(app).unwrap().raw);
            (key, other)
        })
    });
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            assert!(!window.painted_quads().is_empty());
        })
    };
    draw(visual);
    visual.update(|w, cx| {
        owner.update(cx, |app, cx| {
            let revision = app.protocol_panel.modbus.revision;
            // Invalid stale epoch, other unselected session and non-Raw all fail without a TX.
            read_once(
                app,
                w,
                cx,
                revision,
                SessionKey {
                    epoch: key.epoch + 1,
                    ..key
                },
                Mode::Tcp,
            );
            read_once(app, w, cx, revision, other, Mode::Tcp);
            read_once(app, w, cx, revision, key, Mode::Tcp);
            assert!(app.service.modbus_status(key).is_none());
            assert!(!app.service.modbus_targets().iter().any(|t| t.claimed));
            switch_raw(app, w, cx, revision, key, Mode::Tcp);
            assert!(selected_target(app).unwrap().raw);
            let next = app.protocol_panel.modbus.revision;
            read_once(app, w, cx, revision, key, Mode::Tcp);
            assert!(app.service.modbus_status(key).is_none());
            read_once(app, w, cx, next, key, Mode::Tcp);
            assert_eq!(app.service.modbus_status(key).unwrap().phase, Phase::Queued);
            assert!(selected_target(app).unwrap().claimed);
            assert!(
                !app.service
                    .modbus_targets()
                    .iter()
                    .find(|t| t.key == other)
                    .unwrap()
                    .claimed
            );
            // A busy release never drops the claim.
            let busy_revision = app.protocol_panel.modbus.revision;
            release(app, w, cx, busy_revision, key, Mode::Tcp);
            assert!(selected_target(app).unwrap().claimed);
        })
    });
    let mut wire = [0; 12];
    peer_a.read_exact(&mut wire).unwrap();
    assert_eq!(wire, [0, 1, 0, 0, 0, 6, 1, 3, 0, 0, 0, 1]);
    let wait = |visual: &mut VisualTestContext, phase: Phase| {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let matched = visual.update(|_, cx| {
                owner.update(cx, |app, _| {
                    app.service.dispatch_ready();
                    app.drain_event_slice(Instant::now(), Instant::now());
                    app.service
                        .modbus_status(key)
                        .is_some_and(|status| status.phase == phase)
                })
            });
            if matched {
                break;
            }
            assert!(Instant::now() < until, "Modbus did not reach {phase:?}");
            std::thread::yield_now();
        }
    };
    wait(visual, Phase::Transmitted);
    peer_a
        .write_all(&[0, 1, 0, 0, 0, 5, 1, 3, 2, 0x80, 1])
        .unwrap();
    wait(visual, Phase::Matched);
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            let status = app.service.modbus_status(key).unwrap();
            assert_eq!(status.reply, Some(Reply::Registers(vec![32769])));
            assert_eq!(
                result_row(&status.request, status.reply.as_ref().unwrap(), 0),
                Some((0, "32769".into(), "8001".into()))
            );
        })
    });
    for language in [Language::English, Language::SimplifiedChinese] {
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            visual.update(|_, cx| {
                owner.update(cx, |app, cx| {
                    app.language = language;
                    cx.notify();
                });
                probe.update(cx, |p, cx| {
                    p.theme = theme;
                    cx.notify();
                });
            });
            for glass in [false, true] {
                visual.update(|_, cx| {
                    probe.update(cx, |p, cx| {
                        p.glass = glass;
                        cx.notify();
                    });
                });
                for (width, height) in [(600., 500.), (1200., 850.)] {
                    visual.simulate_resize(size(px(width), px(height)));
                    draw(visual);
                }
            }
        }
    }
    visual.update(|w, cx| {
        owner.update(cx, |app, cx| {
            let revision = app.protocol_panel.modbus.revision;
            set_view(app, w, cx, revision, true, false);
            assert!(
                app.service
                    .modbus_targets()
                    .iter()
                    .find(|t| t.key == key)
                    .unwrap()
                    .claimed
            );
            let returned_revision = app.protocol_panel.modbus.revision;
            set_view(app, w, cx, returned_revision, false, true);
            assert_eq!(
                app.service.modbus_status(key).unwrap().phase,
                Phase::Matched
            );
            let revision = app.protocol_panel.modbus.revision;
            release(app, w, cx, revision, other, Mode::Tcp);
            assert!(selected_target(app).unwrap().claimed);
            release(app, w, cx, revision, key, Mode::Tcp);
            assert!(!selected_target(app).unwrap().claimed);
            assert!(app.service.modbus_targets().iter().all(|t| !t.claimed));
            app.service.request_disconnect(key).unwrap();
            app.service.request_disconnect(other).unwrap();
        })
    });
    let mut extra = [0u8; 1];
    match peer_b.read(&mut extra) {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok(0) => {}
        other => panic!("unselected peer received data {other:?}"),
    }
}
