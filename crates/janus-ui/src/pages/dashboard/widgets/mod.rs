//! Read-only presentation for the independent online dashboard.
use super::*;
use janus_services::dashboard::{Feed, Point, Value, group};
use std::collections::VecDeque;
mod bits;
mod compass;
mod motion_cache;
mod orientation;
pub(super) use motion_cache::{MotionCache, motion_rate};
mod format;
pub(crate) use format::compact as compact_number;
mod gauge;
mod meter;
pub(super) use meter::{Style as GaugeStyle, Visual as GaugeVisual};
mod heatmap;
mod number_rows;
pub(super) fn filtered_numbers(
    values: &[(Option<Value<'_>>, Option<String>)],
    w: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    number_rows::render(
        None,
        Some(values),
        w,
        &w.number_labels,
        t,
        en,
        width,
        height,
    )
}
mod scatter;
mod spectrum;
pub(super) use spectrum::{Cache as SpectrumCache, Settings as SpectrumSettings};
mod bar;
mod fixed_gauge;
mod gps_track;
mod histogram;
mod led_panel;
mod radar;
mod sparkline;
mod stats;
mod table;
pub(super) use table::controls as table_controls;
mod terminal;
pub(super) use terminal::jump_control as terminal_jump_control;
mod trajectory3d;
pub(super) use trajectory3d::{View as TrajectoryView, render_interactive as trajectory_render};
mod waterfall;
pub(super) use fixed_gauge::Settings as FixedGaugeSettings;
pub(super) use histogram::Settings as HistogramSettings;
pub(super) use led_panel::{Entry as LedEntry, LampColor, Settings as LedPanelSettings};
pub(super) use radar::{Range as RadarRange, Settings as RadarSettings};
pub(super) use terminal::{
    Settings as TerminalSettings, Status as TerminalStatus, render as terminal_render,
};

// Dashboard cards use the existing application spacing tokens without
// overriding the global card style. Keep responsive layout and renderer
// measurements derived from exactly the same inset/border/header values.
pub(super) const CARD_INSET: f32 = space::MD;
pub(super) const CARD_GAP: f32 = space::SM;
pub(super) const HEADER_HEIGHT: f32 = control::ICON_COMPACT;

fn content_width(card_width: f32) -> f32 {
    (card_width - 2. * (CARD_INSET + space::HAIRLINE)).max(0.)
}
pub(super) fn content_size(card_width: f32, card_height: f32) -> (f32, f32) {
    (
        content_width(card_width),
        (card_height - 2. * (CARD_INSET + space::HAIRLINE) - HEADER_HEIGHT - CARD_GAP).max(0.),
    )
}

#[test]
fn content_size_matches_layout_tokens_and_never_goes_negative() {
    // 240 outer width incl. borders/padding leaves 214 logical pixels.
    assert_eq!(content_size(240., 192.), (214., 134.));
    assert_eq!(content_size(160., 112.), (134., 54.));
    assert_eq!(content_size(480., 232.), (454., 174.));
    assert_eq!(content_size(0., 0.), (0., 0.));
}

pub(super) fn current(feed: &Feed, card: &Card) -> bool {
    feed.rows()
        .rev()
        .map(group)
        .find(|g| fields::same_stream(*g, card.group))
        == Some(card.group)
}
fn tail<'a>(points: impl Iterator<Item = Point<'a>>, limit: usize) -> VecDeque<Point<'a>> {
    let mut tail = VecDeque::with_capacity(limit);
    for p in points {
        if tail.len() == limit {
            tail.pop_front();
        }
        tail.push_back(p);
    }
    tail
}
pub(super) fn empty(t: Tokens, _en: bool) -> Div {
    stack().items_center().justify_center().size_full().child(
        div()
            .text_size(px(crate::theme::typography::FONT_SIZE_2XL))
            .text_color(rgb(t.ink_muted))
            .child("—"),
    )
}
fn hint(text: impl Into<gpui_kit::SharedString>, t: Tokens) -> Div {
    div()
        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
        .text_color(rgb(t.ink_muted))
        .child(text.into())
}
pub(super) fn view(
    feed: &Feed,
    card: &Card,
    widget: &Widget,
    line: &Line,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    if !current(feed, card) {
        return empty(t, en);
    }
    if card.kind == Kind::Heatmap {
        return heatmap::render(card, feed, t, en, height);
    }
    if card.kind == Kind::Table {
        return table::render(feed, card, widget, t, en, width);
    }
    let limit = widget.histogram.as_ref().map_or(128, |s| s.history_limit());
    let p = tail(feed.points(card.group, card.source.key()), limit);
    let latest = p.back().and_then(|p| p.value);
    match card.kind {
        Kind::Latest => number_rows::single(
            latest,
            widget.display_limits.as_ref(),
            &widget.number_label(0),
            &line.unit,
            t,
            en,
            width,
            height,
        ),
        Kind::Gauge | Kind::FixedGauge
            if widget.fixed_gauge.as_ref().is_some_and(|s| {
                s.visual
                    .as_ref()
                    .is_some_and(|v| v.style != GaugeStyle::LegacyAdaptive)
            }) =>
        {
            meter::render(
                &p,
                &line.unit,
                widget.fixed_gauge.as_ref().unwrap(),
                card.kind == Kind::FixedGauge,
                t,
                en,
                width,
                height,
            )
        }
        Kind::Gauge => gauge::render(&p, &line.unit, t, en, height, width),
        Kind::Stats => stats::render(&p, &line.unit, t, en, width),
        Kind::Bits => bits::render(latest, widget.indicator, t, en, width),
        Kind::FixedGauge => fixed_gauge::render(
            latest,
            &line.unit,
            &widget.fixed_gauge.clone().unwrap_or_default(),
            t,
            en,
            width,
            height,
        ),
        Kind::Histogram => histogram::render(
            &p,
            &line.unit,
            widget.histogram.clone().unwrap_or_default(),
            t,
            en,
            width,
            height,
        ),
        Kind::Sparkline => sparkline::render(&p, &line.unit, t, en, width, height),
        _ => empty(t, en),
    }
}
pub(super) fn grid(
    feed: &Feed,
    card: &Card,
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
) -> Div {
    if !current(feed, card) {
        return empty(t, en);
    }
    table::render(feed, card, widget, t, en, width)
}
pub(super) fn xy_waiting(t: Tokens, en: bool) -> Div {
    scatter::waiting(t, en)
}
pub(super) fn xy(
    feed: &Feed,
    card: &Card,
    widget: &Widget,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    if !current(feed, card) {
        return empty(t, en);
    }
    if widget.series.len() != 2 {
        return xy_waiting(t, en);
    }
    let keys = widget
        .series
        .iter()
        .map(|line| line.field.key())
        .collect::<Vec<_>>();
    let rows = feed.recent_samples(card.group, &keys, 128);
    scatter::render(&rows, widget, t, en, height)
}
pub(super) fn is_acceleration_unit(unit: &str) -> bool {
    orientation::is_acceleration_unit(unit)
}
pub(super) fn multiview(
    source: Option<(&Feed, &Card)>,
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    expanded: bool,
) -> Div {
    let keys = widget
        .series
        .iter()
        .map(|line| line.field.key())
        .collect::<Vec<_>>();
    let rows = source
        .filter(|(feed, card)| current(feed, card))
        .map(|(feed, card)| {
            let limit = if matches!(widget.kind, Kind::GpsTrack | Kind::Trajectory3d) {
                128
            } else {
                1
            };
            feed.recent_samples(card.group, &keys, limit)
        })
        .unwrap_or_default();
    let latest = rows.last();
    if widget.kind == Kind::GpsTrack {
        return gps_track::render(&rows, widget, t, en, width, height);
    }
    if widget.kind == Kind::Trajectory3d {
        return trajectory3d::render(&rows, widget, t, en, width, height);
    }
    if widget.kind == Kind::NumberRows {
        return number_rows::render(
            latest,
            None,
            widget,
            &widget.number_labels,
            t,
            en,
            width,
            height,
        );
    }
    if widget.kind == Kind::Bar {
        return bar::render(&rows, widget, t, en, width, height);
    }
    if widget.kind == Kind::Radar {
        return radar::render(&rows, widget, t, en, width, height);
    }
    let values = latest.map(|r| r.values.as_slice()).unwrap_or(&[]);
    if widget.kind == Kind::LedPanel {
        return led_panel::render(
            values,
            widget,
            &widget.led_panel.clone().unwrap_or_default(),
            t,
            en,
            width,
            height,
        );
    }
    let units = widget
        .series
        .iter()
        .map(|line| line.unit.as_str())
        .collect::<Vec<_>>();
    match widget.kind {
        Kind::Compass => compass::render(
            values.first().copied().flatten(),
            &widget.series[0].unit,
            t,
            en,
            width,
            height,
        ),
        Kind::Orientation3 => orientation::render_euler(
            values,
            &units,
            widget.orientation3_mode,
            &widget.orientation_model,
            t,
            en,
            width,
            height,
            expanded,
        ),
        Kind::Motion6 => {
            orientation::render_motion6(values, &units, t, en, width, height, expanded)
        }
        _ => empty(t, en),
    }
}
pub(super) fn kind_label(kind: Kind, en: bool) -> &'static str {
    match kind {
        Kind::Latest => word(en, "数值", "Value"),
        Kind::Gauge => word(en, "仪表", "Gauge"),
        Kind::Trend => word(en, "曲线", "Trend"),
        Kind::Stats => word(en, "统计", "Stats"),
        Kind::Table => word(en, "数据表", "Data Grid"),
        Kind::Bits => word(en, "位域", "Bits"),
        Kind::Heatmap => word(en, "热力", "Heatmap"),
        Kind::Xy => word(en, "XY 散点", "XY scatter"),
        Kind::Spectrum => word(en, "频谱", "Spectrum"),
        Kind::NumberRows => word(en, "多行数字", "Numeric rows"),
        Kind::Compass => word(en, "指南针", "Compass"),
        Kind::Orientation3 => word(en, "3D 姿态", "3D orientation"),
        Kind::Motion6 => word(en, "六轴运动", "6-axis motion"),
        Kind::Bar => word(en, "柱状图", "Bar chart"),
        Kind::FixedGauge => word(en, "固定量程", "Fixed gauge"),
        Kind::LedPanel => word(en, "LED 面板", "LED panel"),
        Kind::Histogram => word(en, "直方图", "Histogram"),
        Kind::Waterfall => word(en, "频谱瀑布", "Waterfall"),
        Kind::Radar => word(en, "雷达图", "Radar"),
        Kind::Sparkline => word(en, "趋势数字", "Trend value"),
        Kind::Terminal => word(en, "只读终端", "Read-only terminal"),
        Kind::GpsTrack => word(en, "离线定位轨迹", "Offline GPS track"),
        Kind::Trajectory3d => word(en, "三维轨迹", "3D trajectory"),
    }
}

#[test]
fn tail_is_bounded_and_keeps_missing_latest() {
    let points = (0..200).map(|seq| Point {
        seq,
        time_ms: seq,
        gap_before: seq == 199,
        value: (seq != 199).then_some(Value::Unsigned(seq)),
    });
    let p = tail(points, 128);
    assert_eq!(p.len(), 128);
    assert_eq!(p.front().unwrap().seq, 72);
    assert_eq!(p.back().unwrap().value, None);
    assert!(p.back().unwrap().gap_before);
}
