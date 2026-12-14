//! 设置页：外观、语言、数据与关于信息。
//!
//! 每组设置是一张 [`crate::ui::card`]：组标题、一行当前值（[`kv_row`] 风格），
//! 然后是左侧说明、右侧单选按钮组的设置行。点击任何选项都走 `JanusApp` 的方法
//! （主题、语言、字号、数据目录），立刻重建界面；偏好当前只存在内存里
//! （`SettingsStore::save()` 是空实现），所以页面底部常驻「未持久化」提示。

use gpui_kit::{
    AnyElement, ClipboardItem, IntoElement, ParentElement, Styled,
    component::button::{Button, ButtonVariants},
    component::label::Label,
    div, rgb,
};
use janus_services::{Language, ThemeMode};
use rust_i18n::t;

use super::PageContext;
use crate::ui::{BadgeTone, Tokens, badge, card, kv_row, page_header, section_label};
use crate::{JanusApp, language_name, theme_name};

/// 字号下限，与 `SettingsStore::set_font_size` 的 clamp 一致。
pub const FONT_SIZE_MIN: u8 = 10;
/// 字号上限，与 `SettingsStore::set_font_size` 的 clamp 一致。
pub const FONT_SIZE_MAX: u8 = 24;

/// 可选主题的顺序，供测试与渲染共用。
const THEME_CHOICES: [(ThemeMode, &str); 3] = [
    (ThemeMode::Light, "theme_light"),
    (ThemeMode::Dark, "theme_dark"),
    (ThemeMode::System, "theme_system"),
];

/// 可选语言的顺序。
const LANGUAGE_CHOICES: [Language; 2] = [Language::SimplifiedChinese, Language::English];

/// 设置行：左侧标题（可带一句说明），右侧控件区。
fn setting_row(
    tokens: &Tokens,
    title: String,
    hint: Option<String>,
    controls: AnyElement,
) -> AnyElement {
    let mut text_block = div()
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(Label::new(title));
    if let Some(hint) = hint {
        text_block = text_block.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(hint)),
        );
    }
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_2()
        .child(text_block)
        .child(controls)
        .into_any_element()
}

/// 单选按钮组：选中的一项带主色描边，其它项保持描边按钮。
fn choice_group(tokens: &Tokens, selected_background: u32, buttons: Vec<AnyElement>) -> AnyElement {
    let _ = tokens;
    let _ = selected_background;
    let mut row = div().flex().items_center().gap_2();
    for button in buttons {
        row = row.child(button);
    }
    row.into_any_element()
}

/// 一个单选项按钮：选中时加粗为主色按钮，未选中为描边按钮。
fn choice_button(
    id: (&'static str, usize),
    label: String,
    selected: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let button = Button::new(id).label(label).on_click(on_click);
    let button = if selected {
        button.primary()
    } else {
        button.outline()
    };
    button.into_any_element()
}

/// 渲染设置页。
pub fn render(
    context: &PageContext<'_>,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let tokens = Tokens::for_theme(context.theme);
    let settings = context.service.settings();
    let font_size = settings.font_size();
    let data_path = settings.data_path().to_owned();
    let language = context.language;
    let theme = context.theme;
    let mock = context.mock();

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(page_header(
            t!("settings", locale = locale).to_string(),
            Some(t!("settings_subtitle", locale = locale).to_string().into()),
            &tokens,
        ))
        .child(appearance_card(&tokens, locale, theme, font_size, cx))
        .child(language_card(&tokens, locale, language, cx))
        .child(data_card(&tokens, locale, &data_path, cx))
        .child(about_card(&tokens, locale, mock))
        .child(persistence_note(&tokens, locale))
        .into_any_element()
}

/// 「外观」：主题三态 + 10–24 字号微调。
fn appearance_card(
    tokens: &Tokens,
    locale: &'static str,
    theme: ThemeMode,
    font_size: u8,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let mut theme_buttons = Vec::new();
    for (index, (mode, key)) in THEME_CHOICES.into_iter().enumerate() {
        let selected = theme == mode;
        let label = t!(key, locale = locale).to_string();
        theme_buttons.push(choice_button(
            ("theme-choice", index),
            label,
            selected,
            cx.listener(move |this, _, _, cx| {
                this.set_theme_mode(mode, cx);
            }),
        ));
    }
    // 「跟随系统」目前映射到浅色，单独标一个预览徽标说明清楚。
    if theme == ThemeMode::System {
        theme_buttons.push(
            badge(
                tokens,
                BadgeTone::Warn,
                t!("theme_system_preview", locale = locale).to_string(),
            )
            .into_any_element(),
        );
    }

    let font_buttons = vec![
        choice_button(
            ("font-smaller", 0),
            format!("− {}", t!("font_smaller", locale = locale)),
            false,
            cx.listener(|this, _, _, cx| {
                this.adjust_font_size(-1);
                cx.notify();
            }),
        ),
        Button::new("font-size-value")
            .label(format!("{font_size} px"))
            .into_any_element(),
        choice_button(
            ("font-larger", 0),
            format!("+ {}", t!("font_larger", locale = locale)),
            false,
            cx.listener(|this, _, _, cx| {
                this.adjust_font_size(1);
                cx.notify();
            }),
        ),
    ];

    card(
        tokens,
        Some(
            t!("settings_appearance", locale = locale)
                .to_string()
                .into(),
        ),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_label(
                tokens,
                t!(
                    "theme_current",
                    locale = locale,
                    theme = theme_name(theme, locale)
                )
                .to_string(),
            ))
            .child(setting_row(
                tokens,
                t!(
                    "theme_setting",
                    locale = locale,
                    theme = theme_name(theme, locale)
                )
                .to_string(),
                Some(t!("theme_system_preview", locale = locale).to_string()),
                choice_group(tokens, tokens.accent, theme_buttons),
            ))
            .child(kv_row(
                tokens,
                t!("font_size", locale = locale, size = font_size).to_string(),
                t!(
                    "font_size_range",
                    locale = locale,
                    size = font_size,
                    min = FONT_SIZE_MIN,
                    max = FONT_SIZE_MAX
                )
                .to_string(),
            ))
            .child(setting_row(
                tokens,
                t!("font_size_hint", locale = locale).to_string(),
                None,
                choice_group(tokens, tokens.accent, font_buttons),
            ))
            .into_any_element(),
    )
    .into_any_element()
}

/// 「语言」：中文 / English 即点即换。
fn language_card(
    tokens: &Tokens,
    locale: &'static str,
    current: Language,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let mut buttons = Vec::new();
    for (index, choice) in LANGUAGE_CHOICES.into_iter().enumerate() {
        buttons.push(choice_button(
            ("language-choice", index),
            language_name(choice),
            choice == current,
            cx.listener(move |this, _, _, cx| {
                this.set_language_choice(choice, cx);
            }),
        ));
    }

    card(
        tokens,
        Some(t!("settings_language", locale = locale).to_string().into()),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_row(
                tokens,
                t!(
                    "language_current",
                    locale = locale,
                    language = language_name(current)
                )
                .to_string(),
                None,
                choice_group(tokens, tokens.accent, buttons),
            ))
            .child(kv_row(
                tokens,
                t!("settings_language_picker", locale = locale).to_string(),
                language_name(current),
            ))
            .into_any_element(),
    )
    .into_any_element()
}

/// 「数据」：数据目录展示、复制、恢复默认。
fn data_card(
    tokens: &Tokens,
    locale: &'static str,
    data_path: &str,
    cx: &mut gpui_kit::Context<JanusApp>,
) -> AnyElement {
    let copy_path = data_path.to_owned();
    let copy = Button::new("copy-data-path")
        .label(t!("copy_path", locale = locale).to_string())
        .outline()
        .on_click(cx.listener(move |_this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
        }));
    let reset = Button::new("reset-data-path")
        .label(t!("reset_data_path", locale = locale).to_string())
        .outline()
        .on_click(cx.listener(|this, _, _, cx| {
            this.reset_data_path();
            cx.notify();
        }));

    card(
        tokens,
        Some(t!("settings_data", locale = locale).to_string().into()),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kv_row(
                tokens,
                t!("data_path", locale = locale, path = data_path).to_string(),
                data_path,
            ))
            .child(setting_row(
                tokens,
                t!("data_reset_hint", locale = locale, path = data_path).to_string(),
                Some(t!("copy_path_hint", locale = locale).to_string()),
                choice_group(
                    tokens,
                    tokens.accent,
                    vec![copy.into_any_element(), reset.into_any_element()],
                ),
            ))
            .into_any_element(),
    )
    .into_any_element()
}

/// 「关于」：应用名、版本、当前后端。
fn about_card(tokens: &Tokens, locale: &'static str, mock: bool) -> AnyElement {
    let backend = if mock {
        t!("backend_mock", locale = locale).to_string()
    } else {
        t!("backend_hardware", locale = locale).to_string()
    };
    card(
        tokens,
        Some(t!("settings_about", locale = locale).to_string().into()),
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(kv_row(
                tokens,
                t!("settings_about_app", locale = locale).to_string(),
                t!("app_title", locale = locale).to_string(),
            ))
            .child(kv_row(
                tokens,
                t!("settings_about_version", locale = locale).to_string(),
                env!("CARGO_PKG_VERSION"),
            ))
            .child(kv_row(
                tokens,
                t!("settings_about_backend", locale = locale).to_string(),
                t!("backend_name", locale = locale, mode = backend).to_string(),
            ))
            .into_any_element(),
    )
    .into_any_element()
}

/// 常驻底部提示：偏好只在内存里，关闭窗口即恢复默认。
fn persistence_note(tokens: &Tokens, locale: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(badge(
            tokens,
            BadgeTone::Neutral,
            t!("settings_not_persisted_badge", locale = locale).to_string(),
        ))
        .child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(
                    t!("settings_not_persisted", locale = locale).to_string(),
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_size_bounds_match_the_settings_store() {
        let mut settings = janus_services::SettingsStore::default();

        settings.set_font_size(FONT_SIZE_MIN - 1);
        assert_eq!(settings.font_size(), FONT_SIZE_MIN);

        settings.set_font_size(FONT_SIZE_MAX + 1);
        assert_eq!(settings.font_size(), FONT_SIZE_MAX);
    }

    #[test]
    fn every_theme_has_a_choice_but_system_renders_light() {
        assert_eq!(THEME_CHOICES.len(), 3);
        assert_eq!(
            Tokens::for_theme(ThemeMode::System),
            Tokens::for_theme(ThemeMode::Light)
        );
    }

    #[test]
    fn language_choices_cover_both_locales() {
        assert_eq!(LANGUAGE_CHOICES.len(), 2);
        assert!(LANGUAGE_CHOICES.contains(&Language::English));
        assert!(LANGUAGE_CHOICES.contains(&Language::SimplifiedChinese));
    }
}
