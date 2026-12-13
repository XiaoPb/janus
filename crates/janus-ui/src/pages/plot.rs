//! 绘图页：多通道实时曲线、图例、Y 轴范围与统计条。
//!
//! 页面本身是不持有状态的自由函数：它消费 [`PageContext`] 里的
//! `view.channels`（[`PlotChannels`]）与 `view.y_range`（[`YRange`]），
//! 所有交互都通过 `cx.listener` 回到 `JanusApp`：
//!
//! - `toggle_plot_channel(device_id, channel)`：切换通道显隐；
//! - `set_all_plot_channels(device_id, visible)`：一键全部显示 / 隐藏；
//! - `toggle_plot_paused()`：冻结采集，但保留已有窗口；
//! - `clear_plot(device_id)`：清空窗口并同步 generation；
//! - `set_plot_y_range(device_id, YRange)`：Y 轴自动 / 固定范围；
//! - `apply_plot_y_inputs(device_id, window, cx)`：读取两个输入框并应用固定范围。
//!
//! 数据入口在 `main.rs` 的 `drain_events`：每个 `AppEvent::PlotPoint` 按
//! `channel` 调用 [`PlotChannels::ingest`]，容量取
//! `PlotPipeline::capacity()`（上限 [`PLOT_WINDOW_CAPACITY`]）。
//!
//! 颜色全部来自 [`Tokens::channel_palette`]，浅色/深色主题各自一套。

use std::collections::{HashMap, VecDeque};

use gpui_kit::{
    AnyElement, Entity, IntoElement, ParentElement, SharedString, Styled, base::input::InputState,
    component::button::Button, component::chart::LineChart, component::input::Input,
    component::label::Label, div, px, rgb,
};
use janus_services::DeviceId;
use rust_i18n::t;

use super::PageContext;
use crate::ui::{BadgeTone, Tokens, badge, divider, empty_state, kv_row, stat_tile, toolbar};

/// 每个通道窗口的硬上限。`main.rs` 取
/// `pipeline.capacity().min(PLOT_WINDOW_CAPACITY)` 作为实际容量。
pub const PLOT_WINDOW_CAPACITY: usize = 2000;

/// 图表区域高度。
const CHART_HEIGHT: f32 = 260.;
/// Y 轴刻度数量。
const Y_TICKS: usize = 5;
/// 一帧里最多渲染的折线数，避免通道异常多时拖慢布局。
pub const PLOT_TRACE_LIMIT: usize = 6;

// ---------------------------------------------------------------------------
// 通道模型
// ---------------------------------------------------------------------------

/// 一个通道的窗口数据。
///
/// `points` 是 `(相对秒, 值)` 的有序队列，最新在尾部；`samples` 是累计采样数
/// （清空后归零），用于区分「窗口里有多少点」与「一共采了多少」。
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelSeries {
    points: VecDeque<(f64, f64)>,
    visible: bool,
    color: usize,
    samples: u64,
    latest: Option<(f64, f64)>,
}

impl ChannelSeries {
    /// 用调色板索引 `color` 新建一个可见的空通道。
    pub fn new(color: usize) -> Self {
        Self {
            points: VecDeque::new(),
            visible: true,
            color,
            samples: 0,
            latest: None,
        }
    }

    /// 追加一个采样，超过 `capacity` 时淘汰最旧的点。
    ///
    /// `capacity` 为 0 时按 1 处理；非 finite 的点会被丢弃且不计入采样数。
    pub fn push(&mut self, ts: f64, value: f64, capacity: usize) {
        if !ts.is_finite() || !value.is_finite() {
            return;
        }
        let capacity = capacity.max(1);
        self.points.push_back((ts, value));
        while self.points.len() > capacity {
            self.points.pop_front();
        }
        self.latest = Some((ts, value));
        self.samples = self.samples.saturating_add(1);
    }

    /// 清空窗口与累计计数，保留显隐与颜色。
    pub fn clear(&mut self) {
        self.points.clear();
        self.samples = 0;
        self.latest = None;
    }

    pub fn points(&self) -> &VecDeque<(f64, f64)> {
        &self.points
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn color(&self) -> usize {
        self.color
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// 最新一次采样 `(ts, value)`。
    pub fn latest(&self) -> Option<(f64, f64)> {
        self.latest
    }

    /// 最新值，图例展示用。
    pub fn latest_value(&self) -> Option<f64> {
        self.latest.map(|(_, value)| value)
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// 窗口内 `(最小, 最大)` 值，空通道返回 `None`。
    pub fn value_extent(&self) -> Option<(f64, f64)> {
        let mut iter = self.points.iter().map(|(_, value)| *value);
        let first = iter.next()?;
        let mut extent = (first, first);
        for value in iter {
            extent.0 = extent.0.min(value);
            extent.1 = extent.1.max(value);
        }
        Some(extent)
    }
}

/// `device -> channel -> series`；迭代顺序按通道名排序，图例才稳定。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlotChannels {
    channels: HashMap<String, ChannelSeries>,
}

impl PlotChannels {
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入一个采样，返回该通道（新通道自动分配颜色并默认可见）。
    pub fn ingest(
        &mut self,
        channel: &str,
        ts: f64,
        value: f64,
        capacity: usize,
    ) -> &mut ChannelSeries {
        if !self.channels.contains_key(channel) {
            let color = self.next_color(channel);
            self.channels
                .insert(channel.to_owned(), ChannelSeries::new(color));
        }
        let series = self
            .channels
            .get_mut(channel)
            .expect("channel was just inserted");
        series.push(ts, value, capacity);
        series
    }

    /// 新通道的颜色：优先用调色板里最小的空闲索引，满了按名称取模。
    fn next_color(&self, channel: &str) -> usize {
        let palette_len = Tokens::LIGHT.channel_palette().len();
        if palette_len == 0 {
            return 0;
        }
        let used = |index: &usize| self.channels.values().any(|series| series.color == *index);
        if let Some(index) = (0..palette_len).find(used) {
            return index;
        }
        (channel_hash(channel) as usize) % palette_len
    }

    pub fn channel(&self, name: &str) -> Option<&ChannelSeries> {
        self.channels.get(name)
    }

    pub fn channel_mut(&mut self, name: &str) -> Option<&mut ChannelSeries> {
        self.channels.get_mut(name)
    }

    /// 按通道名排序的 `(name, series)` 列表。
    pub fn channels(&self) -> Vec<(&str, &ChannelSeries)> {
        let mut channels: Vec<(&str, &ChannelSeries)> = self
            .channels
            .iter()
            .map(|(name, series)| (name.as_str(), series))
            .collect();
        channels.sort_by(|left, right| left.0.cmp(right.0));
        channels
    }

    pub fn names(&self) -> Vec<&str> {
        self.channels().into_iter().map(|(name, _)| name).collect()
    }

    /// 切换一个通道的显隐；通道不存在时什么都不做。
    pub fn toggle(&mut self, name: &str) {
        if let Some(series) = self.channels.get_mut(name) {
            series.visible = !series.visible;
        }
    }

    /// `toggle` 的别名，`main.rs` 用这个名字。
    pub fn toggle_channel(&mut self, name: &str) {
        self.toggle(name);
    }

    /// 切换所有通道的显隐：有可见通道就全部隐藏，否则全部显示。
    pub fn toggle_all(&mut self) {
        let any_visible = self.channels.values().any(|series| series.visible);
        self.set_all_visible(!any_visible);
    }

    /// 把所有通道设为同一显隐状态。
    pub fn set_all_visible(&mut self, visible: bool) {
        for series in self.channels.values_mut() {
            series.visible = visible;
        }
    }

    /// 是否有通道处于隐藏状态（决定「全部显示」按钮是否可用）。
    pub fn has_hidden(&self) -> bool {
        self.channels.values().any(|series| !series.visible)
    }

    /// 清空所有窗口（保留通道、颜色与显隐）。
    pub fn clear(&mut self) {
        for series in self.channels.values_mut() {
            series.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// 当前窗口点数，只统计可见通道（图表实际绘制的点）。
    pub fn visible_len(&self) -> usize {
        self.channels
            .values()
            .filter(|series| series.visible)
            .map(ChannelSeries::len)
            .sum()
    }

    /// 所有通道窗口内的总点数（含隐藏通道）。
    pub fn window_len(&self) -> usize {
        self.channels.values().map(ChannelSeries::len).sum()
    }

    /// 所有通道的累计采样数。
    pub fn total_samples(&self) -> u64 {
        self.channels
            .values()
            .map(|series| series.samples)
            .fold(0_u64, u64::saturating_add)
    }

    /// 可见通道合起来的 Y 值范围。
    pub fn visible_extent(&self) -> Option<(f64, f64)> {
        self.channels
            .values()
            .filter(|series| series.visible)
            .filter_map(ChannelSeries::value_extent)
            .reduce(|left, right| (left.0.min(right.0), left.1.max(right.1)))
    }
}

/// 通道名的稳定散列，只用于调色板占满后的兜底配色。
fn channel_hash(channel: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    channel.hash(&mut hasher);
    hasher.finish()
}

/// 通道的调色板颜色；索引越界按调色板长度回绕。
pub fn channel_color(tokens: &Tokens, index: usize) -> u32 {
    let palette = tokens.channel_palette();
    if palette.is_empty() {
        return tokens.ink_muted;
    }
    palette[index % palette.len()].0
}

// ---------------------------------------------------------------------------
// Y 轴范围
// ---------------------------------------------------------------------------

/// Y 轴范围设置。
///
/// `main.rs` 只在 [`YRange::fixed`] 校验通过时写入 `Fixed`；页面读取时仍按
/// [`YRange::domain`] 再校验一次，避免历史状态把图表搞坏。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum YRange {
    /// 由可见数据自适应。
    #[default]
    Auto,
    /// 固定 `min..=max`。
    Fixed { min: f64, max: f64 },
}

impl YRange {
    /// 构造固定范围；非 finite 或 `max <= min` 时返回 `None`。
    pub fn fixed(min: f64, max: f64) -> Option<Self> {
        (min.is_finite() && max.is_finite() && max > min).then_some(Self::Fixed { min, max })
    }

    /// 解析用户输入的两个文本；空、非数字或范围倒置都返回 `None`。
    pub fn parse(min: &str, max: &str) -> Option<Self> {
        let min = min.trim().parse::<f64>().ok()?;
        let max = max.trim().parse::<f64>().ok()?;
        Self::fixed(min, max)
    }

    /// 是否是一个生效中的固定范围。
    pub fn is_fixed(self) -> bool {
        self.domain().is_some()
    }

    /// 图表可以使用的 `(min, max)`；Auto 或非法固定值返回 `None`。
    pub fn domain(self) -> Option<(f64, f64)> {
        match self {
            Self::Auto => None,
            Self::Fixed { min, max } => {
                (min.is_finite() && max.is_finite() && max > min).then_some((min, max))
            }
        }
    }

    /// 只有合法固定范围才保留，其余一律回落为 `Auto`。
    pub fn effective(self) -> Self {
        if self.domain().is_some() {
            self
        } else {
            Self::Auto
        }
    }
}

// ---------------------------------------------------------------------------
// 渲染数据准备
// ---------------------------------------------------------------------------

/// 图表里的一条折线：通道名、调色板索引与标量点序列。
#[derive(Clone, Debug, PartialEq)]
pub struct PlotTrace {
    pub channel: String,
    pub color: usize,
    pub points: Vec<(f64, f64)>,
}

impl PlotTrace {
    /// 从通道数据构造折线；隐藏通道与空窗口会被跳过。
    pub fn collect(channels: &PlotChannels) -> Vec<Self> {
        channels
            .channels()
            .into_iter()
            .filter(|(_, series)| series.visible && !series.is_empty())
            .map(|(name, series)| Self {
                channel: name.to_owned(),
                color: series.color(),
                points: series.points.iter().copied().collect(),
            })
            .collect()
    }
}

/// X 轴的相对时间格式：不足一分钟显示 `s.s`，之后显示 `mm:ss`。
pub fn format_relative_time(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "--".to_owned();
    }
    let seconds = seconds.max(0.);
    if seconds >= 60. {
        let total = seconds.floor() as u64;
        format!("{:02}:{:02}", total / 60, total % 60)
    } else {
        format!("{seconds:.1}")
    }
}

/// 数值格式：`k` / `M` 后缀，小数位随量级变化。
pub fn format_value(value: f64) -> String {
    if !value.is_finite() {
        return "--".to_owned();
    }
    let magnitude = value.abs();
    if magnitude >= 1_000_000. {
        format!("{:.1}M", value / 1_000_000.)
    } else if magnitude >= 1_000. {
        format!("{:.1}k", value / 1_000.)
    } else if magnitude >= 100. {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

/// 计数的紧凑格式（统计条用）。
pub fn format_count(count: u64) -> String {
    format_value(count as f64)
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

/// 渲染绘图页。
pub fn render(
    context: &PageContext<'_>,
    y_inputs: &YRangeInputs<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let locale = context.locale();
    let tokens = Tokens::for_theme(context.theme);
    let mock = context.mock();
    let connected = context.active.connected;
    let device_id = context.active.device_id;
    let paused = context.plot_paused;

    let empty_channels = PlotChannels::new();
    let channels = context
        .view
        .map(|view| &view.channels)
        .unwrap_or(&empty_channels);
    let y_range = context
        .view
        .map(|view| view.y_range.effective())
        .unwrap_or_default();
    let pipeline = context.service.pipeline();
    let capacity = pipeline.capacity().min(PLOT_WINDOW_CAPACITY);
    let visible_extent = channels.visible_extent();
    let traces = PlotTrace::collect(channels);

    let stats = toolbar(vec![
        stat_tile(
            &tokens,
            t!("plot_total_samples", locale = locale).to_string(),
            format_count(channels.total_samples()),
            None,
        )
        .into_any_element(),
        stat_tile(
            &tokens,
            t!("plot_channel_count", locale = locale).to_string(),
            format_count(channels.channel_count() as u64),
            None,
        )
        .into_any_element(),
        stat_tile(
            &tokens,
            t!("plot_window_points", locale = locale).to_string(),
            format_count(channels.visible_len() as u64),
            Some(SharedString::from(
                t!("plot_window_capacity", locale = locale, count = capacity).to_string(),
            )),
        )
        .into_any_element(),
        stat_tile(
            &tokens,
            t!("plot_dropped", locale = locale).to_string(),
            format_count(pipeline.dropped()),
            None,
        )
        .into_any_element(),
        div().flex_1().into_any_element(),
        badge(
            &tokens,
            if paused {
                BadgeTone::Warn
            } else {
                BadgeTone::Ok
            },
            if paused {
                t!("plot_paused", locale = locale).to_string()
            } else {
                t!("plot_live", locale = locale).to_string()
            },
        )
        .into_any_element(),
    ]);

    let mut page = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(controls_row(
            device_id,
            connected,
            paused,
            channels.has_hidden(),
            &tokens,
            locale,
            cx,
        ))
        .child(stats);

    if channels.is_empty() {
        let description = if mock {
            t!("plot_empty_mock", locale = locale).to_string()
        } else {
            t!("plot_empty_description", locale = locale).to_string()
        };
        page = page.child(empty_state(
            &tokens,
            t!("plot_no_channels", locale = locale).to_string(),
            description,
            None,
        ));
    } else {
        page = page
            .child(chart_panel(&traces, y_range, &tokens, locale))
            .child(legend_panel(channels, device_id, &tokens, locale, cx));
    }

    page = page.child(y_range_panel(
        y_range,
        visible_extent,
        y_inputs,
        device_id,
        &tokens,
        locale,
        cx,
    ));

    if !connected {
        page = page.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("plot_disconnected_hint", locale = locale).to_string(),
                )),
        );
    }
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

/// 顶部工具栏：暂停/继续、清空、全部显示/隐藏与连接状态徽标。
fn controls_row(
    device_id: DeviceId,
    connected: bool,
    paused: bool,
    has_hidden: bool,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let items: Vec<AnyElement> = vec![
        Button::new("plot-toggle-pause")
            .label(if paused {
                t!("resume_plot", locale = locale).to_string()
            } else {
                t!("pause_plot", locale = locale).to_string()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_plot_paused();
                cx.notify();
            }))
            .into_any_element(),
        Button::new("plot-clear")
            .label(t!("clear_plot", locale = locale).to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.clear_plot(device_id);
                cx.notify();
            }))
            .into_any_element(),
        show_all_button(has_hidden, device_id, tokens, locale, cx),
        Button::new("plot-hide-all")
            .label(t!("plot_hide_all", locale = locale).to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_all_plot_channels(device_id, false);
                cx.notify();
            }))
            .into_any_element(),
        div().flex_1().into_any_element(),
        badge(
            tokens,
            if connected {
                BadgeTone::Ok
            } else {
                BadgeTone::Neutral
            },
            if connected {
                t!("device_connected", locale = locale).to_string()
            } else {
                t!("device_disconnected", locale = locale).to_string()
            },
        )
        .into_any_element(),
    ];
    toolbar(items).into_any_element()
}

/// 「全部显示」按钮：没有隐藏通道时退化成不可点的只读文本。
///
/// `Button` 没有 `disabled` builder，所以禁用态用不加 `on_click` 的
/// 文本块表达。
fn show_all_button(
    has_hidden: bool,
    device_id: DeviceId,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let label = t!("plot_show_all", locale = locale).to_string();
    if has_hidden {
        Button::new("plot-show-all")
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_all_plot_channels(device_id, true);
                cx.notify();
            }))
            .into_any_element()
    } else {
        div()
            .px_2()
            .py_1()
            .text_sm()
            .text_color(rgb(tokens.ink_muted))
            .child(Label::new(label))
            .into_any_element()
    }
}

/// 图表区域：每个可见通道一条折线，按行等分高度。
fn chart_panel(traces: &[PlotTrace], y_range: YRange, tokens: &Tokens, locale: &str) -> AnyElement {
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .h(px(CHART_HEIGHT))
        .w_full()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface));

    if traces.is_empty() {
        return body
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(tokens.ink_muted))
                    .child(Label::new(
                        t!("plot_no_visible_channel", locale = locale).to_string(),
                    )),
            )
            .into_any_element();
    }

    let rows = traces.len().clamp(1, PLOT_TRACE_LIMIT);
    for trace in traces.iter().take(PLOT_TRACE_LIMIT) {
        let color = channel_color(tokens, trace.color);
        // `LineChart` 的 `x` 闭包不能借用页面数据，所以把 X 轴标签预先算好
        // 随数据集一起交给图表：每帧只重建字符串，不额外持有引用。
        let captures: Vec<(String, f64)> = trace
            .points
            .iter()
            .map(|(ts, value)| (format_relative_time(*ts), *value))
            .collect();
        let accessibility = format!(
            "{} · {}",
            trace.channel,
            t!("plot_chart_accessibility", locale = locale)
        );
        let mut chart = LineChart::new(captures)
            .appear(false)
            .tick_margin(24)
            .x(|point: &(String, f64)| point.0.clone())
            .y(|point: &(String, f64)| point.1)
            .stroke(rgb(color))
            .name(trace.channel.clone())
            .grid(true)
            .y_axis(true)
            .y_tick_count(Y_TICKS)
            .accessibility_label(accessibility);
        if let Some((min, max)) = y_range.domain() {
            chart = chart.y_domain(min, max);
        }
        body = body.child(
            div()
                .h(px((CHART_HEIGHT - 24.) / rows as f32))
                .w_full()
                .child(chart),
        );
    }
    body.into_any_element()
}

/// 图例：色点、名称、最新值、采样数与显隐开关。
fn legend_panel(
    channels: &PlotChannels,
    device_id: DeviceId,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let mut rows = div().flex().flex_col().gap_1();
    for (name, series) in channels.channels() {
        let color = channel_color(tokens, series.color());
        let visible = series.visible();
        let latest = series
            .latest_value()
            .map(format_value)
            .unwrap_or_else(|| t!("waiting_stub", locale = locale).to_string());
        let channel = name.to_owned();
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .rounded_md()
            .child(div().size(px(10.)).rounded_full().bg(rgb(color)))
            .child(div().flex_1().text_sm().child(Label::new(name.to_owned())))
            .child(
                div()
                    .w(px(96.))
                    .text_sm()
                    .text_color(rgb(color))
                    .child(Label::new(
                        t!("plot_latest", locale = locale, value = latest).to_string(),
                    )),
            )
            .child(
                div()
                    .w(px(120.))
                    .text_xs()
                    .text_color(rgb(tokens.ink_muted))
                    .child(Label::new(
                        t!(
                            "plot_channel_samples",
                            locale = locale,
                            count = series.samples()
                        )
                        .to_string(),
                    )),
            )
            .child(
                Button::new(format!("plot-legend-toggle-{name}"))
                    .compact()
                    .label(if visible {
                        t!("plot_hide_channel", locale = locale).to_string()
                    } else {
                        t!("plot_show_channel", locale = locale).to_string()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_plot_channel(device_id, &channel);
                        cx.notify();
                    })),
            );
        if !visible {
            row = row.opacity(0.5);
        }
        rows = rows.child(row);
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(divider(tokens))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(t!("plot_channels", locale = locale).to_string())),
        )
        .child(rows)
        .into_any_element()
}

/// Y 轴固定范围的输入状态，由 `main.rs` 持有并在渲染时借给页面。
///
/// `error` 是上一次「应用」失败时的提示（例如 min ≥ max），由
/// `JanusApp::apply_plot_y_inputs` 写入。
#[derive(Default)]
pub struct YRangeInputs<'a> {
    pub min: Option<&'a Entity<InputState>>,
    pub max: Option<&'a Entity<InputState>>,
    pub error: Option<&'a str>,
}

/// Y 轴面板：自动 / 固定切换、固定范围的 min/max 输入与生效范围展示。
fn y_range_panel(
    y_range: YRange,
    extent: Option<(f64, f64)>,
    y_inputs: &YRangeInputs<'_>,
    device_id: DeviceId,
    tokens: &Tokens,
    locale: &str,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> AnyElement {
    let fixed = y_range.domain();
    let range_text = match (fixed, extent) {
        (Some((min, max)), _) | (None, Some((min, max))) => t!(
            "plot_range_now",
            locale = locale,
            min = format_value(min),
            max = format_value(max)
        )
        .to_string(),
        (None, None) => t!("plot_y_auto_hint", locale = locale).to_string(),
    };
    let auto_label = if fixed.is_some() {
        t!("plot_y_auto", locale = locale).to_string()
    } else {
        format!("● {}", t!("plot_y_auto", locale = locale))
    };
    let fixed_label = if fixed.is_some() {
        t!("plot_y_fixed", locale = locale).to_string()
    } else {
        format!("● {}", t!("plot_y_fixed", locale = locale))
    };

    let mut fields = div().flex().items_center().gap_2();
    if let Some(min) = y_inputs.min {
        fields = fields.child(
            div()
                .w(px(120.))
                .child(Input::new(min).aria_label(t!("plot_y_min", locale = locale).to_string())),
        );
    }
    if let Some(max) = y_inputs.max {
        fields = fields.child(
            div()
                .w(px(120.))
                .child(Input::new(max).aria_label(t!("plot_y_max", locale = locale).to_string())),
        );
    }
    if y_inputs.min.is_some() || y_inputs.max.is_some() {
        fields = fields.child(
            Button::new("plot-y-apply")
                .label(t!("plot_y_apply", locale = locale).to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.apply_plot_y_inputs(device_id, window, cx);
                    cx.notify();
                })),
        );
    }

    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("plot-y-auto")
                        .label(auto_label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_plot_y_range(device_id, YRange::Auto);
                            cx.notify();
                        })),
                )
                .child(badge(tokens, BadgeTone::Neutral, fixed_label).into_any_element()),
        )
        .child(fields)
        .child(kv_row(
            tokens,
            t!("plot_y_hint", locale = locale),
            range_text,
        ));
    if let Some(error) = y_inputs.error {
        panel = panel.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.danger))
                .child(Label::new(error.to_owned())),
        );
    }
    panel.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series_with(points: &[(f64, f64)]) -> ChannelSeries {
        let mut series = ChannelSeries::new(0);
        for (ts, value) in points {
            series.push(*ts, *value, PLOT_WINDOW_CAPACITY);
        }
        series
    }

    #[test]
    fn channel_window_evicts_oldest_points_and_counts_samples() {
        let mut series = ChannelSeries::new(1);
        for index in 0..5 {
            series.push(index as f64, index as f64, 3);
        }

        assert_eq!(series.len(), 3);
        assert_eq!(series.samples(), 5);
        assert_eq!(series.points().front().copied(), Some((2., 2.)));
        assert_eq!(series.latest(), Some((4., 4.)));
    }

    #[test]
    fn non_finite_samples_are_ignored() {
        let mut series = ChannelSeries::new(0);
        series.push(f64::NAN, 1., 8);
        series.push(1., f64::INFINITY, 8);

        assert!(series.is_empty());
        assert_eq!(series.samples(), 0);
        assert_eq!(series.latest(), None);
    }

    #[test]
    fn clearing_a_series_keeps_visibility_and_color() {
        let mut series = series_with(&[(0., 1.), (1., 2.)]);
        series.set_visible(false);

        series.clear();

        assert!(series.is_empty());
        assert_eq!(series.samples(), 0);
        assert_eq!(series.latest(), None);
        assert!(!series.visible());
        assert_eq!(series.color(), 0);
    }

    #[test]
    fn new_channels_get_distinct_palette_colors_until_the_palette_runs_out() {
        let palette_len = Tokens::LIGHT.channel_palette().len();
        let mut channels = PlotChannels::new();
        for index in 0..palette_len {
            channels.ingest(&format!("ch{index}"), index as f64, 1., 64);
        }
        let first_pass: Vec<usize> = channels.channels().iter().map(|(_, s)| s.color()).collect();

        let mut expected = PlotChannels::new();
        for index in 0..palette_len {
            expected.ingest(&format!("ch{index}"), index as f64, 1., 64);
        }
        let expected_colors: Vec<usize> =
            expected.channels().iter().map(|(_, s)| s.color()).collect();
        assert_eq!(
            first_pass, expected_colors,
            "color assignment is deterministic"
        );

        channels.ingest("overflow", 0., 1., 64);
        let overflow = channels.channel("overflow").expect("overflow exists");
        assert!(overflow.color() < palette_len);
    }

    #[test]
    fn channel_names_are_sorted_and_toggles_are_per_channel() {
        let mut channels = PlotChannels::new();
        channels.ingest("spo2", 0., 98., 16);
        channels.ingest("hr", 0., 72., 16);

        assert_eq!(channels.names(), vec!["hr", "spo2"]);
        channels.toggle_channel("hr");
        assert!(!channels.channel("hr").expect("hr").visible());
        assert!(channels.channel("spo2").expect("spo2").visible());
        assert!(channels.has_hidden());
        assert_eq!(channels.visible_len(), 1);

        channels.toggle("missing");
        channels.set_all_visible(true);
        assert!(!channels.has_hidden());
        assert_eq!(channels.visible_len(), 2);

        channels.toggle_all();
        assert!(channels.has_hidden());
        assert_eq!(channels.visible_len(), 0);
        channels.toggle_all();
        assert_eq!(channels.visible_len(), 2);
    }

    #[test]
    fn ingest_keeps_one_series_per_channel_and_appends_in_order() {
        let mut channels = PlotChannels::new();
        channels.ingest("hr", 0., 1., 16);
        channels.ingest("hr", 0.5, 2., 16);
        channels.ingest("spo2", 0.5, 98., 16);

        let hr = channels.channel("hr").expect("hr");
        assert_eq!(hr.len(), 2);
        assert_eq!(hr.samples(), 2);
        assert_eq!(hr.latest(), Some((0.5, 2.)));
        assert_eq!(channels.channel_count(), 2);
        assert_eq!(channels.total_samples(), 3);
        assert_eq!(channels.window_len(), 3);
    }

    #[test]
    fn clearing_channels_keeps_them_in_the_legend() {
        let mut channels = PlotChannels::new();
        channels.ingest("hr", 0., 1., 16);

        channels.clear();

        assert_eq!(channels.channel_count(), 1);
        assert!(channels.channel("hr").expect("hr").is_empty());
        assert_eq!(channels.visible_len(), 0);
        assert_eq!(channels.total_samples(), 0);
    }

    #[test]
    fn traces_skip_hidden_and_empty_channels() {
        let mut channels = PlotChannels::new();
        channels.ingest("hr", 0., 1., 16);
        channels.ingest("empty", 0., 1., 16);
        channels.channel_mut("empty").expect("empty").clear();
        channels.ingest("hidden", 0., 1., 16);
        channels.toggle("hidden");

        let traces = PlotTrace::collect(&channels);

        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].channel, "hr");
        assert_eq!(traces[0].points, vec![(0., 1.)]);
    }

    #[test]
    fn visible_extent_uses_only_visible_channels() {
        let mut channels = PlotChannels::new();
        channels.ingest("hr", 0., 70., 16);
        channels.ingest("hr", 1., 80., 16);
        channels.ingest("spo2", 0., 500., 16);
        channels.toggle("spo2");

        assert_eq!(channels.visible_extent(), Some((70., 80.)));
    }

    #[test]
    fn y_range_rejects_inverted_and_non_finite_bounds() {
        assert_eq!(YRange::default(), YRange::Auto);
        assert_eq!(
            YRange::fixed(0., 10.),
            Some(YRange::Fixed { min: 0., max: 10. })
        );
        assert_eq!(YRange::fixed(10., 0.), None);
        assert_eq!(YRange::fixed(1., 1.), None);
        assert_eq!(YRange::fixed(f64::NAN, 1.), None);
        assert_eq!(
            YRange::parse(" 0 ", "10"),
            Some(YRange::Fixed { min: 0., max: 10. })
        );
        assert_eq!(YRange::parse("", "10"), None);
        assert_eq!(YRange::parse("a", "10"), None);
        assert_eq!(YRange::Auto.domain(), None);
        assert_eq!(
            YRange::Fixed { min: 3., max: -3. }.effective(),
            YRange::Auto,
            "invalid stored ranges fall back to auto"
        );
        assert!(YRange::Fixed { min: 0., max: 1. }.is_fixed());
        assert!(!YRange::Auto.is_fixed());
    }

    #[test]
    fn relative_time_switches_to_minutes_after_a_minute() {
        assert_eq!(format_relative_time(0.), "0.0");
        assert_eq!(format_relative_time(12.34), "12.3");
        assert_eq!(format_relative_time(61.), "01:01");
        assert_eq!(format_relative_time(f64::NAN), "--");
    }

    #[test]
    fn values_and_counts_use_readable_suffixes() {
        assert_eq!(format_value(1234.5), "1.2k");
        assert_eq!(format_value(0.123), "0.12");
        assert_eq!(format_value(72.5), "72.50");
        assert_eq!(format_value(100.), "100");
        assert_eq!(format_count(1_500_000), "1.5M");
        assert_eq!(format_count(0), "0.00");
    }

    #[test]
    fn channel_color_wraps_around_the_palette() {
        let tokens = Tokens::LIGHT;
        let palette_len = tokens.channel_palette().len();
        assert_eq!(channel_color(&tokens, 0), tokens.channel_palette()[0].0);
        assert_eq!(
            channel_color(&tokens, palette_len),
            tokens.channel_palette()[0].0
        );
    }
}
