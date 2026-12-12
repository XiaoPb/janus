//! 绘图页：实时曲线、暂停/继续与清空。
//!
//! 当前为骨架版本：单窗口 200 点曲线；多通道图例与 Y 轴控制见 Task 6.4。

use gpui_kit::{
    IntoElement, ParentElement, Styled, component::button::Button, component::chart::LineChart,
    component::label::Label, div, px,
};
use rust_i18n::t;

use super::PageContext;

/// 渲染绘图页。
pub fn render(
    context: &PageContext<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let device_id = context.active.device_id;
    let connected = context.active.connected;
    let sample_count = context
        .view
        .map(|view| view.plot_samples)
        .unwrap_or_default();
    let points = context
        .view
        .map(|view| view.plot_points.clone())
        .unwrap_or_default();
    let latest = context
        .view
        .and_then(|view| view.latest_plot)
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| t!("waiting_stub", locale = locale).to_string());

    let chart = div().h(px(220.)).w_full().child(
        LineChart::new(points)
            .tick_margin(24)
            .x(|point| format!("{:.1}", point.0))
            .y(|point| point.1)
            .accessibility_label(t!("plot_accessibility", locale = locale).to_string()),
    );

    let mut page = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(
            t!("stub_signal_samples", locale = locale, count = sample_count).to_string(),
        ))
        .child(chart)
        .child(Label::new(
            t!("latest_value", locale = locale, value = latest).to_string(),
        ));

    if connected {
        page = page.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("toggle-plot-pause")
                        .label(if context.plot_paused {
                            t!("resume_plot", locale = locale).to_string()
                        } else {
                            t!("pause_plot", locale = locale).to_string()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_plot_paused();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("clear-plot")
                        .label(t!("clear_plot", locale = locale).to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_plot(device_id);
                            cx.notify();
                        })),
                ),
        );
    }

    if let Some(error) = context.last_error {
        page = page.child(Label::new(error.to_owned()));
    }
    page.into_any_element()
}
