//! Plot state, CSV preview and device-independent decoded sample views.
//! Legacy channel buffers stay available to the shell, but never feed the analysis renderer.
mod export;
mod memory;
mod workspace;
use crate::ui::Tokens;
use std::collections::{HashMap, VecDeque};
pub(crate) use workspace::board;
pub use workspace::{PlotWorkspace, render};
/// 每个通道窗口的硬上限。`main.rs` 取
/// `pipeline.capacity().min(PLOT_WINDOW_CAPACITY)` 作为实际容量。
pub const PLOT_WINDOW_CAPACITY: usize = 2000;

pub const PLOT_TRACE_LIMIT: usize = memory::MAX_TRACES;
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

/// `device -> channel -> series`；保持通道首次出现顺序。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlotChannels {
    channels: HashMap<String, ChannelSeries>,
    order: Vec<String>,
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
            self.order.push(channel.to_owned());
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
        if let Some(index) = auto_channel_color(self.channels.values().map(|series| series.color)) {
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

    /// 按首次出现排序的 `(name, series)` 列表。
    pub fn channels(&self) -> Vec<(&str, &ChannelSeries)> {
        self.order
            .iter()
            .map(|name| (name.as_str(), &self.channels[name]))
            .collect()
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

/// Assign a stable palette index only when a trace is introduced. Select the
/// unused swatch with the largest *worst-case* perceptual OKLab distance from
/// all existing traces across light, dark and dark-gray token palettes. Hue
/// angle alone overestimates the distinction between blue and violet.
/// Existing selections (including manual colors and hidden traces) are never
/// changed. The foreground contrast gate rejects low-visibility swatches when
/// alternatives exist; the second pass remains safe if themes change.
fn auto_channel_color(used: impl Iterator<Item = usize>) -> Option<usize> {
    use std::sync::OnceLock;
    static METRICS: OnceLock<(Vec<bool>, Vec<Vec<f64>>)> = OnceLock::new();
    let (legible, distances) = METRICS.get_or_init(|| {
        let themes = [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY];
        let len = themes[0].channel_palette().len();
        let legible = (0..len)
            .map(|i| {
                themes.iter().all(|t| {
                    crate::ui::contrast(channel_color(t, i), t.surface) >= 3.
                        && crate::ui::contrast(channel_color(t, i), t.background) >= 3.
                })
            })
            .collect();
        let distances = (0..len)
            .map(|i| {
                (0..len)
                    .map(|j| {
                        themes
                            .iter()
                            .map(|t| perceptual_distance(channel_color(t, i), channel_color(t, j)))
                            .fold(f64::INFINITY, f64::min)
                    })
                    .collect()
            })
            .collect();
        (legible, distances)
    });
    let len = distances.len();
    let mut occupied = vec![false; len];
    for i in used {
        occupied[i % len] = true;
    }
    let choose = |require_legible: bool| {
        let mut best = None;
        let mut best_score = -1.;
        for i in 0..len {
            if occupied[i] || (require_legible && !legible[i]) {
                continue;
            }
            let score = occupied
                .iter()
                .enumerate()
                .filter(|(_, used)| **used)
                .map(|(j, _)| distances[i][j])
                .fold(f64::INFINITY, f64::min);
            if score > best_score {
                best = Some(i);
                best_score = score;
            }
        }
        best
    };
    choose(true).or_else(|| choose(false))
}

// Convert sRGB into OKLab: Euclidean distance approximates perceived color
// differences including lightness and chroma, not only nominal hue angles.
// The matrices are the standard OKLab linear-sRGB/LMS transforms.
fn perceptual_distance(a: u32, b: u32) -> f64 {
    fn oklab(rgb: u32) -> [f64; 3] {
        let [r, g, b] = [16, 8, 0].map(|shift| {
            let c = ((rgb >> shift) & 255) as f64 / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        [
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        ]
    }
    let a = oklab(a);
    let b = oklab(b);
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
        .sqrt()
}

#[cfg(test)]
fn assert_distinct_chart_colors(colors: &[usize]) {
    for theme in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
        for (i, &index) in colors.iter().enumerate() {
            let rgb = channel_color(&theme, index);
            assert!(crate::ui::contrast(rgb, theme.surface) >= 3.);
            assert!(crate::ui::contrast(rgb, theme.background) >= 3.);
            for &prior in &colors[..i] {
                assert!(
                    perceptual_distance(rgb, channel_color(&theme, prior))
                        >= if colors.len() <= 3 { 0.15 } else { 0.11 },
                    "trace indices {prior} and {index} are too similar"
                );
            }
        }
    }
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
        assert!(
            first_pass
                .iter()
                .enumerate()
                .all(|(i, c)| !first_pass[..i].contains(c))
        );

        // Current token colors: blue, amber, green, rose. Blue/violet,
        // green/teal and similar-hue pairings are not default neighbors.
        assert_eq!(&first_pass[..4], &[0, 2, 1, 4]);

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
    fn channel_names_follow_first_seen_and_toggles_are_per_channel() {
        let mut channels = PlotChannels::new();
        channels.ingest("spo2", 0., 98., 16);
        channels.ingest("hr", 0., 72., 16);

        assert_eq!(channels.names(), vec!["spo2", "hr"]);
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
