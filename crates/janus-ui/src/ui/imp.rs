//! Component helpers built on top of [`crate::ui::Tokens`].
//!
//! Each helper returns an element the pages can compose; none of them own state
//! or hard-code copy, so every string arrives from the caller's translation.

use gpui_kit::{
    AnyElement, Div, IntoElement, ParentElement, Styled, component::button::Button,
    component::label::Label, div, px, rgb,
};
use janus_services::Language;

use super::{BadgeTone, Tokens};
use crate::locale_id;

/// Page heading with an optional secondary line.
pub fn page_header(title: impl Into<String>, subtitle: Option<String>, tokens: &Tokens) -> Div {
    let mut header = div().flex().flex_col().gap_1().child(Label::new(title));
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
pub fn card(id: impl Into<gpui_kit::ElementId>, tokens: &Tokens, title: Option<String>, body: AnyElement) -> Div {
    let mut container = div()
        .id(id)
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(tokens.line))
        .bg(rgb(tokens.surface));
    if let Some(title) = title {
        container = container.child(div().text_sm().text_color(rgb(tokens.ink_muted)).child(Label::new(title)));
    }
    container.child(body)
}

/// Small uppercase-ish label that groups rows inside a card.
pub fn section_label(tokens: &Tokens, text: impl Into<String>) -> Div {
    div()
        .flex()
        .items_center()
        .text_xs()
        .text_color(rgb(tokens.ink_muted))
        .child(Label::new(text))
        .border_b_1()
        .border_color(rgb(tokens.line))
        .pb_1()
}

/// Key/value row: muted key on the left, value on the right.
pub fn kv_row(tokens: &Tokens, key: impl Into<String>, value: impl Into<String>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(div().text_sm().text_color(rgb(tokens.ink_muted)).child(Label::new(key)))
        .child(div().text_sm().child(Label::new(value)))
}

/// Compact metric tile used in status strips.
pub fn stat_tile(tokens: &Tokens, label: impl Into<String>, value: impl Into<String>, hint: Option<String>) -> Div {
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
                .child(Label::new(label)),
        )
        .child(div().text_lg().child(Label::new(value)));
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
pub fn badge(tokens: &Tokens, tone: BadgeTone, text: impl Into<String>) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(rgb(tone.background(tokens)))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tone.foreground(tokens)))
                .child(Label::new(text)),
        )
}

/// Centered placeholder for an empty page or list.
pub fn empty_state(
    tokens: &Tokens,
    title: impl Into<String>,
    description: impl Into<String>,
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
        .child(div().text_lg().child(Label::new(title)))
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(description)),
        );
    if let Some(action) = action {
        state = state.child(action);
    }
    state
}

/// Horizontal strip that groups buttons above a list.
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

/// Applies a font size (px) to a text container; pages call this once at the
/// root so a settings change scales body copy without per-widget edits.
pub fn body_text(size: u8) -> Div {
    div().text_size(px(f32::from(size)))
}

/// Human readable language name, sharing the locale lookup with the shell.
pub fn language_label(language: Language) -> String {
    let locale = locale_id(language);
    match language {
        Language::English => "English".to_owned(),
        Language::SimplifiedChinese => rust_i18n::t!("language_chinese", locale = locale).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_label_is_stable_per_locale() {
        assert_eq!(language_label(Language::English), "English");
        assert!(!language_label(Language::SimplifiedChinese).is_empty());
    }

    #[test]
    fn body_text_accepts_the_settings_range() {
        for size in [10_u8, 14, 24] {
            let _ = body_text(size);
        }
    }

    #[test]
    fn badge_composes_without_panicking() {
        let tokens = Tokens::DARK;
        let _ = badge(&tokens, BadgeTone::Warn, "preview");
        let _ = divider(&tokens);
        let _ = kv_row(&tokens, "key", "value");
        let _ = stat_tile(&tokens, "label", "1.0", Some("hint".to_owned()));
        let _ = section_label(&tokens, "section");
    }
}
