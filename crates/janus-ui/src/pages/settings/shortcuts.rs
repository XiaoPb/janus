//! Read-only reference: describe existing handlers, never register shortcuts here.
use super::*;

type Entry = (&'static str, &'static str);
const SCOPE: &[(&str, &[Entry])] = &[
    (
        "prefs_keys_navigation",
        &[
            ("Ctrl + K", "prefs_keys_search"),
            ("Ctrl + Tab", "prefs_keys_next_tab"),
            ("Ctrl + Shift + Tab", "prefs_keys_previous_tab"),
            ("← / →", "prefs_keys_tab_focus"),
            ("Ctrl + F4", "prefs_keys_close"),
            ("Esc", "prefs_keys_dismiss"),
        ],
    ),
    (
        "prefs_keys_terminal",
        &[
            ("Enter", "prefs_keys_send"),
            ("Shift + Enter", "prefs_keys_newline"),
        ],
    ),
    (
        "prefs_keys_plot",
        &[
            ("↑ / ↓", "prefs_keys_offset"),
            ("Shift + ↑ / ↓", "prefs_keys_offset_large"),
            ("prefs_shift_drag", "prefs_keys_measure"),
            ("Ctrl + Z", "prefs_keys_undo"),
        ],
    ),
];

fn key_name(locale: &str, key: &'static str) -> &'static str {
    if key == "prefs_shift_drag" {
        labels(locale, key)
    } else {
        key
    }
}

pub(super) fn reference(t: &Tokens, locale: &str) -> Div {
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .pb_4()
        .child(visual::help(t, labels(locale, "prefs_keys_read_only")));
    for &(group, entries) in SCOPE {
        body = body.child(visual::caption(labels(locale, group)).pt_1());
        let mut section = Vec::new();
        for &(key, action) in entries {
            section.push(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .flex_none()
                    .min_h(px(53.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgba((t.ink_muted << 8) | 0x50))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(145.))
                            .child(visual::caption(labels(locale, action))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(t.surface_hover))
                            .border_1()
                            .border_color(rgb(t.line))
                            .text_size(gpui_kit::rems(12. / 14.))
                            .child(key_name(locale, key)),
                    ),
            );
        }
        body = body.child(visual::rows(t, section));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{SCOPE, key_name, labels};

    #[test]
    fn documented_shortcuts_are_distinct_bilingual_and_scoped() {
        let mut keys = std::collections::HashSet::new();
        for &(group, rows) in SCOPE {
            assert_ne!(labels("en", group), labels("zh-CN", group));
            for &(key, action) in rows {
                assert!(keys.insert(key));
                assert_ne!(labels("en", action), labels("zh-CN", action));
                assert!(!key_name("en", key).starts_with("prefs_"));
                assert!(!key_name("zh-CN", key).starts_with("prefs_"));
            }
        }
        for key in [
            "Ctrl + K",
            "Ctrl + Shift + Tab",
            "← / →",
            "Shift + Enter",
            "↑ / ↓",
        ] {
            assert!(keys.contains(key));
        }
        // The composer sends on plain Enter; there is no dedicated Ctrl+Enter action.
        assert!(!keys.contains("Ctrl + Enter"));
        assert!(labels("en", "prefs_keys_tab_focus").contains("focus"));
        assert!(labels("en", "prefs_keys_send").contains("IME"));
        assert!(labels("en", "prefs_keys_close").contains("pinned"));
    }
}
