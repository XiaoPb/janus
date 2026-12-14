//! 终端页：多行收发日志、文本/HEX 发送与滚动控制。
//!
//! 页面本身是不持有状态的自由函数，所有数据都来自两条路径：
//!
//! - **后端事件**：`drain_events` 把 `AppEvent::TextLine` 转换成
//!   [`TerminalLine`] 追加进 `JanusApp::terminal_log`（每设备保留最近
//!   [`TERMINAL_CAPACITY`] 行），淘汰逻辑由 [`TerminalLineBuffer`] 负责。
//! - **页面控件**：发送框（`InputState`）、历史、文本/HEX、自动滚动等
//!   状态都由 `JanusApp` 持有，页面只读取并把回调交给 `cx.listener`。
//!
//! 这个文件只提供「数据结构 + 格式化工具 + 渲染」三件事：`main.rs` 负责
//! 创建 `InputState`、订阅 `InputEvent` 和真正调用 `service.send`。

use std::collections::VecDeque;

use gpui_kit::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled,
    base::StyledExt,
    base::input::{InputEvent, InputState},
    component::button::{Button, ButtonVariant, ButtonVariants},
    component::input::Input,
    component::label::Label,
    div, px, rgb,
};
use janus_services::{DeviceId, Direction};
use rust_i18n::t;

use super::PageContext;
use crate::ui::{BadgeTone, Tokens, badge, divider, empty_state, toolbar};

/// 每个设备终端日志保留的最大行数。
pub const TERMINAL_CAPACITY: usize = 2000;
/// 发送历史保留的条数。
pub const TERMINAL_HISTORY_LIMIT: usize = 10;
/// 日志区域的固定高度，滚动条在这个高度内工作。
const LOG_HEIGHT: f32 = 380.;
/// 日志面板一帧最多渲染的行数。
pub const TERMINAL_RENDER_LIMIT: usize = TERMINAL_CAPACITY;
/// 单行保留的最大字节数，超出部分截断。
const MAX_LINE_BYTES: usize = 4_000;

/// 终端一行日志的方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalDirection {
    /// 设备发来的数据。
    Rx,
    /// 本机发出的数据。
    Tx,
}

impl TerminalDirection {
    /// 后端事件里的方向到日志方向的映射。
    pub fn from_direction(direction: Direction) -> Self {
        match direction {
            Direction::Rx => Self::Rx,
            Direction::Tx => Self::Tx,
        }
    }

    /// RX / TX 的短标签，日志行与计数都用它。
    pub fn tag(self) -> &'static str {
        match self {
            Self::Rx => "RX",
            Self::Tx => "TX",
        }
    }

    pub fn is_rx(self) -> bool {
        self == Self::Rx
    }
}

/// 终端日志中的一行。
///
/// `seq` 是设备内单调递增的序号（从 1 开始，清空后不重置）；`timestamp_ms`
/// 是本行写入时的相对时间（毫秒），显示成 `mm:ss.mmm`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLine {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub direction: TerminalDirection,
    pub text: String,
}

impl TerminalLine {
    /// 构造一行，`seq` 由调用方（[`TerminalLineBuffer`]）分配。
    pub fn new(
        seq: u64,
        timestamp_ms: u64,
        direction: TerminalDirection,
        text: impl Into<String>,
    ) -> Self {
        Self {
            seq,
            timestamp_ms,
            direction,
            text: text.into(),
        }
    }

    /// `mm:ss.mmm` 格式的时间戳。
    pub fn timestamp(&self) -> String {
        format_timestamp_ms(self.timestamp_ms)
    }

    /// 文本的字节数（按 UTF-8 计），方便核对长度。
    pub fn byte_len(&self) -> usize {
        self.text.len()
    }
}

/// 把毫秒时间戳格式化成 `mm:ss.mmm`。
///
/// 超过 99 分钟后分钟位继续累加（`123:04.005`），不截断也不回绕。
pub fn format_timestamp_ms(timestamp_ms: u64) -> String {
    let millis = timestamp_ms % 1_000;
    let total_seconds = timestamp_ms / 1_000;
    let seconds = total_seconds % 60;
    let minutes = total_seconds / 60;
    format!("{minutes:02}:{seconds:02}.{millis:03}")
}

/// 一个设备的终端缓冲：定长 FIFO，越界的旧行被淘汰。
#[derive(Debug, Default)]
pub struct TerminalLineBuffer {
    lines: VecDeque<TerminalLine>,
    next_seq: u64,
    dropped: u64,
    rx_bytes: u64,
    tx_bytes: u64,
}

impl TerminalLineBuffer {
    pub fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            next_seq: 1,
            dropped: 0,
            rx_bytes: 0,
            tx_bytes: 0,
        }
    }

    /// 追加一行；超过 [`TERMINAL_CAPACITY`] 时淘汰最旧的行并累计折叠计数。
    ///
    /// 返回这一行的序号。
    pub fn push(
        &mut self,
        timestamp_ms: u64,
        direction: TerminalDirection,
        text: impl Into<String>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        let mut line = TerminalLine::new(seq, timestamp_ms, direction, text);
        // 单行过长会撑爆布局，超出部分直接截断。
        if line.text.len() > MAX_LINE_BYTES {
            truncate_to_char_boundary(&mut line.text, MAX_LINE_BYTES);
        }
        match direction {
            TerminalDirection::Rx => self.rx_bytes += line.byte_len() as u64,
            TerminalDirection::Tx => self.tx_bytes += line.byte_len() as u64,
        }
        self.lines.push_back(line);
        while self.lines.len() > TERMINAL_CAPACITY {
            self.lines.pop_front();
            self.dropped += 1;
        }
        seq
    }

    /// 清空日志与字节计数；序号继续递增，避免旧行和新行撞号。
    pub fn clear(&mut self) {
        self.lines.clear();
        self.rx_bytes = 0;
        self.tx_bytes = 0;
    }

    pub fn lines(&self) -> &VecDeque<TerminalLine> {
        &self.lines
    }

    /// 缓冲里的行数（最多 [`TERMINAL_CAPACITY`]）。
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 因超出容量被淘汰的行数，用于「+N 行已折叠」提示。
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn rx_bytes(&self) -> u64 {
        self.rx_bytes
    }

    pub fn tx_bytes(&self) -> u64 {
        self.tx_bytes
    }

    /// 最近 `limit` 行，最新的在最后。
    pub fn tail(&self, limit: usize) -> Vec<&TerminalLine> {
        let skip = self.lines.len().saturating_sub(limit);
        self.lines.iter().skip(skip).collect()
    }
}

/// 按字节上限截断，落点对齐到字符边界。
fn truncate_to_char_boundary(text: &mut String, limit: usize) {
    if text.len() <= limit {
        return;
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

/// 发送格式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalSendFormat {
    /// 按 UTF-8 文本发送，末尾追加换行。
    #[default]
    Text,
    /// 按十六进制字节发送，非法字符给出提示。
    Hex,
}

impl TerminalSendFormat {
    pub fn toggle(self) -> Self {
        match self {
            Self::Text => Self::Hex,
            Self::Hex => Self::Text,
        }
    }

    pub fn is_hex(self) -> bool {
        self == Self::Hex
    }

    /// 格式的显示名（走 i18n）。
    pub fn label(self, locale: &str) -> String {
        match self {
            Self::Text => t!("terminal_format_text", locale = locale).to_string(),
            Self::Hex => t!("terminal_format_hex", locale = locale).to_string(),
        }
    }
}

/// 文本/HEX 输入解析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalPayload {
    /// 可以发送的字节。
    Ready(Vec<u8>),
    /// 空输入，不发也不报错。
    Empty,
    /// HEX 输入里有非法字符或奇数个半字节。
    InvalidHex(TerminalHexError),
}

/// HEX 校验失败的原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalHexError {
    /// 含有不是 `0-9a-fA-F`、空格或分隔符的字符。
    IllegalChar(char),
    /// 半字节数为奇数（例如 `A` 或 `ABC`）。
    OddDigits(usize),
}

impl TerminalHexError {
    /// 面向用户的提示文案。
    pub fn message(&self, locale: &str) -> String {
        match self {
            Self::IllegalChar(ch) => t!(
                "terminal_hex_invalid_char",
                locale = locale,
                ch = ch.to_string()
            )
            .to_string(),
            Self::OddDigits(count) => {
                t!("terminal_hex_odd_digits", locale = locale, count = *count).to_string()
            }
        }
    }
}

/// 按发送格式把输入框文本解析成字节。
///
/// 文本格式原样返回 UTF-8 并追加换行（与 `JanusApp::send_line` 行为一致）；
/// HEX 格式接受 `0-9a-fA-F`，分隔符 ` ` / `\t` / `,` / `-` / `:` / `_` 忽略，
/// 其余字符报错。
pub fn parse_payload(input: &str, format: TerminalSendFormat) -> TerminalPayload {
    match format {
        TerminalSendFormat::Text => {
            if input.is_empty() {
                TerminalPayload::Empty
            } else if input.ends_with('\n') {
                TerminalPayload::Ready(input.as_bytes().to_vec())
            } else {
                let mut bytes = input.as_bytes().to_vec();
                bytes.push(b'\n');
                TerminalPayload::Ready(bytes)
            }
        }
        TerminalSendFormat::Hex => {
            let mut nibbles: Vec<u8> = Vec::with_capacity(input.len());
            for ch in input.chars() {
                match ch {
                    ' ' | '\t' | '\r' | '\n' | ',' | '-' | ':' | '_' => continue,
                    '0'..='9' => nibbles.push(ch as u8 - b'0'),
                    'a'..='f' => nibbles.push(ch as u8 - b'a' + 10),
                    'A'..='F' => nibbles.push(ch as u8 - b'A' + 10),
                    other => {
                        return TerminalPayload::InvalidHex(TerminalHexError::IllegalChar(other));
                    }
                }
            }
            if nibbles.is_empty() {
                return TerminalPayload::Empty;
            }
            if !nibbles.len().is_multiple_of(2) {
                return TerminalPayload::InvalidHex(TerminalHexError::OddDigits(nibbles.len()));
            }
            let bytes = nibbles
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| (pair[0] << 4) | pair[1])
                .collect();
            TerminalPayload::Ready(bytes)
        }
    }
}

/// 把字节渲染成一行可打印预览：控制字符与不可见字节折叠成占位符。
pub fn printable_preview(bytes: &[u8], limit: usize) -> String {
    let mut out = String::new();
    for &byte in bytes.iter().take(limit) {
        match byte {
            b'\n' => out.push('⏎'),
            b'\r' => out.push('␍'),
            b'\t' => out.push('→'),
            0x20..=0x7e => out.push(byte as char),
            _ => out.push('·'),
        }
    }
    if bytes.len() > limit {
        out.push('…');
    }
    out
}

/// 发送历史（最近 [`TERMINAL_HISTORY_LIMIT`] 条，最新的在最后）。
#[derive(Debug, Default)]
pub struct TerminalHistory {
    entries: VecDeque<String>,
}

impl TerminalHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一条发送内容；与上一条相同时不重复记录。
    pub fn record(&mut self, entry: impl Into<String>) {
        let entry = entry.into();
        if entry.is_empty() || self.entries.back() == Some(&entry) {
            return;
        }
        self.entries.push_back(entry);
        while self.entries.len() > TERMINAL_HISTORY_LIMIT {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &String> {
        self.entries.iter()
    }

    /// 执行一次「上」/「下」键导航，返回应该写回输入框的文本。
    ///
    /// `cursor` 为 `None` 表示当前不在历史里（在编辑草稿）；第一次按「上」
    /// 回到最新一条，再按继续往前。按「下」越过最新一条会回到 `draft`。
    pub fn navigate(
        &self,
        cursor: Option<usize>,
        dir: HistoryStep,
        draft: &str,
    ) -> (Option<usize>, String) {
        if self.entries.is_empty() {
            return (None, draft.to_owned());
        }
        let last = self.entries.len() - 1;
        match dir {
            HistoryStep::Older => {
                let next = match cursor {
                    None => last,
                    Some(0) => 0,
                    Some(index) => index.saturating_sub(1).min(last),
                };
                (Some(next), self.entries[next].clone())
            }
            HistoryStep::Newer => match cursor {
                None => (None, draft.to_owned()),
                Some(index) if index >= last => (None, draft.to_owned()),
                Some(index) => (Some(index + 1), self.entries[index + 1].clone()),
            },
        }
    }
}

/// 历史导航方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryStep {
    /// 上键：更旧的一条。
    Older,
    /// 下键：更新的一条。
    Newer,
}

/// 页面渲染需要、但 `PageContext` 里没有的终端状态。
///
/// `main.rs` 在渲染前构造一个 `TerminalPageData`，页面只读不写；所有修改都
/// 通过 `cx.listener` 回到 `JanusApp` 的方法。
#[derive(Default)]
pub struct TerminalPageData<'a> {
    /// Wire bytes (RX, TX), including framing; independent of clearing visible text.
    pub wire: Option<(u64, u64)>,
    pub log: Option<&'a TerminalLineBuffer>,
    pub input: Option<&'a Entity<InputState>>,
    pub format: TerminalSendFormat,
    pub auto_scroll: bool,
    pub history: Option<&'a TerminalHistory>,
    pub input_error: Option<&'a str>,
    pub scroll: Option<&'a ScrollHandle>,
}

/// 渲染终端页。
pub fn render(
    context: &PageContext<'_>,
    terminal: &TerminalPageData<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let tokens = context.tokens;
    let device_id = context.active.device_id;

    if !context.active.connected {
        let mut page = div().flex().flex_col().gap_3().child(empty_state(
            &tokens,
            t!("terminal_empty_title", locale = locale).to_string(),
            t!("terminal_empty_description", locale = locale).to_string(),
            Some(
                Button::new("terminal-goto-connect")
                    .with_variant(ButtonVariant::Primary)
                    .label(t!("connect_device", locale = locale).to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.goto(super::Route::Connect);
                        cx.notify();
                    })),
            ),
        ));
        if let Some(error) = context.last_error {
            page = page.child(
                div()
                    .text_sm()
                    .text_color(rgb(tokens.danger))
                    .child(Label::new(error.to_owned())),
            );
        }
        return page.into_any_element();
    }

    let default_log = TerminalLineBuffer::new();
    let log = terminal.log.unwrap_or(&default_log);

    let mut page = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(toolbar_row(terminal, log, device_id, &tokens, locale, cx))
        .child(log_panel(terminal, log, &tokens, locale, cx))
        .child(send_panel(
            terminal,
            device_id,
            context.active.connected,
            &tokens,
            locale,
            cx,
        ));

    if let Some(error) = context.last_error {
        page = page.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.danger))
                .child(Label::new(error.to_owned())),
        );
    }
    page.into_any_element()
}

/// 工具栏：清空、自动滚动开关、RX/TX 字节计数与行数。
fn counter_labels(
    wire: Option<(u64, u64)>,
    log: &TerminalLineBuffer,
    locale: &str,
) -> (String, String) {
    match wire {
        Some((rx, tx)) => (format!("{rx} B"), format!("{tx} B")),
        None => (
            format_bytes(log.rx_bytes(), locale),
            format_bytes(log.tx_bytes(), locale),
        ),
    }
}

fn toolbar_row(
    terminal: &TerminalPageData<'_>,
    log: &TerminalLineBuffer,
    device_id: DeviceId,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let (rx, tx) = counter_labels(terminal.wire, log, locale);
    let auto_scroll = terminal.auto_scroll;
    let items: Vec<AnyElement> = vec![
        Button::new("terminal-clear")
            .label(t!("clear_terminal", locale = locale).to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.clear_terminal_log(device_id);
                cx.notify();
            }))
            .into_any_element(),
        Button::new("terminal-auto-scroll")
            .label(if auto_scroll {
                t!("terminal_auto_scroll_on", locale = locale).to_string()
            } else {
                t!("terminal_auto_scroll_off", locale = locale).to_string()
            })
            .tooltip(t!("terminal_auto_scroll_hint", locale = locale).to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_terminal_auto_scroll();
                cx.notify();
            }))
            .into_any_element(),
        badge(
            tokens,
            BadgeTone::Neutral,
            t!("terminal_rx_count", locale = locale, count = rx).to_string(),
        )
        .into_any_element(),
        badge(
            tokens,
            BadgeTone::Neutral,
            t!("terminal_tx_count", locale = locale, count = tx).to_string(),
        )
        .into_any_element(),
        badge(
            tokens,
            BadgeTone::Neutral,
            t!(
                "terminal_line_count",
                locale = locale,
                count = log.lines().len()
            )
            .to_string(),
        )
        .into_any_element(),
    ];
    toolbar(items).into_any_element()
}

/// 日志面板：可滚动列表 + 折叠提示 + 滚动到底部按钮。
fn log_panel(
    terminal: &TerminalPageData<'_>,
    log: &TerminalLineBuffer,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let mut body = div()
        .id("terminal-log")
        .flex()
        .flex_col()
        .h(px(LOG_HEIGHT))
        .w_full()
        .overflow_y_scroll()
        .rounded_md()
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.background))
        .text_size(px(12.))
        .font_family("Consolas");
    if let Some(scroll) = terminal.scroll {
        body = body.track_scroll(scroll);
    }

    if log.is_empty() {
        body = body.child(
            div()
                .p_4()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("terminal_waiting_lines", locale = locale).to_string(),
                )),
        );
    } else {
        if log.dropped() > 0 {
            body = body.child(folded_row(log.dropped(), tokens, locale));
        }
        for line in log.tail(TERMINAL_RENDER_LIMIT) {
            body = body.child(line_row(line, tokens));
        }
    }

    let auto_scroll = terminal.auto_scroll;
    let first_seq = log.lines().front().map(|line| line.seq);
    let last_seq = log.lines().back().map(|line| line.seq);
    let range_hint = match (first_seq, last_seq) {
        (Some(first), Some(last)) => t!(
            "terminal_line_range",
            locale = locale,
            first = first,
            last = last,
            total = log.len()
        )
        .to_string(),
        _ => String::new(),
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(body)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(tokens.ink_muted))
                        .child(Label::new(range_hint)),
                )
                .child(
                    Button::new("terminal-scroll-bottom")
                        .label(t!("terminal_scroll_bottom", locale = locale).to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.scroll_terminal_to_bottom();
                            if !auto_scroll {
                                // 手动跳到底部等于重新开启跟随。
                                this.set_terminal_auto_scroll(true);
                            }
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

fn folded_row(dropped: u64, tokens: &Tokens, locale: &str) -> AnyElement {
    div()
        .px_2()
        .py_1()
        .text_color(rgb(tokens.ink_muted))
        .child(Label::new(
            t!("terminal_folded", locale = locale, count = dropped).to_string(),
        ))
        .into_any_element()
}

fn line_row(line: &TerminalLine, tokens: &Tokens) -> AnyElement {
    let color = line_color(line.direction, tokens);
    // RX 行保持原文；TX 行额外给出不可见字节的预览，方便核对十六进制发送。
    let text = if line.direction.is_rx() {
        line.text.clone()
    } else {
        let preview = printable_preview(line.text.as_bytes(), 48);
        if preview == line.text {
            line.text.clone()
        } else {
            format!("{}  ⟦{preview}⟧", line.text)
        }
    };
    div()
        .id(("live-uart-line", line.seq))
        .flex()
        .items_start()
        .gap_2()
        .px_2()
        .child(
            div()
                .w(px(56.))
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(format!("{:>5}", line.seq))),
        )
        .child(
            div()
                .w(px(72.))
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(line.timestamp())),
        )
        .child(
            div()
                .w(px(22.))
                .font_bold()
                .text_color(rgb(color))
                .child(Label::new(line.direction.tag())),
        )
        .child(
            div()
                .flex_1()
                .text_color(rgb(color))
                .child(Label::new(text)),
        )
        .into_any_element()
}

/// RX / TX 行颜色：RX 用强调色，TX 用成功色。
pub fn line_color(direction: TerminalDirection, tokens: &Tokens) -> u32 {
    match direction {
        TerminalDirection::Rx => tokens.accent,
        TerminalDirection::Tx => tokens.ok,
    }
}

/// 发送区：格式切换 + 输入框 + 发送按钮 + 提示行。
fn send_panel(
    terminal: &TerminalPageData<'_>,
    device_id: DeviceId,
    connected: bool,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let format = terminal.format;
    let mut controls = div().flex().items_center().gap_2().child(
        Button::new("terminal-toggle-format")
            .label(format.label(locale))
            .tooltip(t!("terminal_toggle_format_hint", locale = locale).to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_terminal_format();
                cx.notify();
            })),
    );

    if let Some(input) = terminal.input {
        // HEX 模式下提示可以带分隔符，文本模式下提示回车发送。
        let placeholder = if format.is_hex() {
            t!("terminal_input_placeholder_hex", locale = locale).to_string()
        } else {
            t!("terminal_input_placeholder", locale = locale).to_string()
        };
        controls = controls.child(
            div()
                .flex_1()
                .child(Input::new(input).cleanable(true).aria_label(placeholder)),
        );
    }

    controls = controls.child(
        Button::new("terminal-send")
            .with_variant(ButtonVariant::Primary)
            .label(t!("terminal_send", locale = locale).to_string())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.submit_terminal_input(device_id, window, cx);
                cx.notify();
            })),
    );

    let mut panel = div().flex().flex_col().gap_2().child(controls);
    if let Some(error) = terminal.input_error {
        panel = panel.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.danger))
                .child(Label::new(error.to_owned())),
        );
    }

    let history_hint = terminal.history.map_or_else(String::new, |history| {
        if history.is_empty() {
            t!("terminal_history_empty", locale = locale).to_string()
        } else {
            t!(
                "terminal_history_count",
                locale = locale,
                count = history.len()
            )
            .to_string()
        }
    });

    // 最近一条发送内容，方便确认历史里存的是什么。
    let last_sent = terminal
        .history
        .and_then(|history| history.iter().next_back().cloned());

    panel = panel.child(divider(tokens)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(tokens.ink_muted))
                    .child(Label::new(
                        t!(
                            "terminal_send_hint",
                            locale = locale,
                            format = format.label(locale)
                        )
                        .to_string(),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(tokens.ink_muted))
                    .child(Label::new(history_hint)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if connected { tokens.ok } else { tokens.danger }))
                    .child(Label::new(if connected {
                        t!("terminal_ready", locale = locale).to_string()
                    } else {
                        t!("terminal_not_connected", locale = locale).to_string()
                    })),
            ),
    );

    if let Some(last) = last_sent {
        panel = panel.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("terminal_history_last", locale = locale, line = last).to_string(),
                )),
        );
    }

    panel.into_any_element()
}

/// 字节数的可读格式（B / KB / MB）。
pub fn format_bytes(bytes: u64, locale: &str) -> String {
    let _ = locale;
    const KB: u64 = 1_024;
    const MB: u64 = 1_024 * KB;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// 只有不带 Shift 的 Enter 才算提交，避免输入法/多行粘贴误触发。
pub fn is_submit_enter(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PressEnter { shift: false, .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_use_mm_ss_millis() {
        assert_eq!(format_timestamp_ms(0), "00:00.000");
        assert_eq!(format_timestamp_ms(1), "00:00.001");
        assert_eq!(format_timestamp_ms(61_234), "01:01.234");
        assert_eq!(format_timestamp_ms(7_380_005), "123:00.005");
    }

    #[test]
    fn live_wire_counts_include_delimiters_and_survive_log_clear() {
        let mut log = TerminalLineBuffer::new();
        for line in ["temp=12.34", "temp=23.45", "temp=123"] {
            log.push(0, TerminalDirection::Rx, line);
        }
        let counts = Some((31, 2048));
        assert_eq!(counter_labels(None, &log, "en").0, "28 B");
        assert_eq!(
            counter_labels(counts, &log, "en"),
            ("31 B".into(), "2048 B".into())
        );
        log.clear();
        assert_eq!(counter_labels(counts, &log, "zh-CN").0, "31 B");
    }

    #[test]
    fn buffer_evicts_oldest_lines_past_capacity() {
        let mut buffer = TerminalLineBuffer::new();
        for index in 0..(TERMINAL_CAPACITY + 5) {
            buffer.push(index as u64, TerminalDirection::Rx, format!("line {index}"));
        }

        assert_eq!(buffer.len(), TERMINAL_CAPACITY);
        assert_eq!(buffer.dropped(), 5);
        assert_eq!(buffer.lines().front().map(|line| line.seq), Some(6));
        assert_eq!(
            buffer.lines().back().map(|line| line.seq),
            Some(TERMINAL_CAPACITY as u64 + 5)
        );
    }

    #[test]
    fn buffer_tracks_per_direction_bytes_and_clear_keeps_counter() {
        let mut buffer = TerminalLineBuffer::new();
        buffer.push(0, TerminalDirection::Rx, "abc");
        buffer.push(1, TerminalDirection::Tx, "de");

        assert_eq!(buffer.rx_bytes(), 3);
        assert_eq!(buffer.tx_bytes(), 2);

        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.rx_bytes(), 0);
        assert_eq!(buffer.tx_bytes(), 0);

        assert_eq!(buffer.push(2, TerminalDirection::Rx, "x"), 3);
    }

    #[test]
    fn tail_returns_the_most_recent_lines() {
        let mut buffer = TerminalLineBuffer::new();
        for index in 0..5 {
            buffer.push(index, TerminalDirection::Rx, index.to_string());
        }

        let tail: Vec<_> = buffer.tail(2).into_iter().map(|line| line.seq).collect();
        assert_eq!(tail, vec![4, 5]);
        assert_eq!(buffer.tail(99).len(), 5);
    }

    #[test]
    fn overlong_lines_are_truncated_on_a_char_boundary() {
        let mut buffer = TerminalLineBuffer::new();
        buffer.push(0, TerminalDirection::Rx, "中".repeat(MAX_LINE_BYTES));

        let line = buffer.lines().front().expect("line pushed");
        assert!(line.text.len() <= MAX_LINE_BYTES);
        assert!(line.text.is_char_boundary(line.text.len()));
    }

    #[test]
    fn text_payload_appends_a_single_newline() {
        assert_eq!(
            parse_payload("hello", TerminalSendFormat::Text),
            TerminalPayload::Ready(b"hello\n".to_vec())
        );
        assert_eq!(
            parse_payload("hello\n", TerminalSendFormat::Text),
            TerminalPayload::Ready(b"hello\n".to_vec())
        );
        assert_eq!(
            parse_payload("", TerminalSendFormat::Text),
            TerminalPayload::Empty
        );
    }

    #[test]
    fn hex_payload_accepts_separators_and_rejects_bad_input() {
        assert_eq!(
            parse_payload("01 ff, 0A-7E", TerminalSendFormat::Hex),
            TerminalPayload::Ready(vec![0x01, 0xff, 0x0a, 0x7e])
        );
        assert_eq!(
            parse_payload("  ", TerminalSendFormat::Hex),
            TerminalPayload::Empty
        );
        assert_eq!(
            parse_payload("01 zz", TerminalSendFormat::Hex),
            TerminalPayload::InvalidHex(TerminalHexError::IllegalChar('z'))
        );
        assert_eq!(
            parse_payload("ABC", TerminalSendFormat::Hex),
            TerminalPayload::InvalidHex(TerminalHexError::OddDigits(3))
        );
    }

    #[test]
    fn hex_errors_render_a_message() {
        assert!(
            TerminalHexError::IllegalChar('z')
                .message("en")
                .contains('z')
        );
        assert!(
            TerminalHexError::OddDigits(3)
                .message("zh-CN")
                .contains('3')
        );
    }

    #[test]
    fn history_keeps_the_last_ten_entries_without_repeats() {
        let mut history = TerminalHistory::new();
        for index in 0..12 {
            history.record(format!("cmd {index}"));
        }
        history.record("cmd 11");

        assert_eq!(history.len(), TERMINAL_HISTORY_LIMIT);
        assert_eq!(history.iter().next(), Some(&"cmd 2".to_owned()));
        assert_eq!(history.iter().next_back(), Some(&"cmd 11".to_owned()));
    }

    #[test]
    fn history_navigation_walks_older_then_back_to_draft() {
        let mut history = TerminalHistory::new();
        history.record("one");
        history.record("two");

        let (cursor, text) = history.navigate(None, HistoryStep::Older, "draft");
        assert_eq!((cursor, text.as_str()), (Some(1), "two"));

        let (cursor, text) = history.navigate(cursor, HistoryStep::Older, "draft");
        assert_eq!((cursor, text.as_str()), (Some(0), "one"));

        let (cursor, text) = history.navigate(cursor, HistoryStep::Older, "draft");
        assert_eq!((cursor, text.as_str()), (Some(0), "one"));

        let (cursor, text) = history.navigate(cursor, HistoryStep::Newer, "draft");
        assert_eq!((cursor, text.as_str()), (Some(1), "two"));

        let (cursor, text) = history.navigate(cursor, HistoryStep::Newer, "draft");
        assert_eq!((cursor, text.as_str()), (None, "draft"));
    }

    #[test]
    fn history_navigation_on_empty_history_returns_the_draft() {
        let history = TerminalHistory::new();
        assert_eq!(
            history.navigate(None, HistoryStep::Older, "draft"),
            (None, "draft".to_owned())
        );
    }

    #[test]
    fn direction_maps_and_labels() {
        assert_eq!(
            TerminalDirection::from_direction(Direction::Rx),
            TerminalDirection::Rx
        );
        assert_eq!(
            TerminalDirection::from_direction(Direction::Tx),
            TerminalDirection::Tx
        );
        assert_eq!(TerminalDirection::Rx.tag(), "RX");
        assert_eq!(TerminalDirection::Tx.tag(), "TX");
        assert!(TerminalDirection::Rx.is_rx());
    }

    #[test]
    fn rx_and_tx_colors_differ_per_theme() {
        for tokens in [Tokens::LIGHT, Tokens::DARK] {
            let rx = line_color(TerminalDirection::Rx, &tokens);
            let tx = line_color(TerminalDirection::Tx, &tokens);
            assert_ne!(rx, tx);
            assert_eq!(rx, tokens.accent);
            assert_eq!(tx, tokens.ok);
        }
    }

    #[test]
    fn preview_folds_control_characters() {
        assert_eq!(printable_preview(b"ab\n", 8), "ab⏎");
        assert_eq!(printable_preview(b"abcdef", 3), "abc…");
        assert_eq!(printable_preview(&[0x00, 0x41], 8), "·A");
    }

    #[test]
    fn byte_format_switches_units() {
        assert_eq!(format_bytes(0, "en"), "0 B");
        assert_eq!(format_bytes(999, "en"), "999 B");
        assert_eq!(format_bytes(1_536, "en"), "1.5 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024, "en"), "3.0 MB");
    }

    #[test]
    fn only_plain_enter_submits() {
        assert!(is_submit_enter(&InputEvent::PressEnter {
            secondary: false,
            shift: false
        }));
        assert!(!is_submit_enter(&InputEvent::PressEnter {
            secondary: false,
            shift: true
        }));
        assert!(!is_submit_enter(&InputEvent::Change));
    }

    #[test]
    fn format_toggle_round_trips() {
        assert_eq!(TerminalSendFormat::Text.toggle(), TerminalSendFormat::Hex);
        assert_eq!(TerminalSendFormat::Hex.toggle(), TerminalSendFormat::Text);
        assert!(TerminalSendFormat::Hex.is_hex());
        assert!(!TerminalSendFormat::default().is_hex());
    }
}
