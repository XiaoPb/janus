//! Component helpers built on top of [`crate::ui::Tokens`].
//!
//! Each helper returns an element the pages can compose; none of them own state
//! or hard-code copy, so every string arrives from the caller's translation.

use super::{BadgeTone, Tokens};
use gpui_kit::{
    AnyElement, Div, ParentElement, SharedString, Styled, component::button::Button,
    component::label::Label, div, px, rgb,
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
        .gap_1()
        .child(Label::new(text(title)));
    if let Some(subtitle) = subtitle {
        header = header.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(subtitle)),
        );
    }
    header
}

/// Card container: title row plus body, consistent radius, border and padding.
pub fn card(tokens: &Tokens, title: Option<SharedString>, body: AnyElement) -> Div {
    let mut container = div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface));
    if let Some(title) = title {
        container = container.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(title)),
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
        .child(Label::new(text(value)))
        .border_b_1()
        .border_color(rgb(tokens.line))
        .pb_1()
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
        .gap_3()
        .py_1()
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(text(key))),
        )
        .child(div().text_sm().child(Label::new(text(value))))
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
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(rgb(tokens.background))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(text(label))),
        )
        .child(div().text_lg().child(Label::new(text(value))));
    if let Some(hint) = hint {
        tile = tile.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(hint)),
        );
    }
    tile
}

/// Status pill.
pub fn badge(tokens: &Tokens, tone: BadgeTone, value: impl Into<SharedString>) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(rgb(tone.background(tokens)))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tone.foreground(tokens)))
                .child(Label::new(text(value))),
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
        .gap_2()
        .py_12()
        .px_6()
        .rounded_lg()
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface))
        .child(div().text_lg().child(Label::new(text(title))))
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(text(description))),
        );
    if let Some(action) = action {
        state = state.child(action);
    }
    state
}

/// Horizontal strip that groups controls above a list.
pub fn toolbar(items: Vec<AnyElement>) -> Div {
    let mut bar = div().flex().items_center().gap_2();
    for item in items {
        bar = bar.child(item);
    }
    bar
}

/// Hairline separator.
pub fn divider(tokens: &Tokens) -> Div {
    div().h(px(1.)).w_full().bg(rgb(tokens.line))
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
