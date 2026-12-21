//! Component helpers built on top of [`crate::ui::Tokens`].
//!
//! Each helper returns an element the pages can compose; none of them own state
//! or hard-code copy, so every string arrives from the caller's translation.

use super::{BadgeTone, Tokens, design::space};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Div, ParentElement, SharedString, Styled, component::button::Button, div, px, rgb,
};

fn text(value: impl Into<SharedString>) -> SharedString {
    value.into()
}

/// Page heading with an optional secondary line.
pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    tokens: &Tokens,
) -> Div {
    let mut header = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::XS)
        .child(text(title));
    if let Some(subtitle) = subtitle {
        header = header.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(subtitle),
        );
    }
    header
}

/// Card container: title row plus body, consistent radius, border and padding.
pub fn card(tokens: &Tokens, title: Option<SharedString>, body: AnyElement) -> Div {
    let mut container = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::MD)
        .p(crate::ui::design::text_space::LG)
        .rounded(crate::ui::design::corner::LG)
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface));
    container = crate::theme::glass::surface(container, *tokens, crate::theme::glass::Layer::Panel);
    if let Some(title) = title {
        container = container.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(title),
        );
    }
    container.child(body)
}

/// Small label that groups rows inside a card.
pub fn section_label(tokens: &Tokens, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .text_xs()
        .text_color(rgb(tokens.ink_muted))
        .child(text(value))
        .border_b_1()
        .border_color(rgb(tokens.line))
        .pb(crate::ui::design::text_space::XS)
}

/// Key/value row: muted key on the left, value on the right.
pub fn kv_row(
    tokens: &Tokens,
    key: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(crate::ui::design::text_space::MD)
        .py(px(tokens.density.padding(space::XS)))
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(text(key)),
        )
        .child(div().text_sm().child(text(value)))
}

/// Compact metric tile used in status strips.
pub fn stat_tile(
    tokens: &Tokens,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    hint: Option<SharedString>,
) -> Div {
    let mut tile = div()
        .flex()
        .flex_col()
        .gap(crate::ui::design::text_space::XS)
        .px(crate::ui::design::text_space::MD)
        .py(crate::ui::design::text_space::SM)
        .rounded(crate::ui::design::corner::MD)
        .bg(crate::theme::glass::fill(
            *tokens,
            tokens.background,
            crate::theme::glass::Layer::Preview,
        ))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(text(label)),
        )
        .child(div().text_lg().child(text(value)));
    if let Some(hint) = hint {
        tile = tile.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(hint),
        );
    }
    tile
}

/// Status pill.
pub fn badge(tokens: &Tokens, tone: BadgeTone, value: impl Into<SharedString>) -> Div {
    div()
        .px(crate::ui::design::text_space::SM)
        .py(crate::ui::design::text_space::XS)
        .rounded(crate::ui::design::corner::FULL)
        .bg(rgb(tone.background(tokens)))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tone.foreground(tokens)))
                .child(text(value)),
        )
}

/// Centered placeholder for an empty page or list.
pub fn empty_state(
    tokens: &Tokens,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    action: Option<Button>,
) -> Div {
    let mut state = div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(crate::ui::design::text_space::SM)
        .py(crate::ui::design::text_space::EMPTY_STATE)
        .px(crate::ui::design::text_space::SECTION)
        .rounded(crate::ui::design::corner::LG)
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface))
        .when(true, |el| {
            crate::theme::glass::surface(el, *tokens, crate::theme::glass::Layer::Panel)
        })
        .child(div().text_lg().child(text(title)))
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(text(description)),
        );
    if let Some(action) = action {
        state = state.child(action);
    }
    state
}

/// Horizontal strip that groups controls above a list.
pub fn toolbar(items: Vec<AnyElement>) -> Div {
    let mut bar = div()
        .flex()
        .items_center()
        .gap(crate::ui::design::text_space::SM);
    for item in items {
        bar = bar.child(item);
    }
    bar
}

/// Hairline separator.
pub fn divider(tokens: &Tokens) -> Div {
    div().h(px(space::HAIRLINE)).w_full().bg(rgb(tokens.line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_composes_without_panicking() {
        let tokens = Tokens::DARK;
        let _ = badge(&tokens, BadgeTone::Warn, "preview");
        let _ = divider(&tokens);
        let _ = kv_row(&tokens, "key", "value");
        let _ = stat_tile(&tokens, "label", "1.0", Some(SharedString::from("hint")));
        let _ = section_label(&tokens, "section");
    }
}
