//! 设置页：外观、语言、数据目录与关于信息。
//!
//! 当前为骨架版本：分组、控件与即时生效逻辑在 Task 6.6 完善。

use gpui_kit::{
    IntoElement, ParentElement, Styled, component::button::Button, component::label::Label, div,
};
use rust_i18n::t;

use super::PageContext;
use crate::{language_name, theme_name};

/// 渲染设置页。
pub fn render(
    context: &PageContext<'_>,
    cx: &mut gpui_kit::Context<crate::JanusApp>,
) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let font_size = context.service.settings().font_size();
    let data_path = context.service.settings().data_path().to_owned();

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(Label::new(
            t!(
                "language_setting",
                locale = locale,
                language = language_name(context.language)
            )
            .to_string(),
        ))
        .child(Label::new(
            t!(
                "theme_setting",
                locale = locale,
                theme = theme_name(context.theme, locale)
            )
            .to_string(),
        ))
        .child(Label::new(
            t!("font_size", locale = locale, size = font_size).to_string(),
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("font-smaller")
                        .label(t!("font_smaller", locale = locale).to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.adjust_font_size(-1);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("font-larger")
                        .label(t!("font_larger", locale = locale).to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.adjust_font_size(1);
                            cx.notify();
                        })),
                ),
        )
        .child(Label::new(
            t!("data_path", locale = locale, path = data_path).to_string(),
        ))
        .child(
            Button::new("reset-data-path")
                .label(t!("reset_data_path", locale = locale).to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reset_data_path();
                    cx.notify();
                })),
        )
        .child(Label::new(t!("settings_hint", locale = locale).to_string()))
        .into_any_element()
}
