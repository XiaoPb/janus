//! 工具箱页：OTA / 产测 / 回环 / 缓冲 / 批量命令的入口卡片。
//!
//! 当前为占位版本，卡片视觉与状态徽标在 Task 6.5 完善。

use gpui_kit::{IntoElement, ParentElement, Styled, component::label::Label, div, rgb};
use rust_i18n::t;

use super::PageContext;

/// 渲染工具箱页。
pub fn render(context: &PageContext<'_>) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let dark = context.theme == janus_services::ThemeMode::Dark;
    let surface = if dark { 0x1a1a1a } else { 0xfbfbfb };

    let keys = [
        "tool_ota",
        "tool_factory",
        "tool_loopback",
        "tool_buffer",
        "tool_batch",
    ];
    let mut list = div().flex().flex_col().gap_3();
    for key in keys {
        list = list.child(
            div()
                .p_4()
                .rounded_md()
                .bg(rgb(surface))
                .child(Label::new(t!(key, locale = locale).to_string())),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(list)
        .child(Label::new(t!("tools_later", locale = locale).to_string()))
        .into_any_element()
}
