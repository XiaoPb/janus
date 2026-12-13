//! One persistent settings tab. Changes are staged until explicitly applied.
mod preferences;
mod sharing;
mod storage;
use super::PageContext;
use crate::{
    JanusApp, Route,
    ui::{Tokens, card, kv_row},
};
use gpui_kit::{
    base::{
        Disableable,
        input::{InputEvent, InputState},
    },
    component::{
        button::{Button, ButtonVariants},
        input::Input,
    },
    *,
};
use janus_services::{Language as AppLanguage, ThemeMode};
use preferences::{Drafts, MemoryOnly, SECTIONS, Section, Section::*, Values, diagnostic};

#[derive(Default)]
pub struct Preferences {
    state: Drafts,
    revision: u64,
    path: Option<Entity<InputState>>,
    advanced: bool,
    summary: bool,
    transfer: Option<&'static str>,
    license: bool,
    sharing: sharing::Preview,
}
impl Values {
    pub fn theme_mode(&self) -> ThemeMode {
        match self.theme {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }
    pub fn language(&self) -> AppLanguage {
        if self.english {
            AppLanguage::English
        } else {
            AppLanguage::SimplifiedChinese
        }
    }
    pub fn accent_rgb(&self) -> u32 {
        [0x1265d7, 0x00765f, 0x7248c7, 0xb34d06][self.accent]
    }
}
impl Preferences {
    pub fn load_local() -> Self {
        let mut prefs = Self::default();
        match storage::location().and_then(|path| storage::read(&path)) {
            Ok(Some(snap)) => {
                prefs.revision = snap.revision;
                prefs.state.draft = snap.values.clone();
                prefs.state.applied = snap.values;
            }
            Ok(None) => {}
            Err(msg) => prefs.state.note = Some(msg),
        }
        prefs
    }

    pub fn applied(&self) -> &Values {
        &self.state.applied
    }
    pub(crate) fn smoke_select_category(&mut self, index: usize) -> bool {
        let Some(section) = SECTIONS.get(index) else {
            return false;
        };
        self.state.section = *section;
        self.sharing.open = *section == Storage;
        true
    }
}

fn change(
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &mut Context<JanusApp>,
    f: impl Fn(&mut Values) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .outline()
        .on_click(cx.listener(move |this, _, _, cx| {
            let state = &mut this.preferences.state;
            f(&mut state.draft);
            state.note = None;
            cx.notify();
        }))
}
fn select(this: &mut JanusApp, section: Section, cx: &mut Context<JanusApp>) {
    this.preferences.state.section = section;
    this.preferences.state.note = None;
    cx.notify();
}
fn apply(this: &mut JanusApp, cx: &mut Context<JanusApp>, persist: bool) {
    let p = &mut this.preferences;
    let s = &mut p.state;
    let dirty = s.dirty(s.section);
    let result = if persist {
        storage::location().and_then(|path| {
            let mut store = storage::LocalStore {
                path,
                revision: p.revision,
            };
            if dirty {
                s.apply(&mut store)?
            } else {
                store.save(&s.applied)?
            }
            p.revision = store.revision;
            Ok(())
        })
    } else {
        s.apply(&mut MemoryOnly)
    };
    if let Err(e) = result {
        s.note = Some(e);
        cx.notify();
        return;
    }
    s.note = Some(if persist {
        "已保存生效设置。其他分类的草稿未提交。"
    } else {
        "已应用于当前进程，未写入磁盘。"
    });
    if !dirty {
        cx.notify();
        return;
    }
    let v = s.applied.clone();
    match s.section {
        Appearance => {
            this.service.settings_mut().set_font_size(v.size);
            this.set_theme_mode(
                [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark][v.theme],
                cx,
            );
        }
        Language => this.set_language_choice(
            if v.english {
                AppLanguage::English
            } else {
                AppLanguage::SimplifiedChinese
            },
            cx,
        ),
        Storage => this.service.settings_mut().set_data_path(v.path),
        _ => {}
    }
    cx.notify();
}
fn editor(this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>) {
    let value = this.preferences.state.draft.path.clone();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
    cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
        if matches!(event, InputEvent::Change) && this.preferences.path.as_ref() == Some(input) {
            this.preferences.state.draft.path = input.read(cx).value().to_string();
            this.preferences.state.note = None;
            cx.notify();
        }
    })
    .detach();
    this.preferences.path = Some(input);
    cx.notify();
}
fn row(t: &Tokens, title: &'static str, controls: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .py_1()
        .border_b_1()
        .border_color(rgb(t.line))
        .child(div().text_sm().child(title))
        .child(controls)
}
fn note(t: &Tokens, s: impl Into<SharedString>) -> Div {
    let text: SharedString = s.into();
    div().text_sm().text_color(rgb(t.ink_muted)).child(text)
}
// GPUI builders allocate sizeable temporaries in an unoptimized Windows
// build. Keep the eight independent branches out of the shell's stack frame.
#[inline(never)]
fn render_section(f: impl FnOnce() -> Div) -> Div {
    f()
}

fn labels(locale: &str, key: &'static str) -> &'static str {
    match rust_i18n::t!(key, locale = locale) {
        std::borrow::Cow::Borrowed(label) => label,
        std::borrow::Cow::Owned(_) => "—",
    }
}

#[cfg(test)]
mod localization_tests {
    use super::labels;
    #[test]
    fn settings_has_both_locales_for_all_static_control_labels() {
        let source = include_str!("../../../../locales/zh-CN.yml");
        let english = include_str!("../../../../locales/en.yml");
        let keys = |source: &'static str| {
            source
                .lines()
                .filter_map(|line| {
                    let (key, _) = line.split_once(": ")?;
                    key.starts_with("prefs_").then_some(key)
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        let expected = keys(source);
        assert!(expected.len() >= 100);
        assert_eq!(expected, keys(english));
        for key in expected {
            for locale in ["zh-CN", "en"] {
                let label = labels(locale, key);
                assert!(
                    !label.is_empty() && label != "—" && label != key,
                    "{locale} {key}"
                );
            }
        }
    }
}

pub fn render(context: &PageContext<'_>, cx: &mut Context<JanusApp>) -> AnyElement {
    let locale = context.locale();
    let l = move |key: &'static str| labels(locale, key);
    let t = &Tokens::for_theme(context.theme);
    let prefs = context.preferences;
    let state = &prefs.state;
    let v = &state.draft;
    let section = state.section;
    let mut nav = div().flex().flex_col().gap_1().w(px(154.)).flex_shrink_0();
    for (i, s) in SECTIONS.into_iter().enumerate() {
        let label = format!(
            "{}{}",
            l(s.label_key()),
            if state.dirty(s) { " •" } else { "" }
        );
        let b = Button::new(("preference", i))
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| select(this, s, cx)));
        nav = nav.child(if section == s { b.primary() } else { b.ghost() });
    }
    let mut body = div().flex().flex_col().gap_2();
    let mut head = div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_xl().child(l(section.label_key())));
    let editable = !matches!(section, About | Shortcuts);
    if editable {
        head = head.child(
            Button::new("reset-section")
                .label(l("prefs_reset_this_section"))
                .outline()
                .on_click(cx.listener(|this, _, _, cx| {
                    let p = &mut this.preferences;
                    p.state.reset();
                    if p.state.section == Storage {
                        p.path = None
                    }
                    cx.notify();
                })),
        );
    }
    macro_rules! cycle{($field:ident,$title:expr,[$($val:expr),+])=>{{
 let items=[$($val),+];let n=items.len();
 body=body.child(row(t,$title,change(stringify!($field),format!("{}  ›",items[v.$field]),cx,move|d|d.$field=(d.$field+1)%n)));
 }}}
    macro_rules! pair {
        ($field:ident,$title:expr,$on:expr,$off:expr) => {{
            body = body.child(row(
                t,
                $title,
                change(
                    stringify!($field),
                    if v.$field { $on } else { $off },
                    cx,
                    |d| d.$field = !d.$field,
                ),
            ));
        }};
    }
    macro_rules! step {
        ($field:ident,$title:expr,$min:expr,$max:expr,$step:expr) => {{
            let a = change(concat!(stringify!($field), "-"), "−", cx, |d| {
                d.$field = d.$field.saturating_sub($step).max($min)
            })
            .disabled(v.$field <= $min);
            let b = change(concat!(stringify!($field), "+"), "+", cx, |d| {
                d.$field = d.$field.saturating_add($step).min($max)
            })
            .disabled(v.$field >= $max);
            body = body.child(row(
                t,
                $title,
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(a)
                    .child(v.$field.to_string())
                    .child(b),
            ));
        }};
    }
    let body = match section {
        Appearance => render_section(|| {
            let mut preview = div().flex().gap_2();
            for (i, title) in [l("prefs_system"), l("prefs_light"), l("prefs_dark")]
                .into_iter()
                .enumerate()
            {
                let dark = i == 2 || (i == 0 && context.theme == ThemeMode::Dark);
                let b = Button::new(("scheme", i))
                    .label(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preferences.state.draft.theme = i;
                        this.preferences.state.note = None;
                        cx.notify()
                    }));
                preview = preview.child(
                    div()
                        .flex_1()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(if dark { 0x202935 } else { 0xeff3f9 }))
                        .child(
                            div()
                                .h(px(5.))
                                .rounded_md()
                                .mb_2()
                                .bg(rgb([0x1265d7, 0x00765f, 0x7248c7, 0xb34d06][v.accent])),
                        )
                        .child(if i == v.theme {
                            b.primary()
                        } else {
                            b.outline()
                        }),
                );
            }
            body = body.child(preview);
            cycle!(
                accent,
                l("prefs_accent_color"),
                [
                    l("prefs_blue"),
                    l("prefs_teal"),
                    l("prefs_violet"),
                    l("prefs_amber")
                ]
            );
            step!(size, l("prefs_interface_font_size_px"), 10, 24, 1);
            pair!(
                compact,
                l("prefs_density"),
                l("prefs_compact"),
                l("prefs_comfortable")
            );
            body = body
                .child(
                    div()
                        .text_size(px(v.size as f32))
                        .child(l("prefs_janus_012345_font_preview")),
                )
                .child(
                    Button::new("advanced-theme")
                        .label(if prefs.advanced {
                            l("prefs_hide_theme_and_material")
                        } else {
                            l("prefs_theme_and_material")
                        })
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preferences.advanced = !this.preferences.advanced;
                            cx.notify()
                        })),
                );
            if prefs.advanced {
                cycle!(
                    material,
                    l("prefs_material"),
                    [l("prefs_solid"), "Mica", "Acrylic"]
                );
                pair!(
                    reduce,
                    l("prefs_reduce_motion"),
                    l("prefs_on"),
                    l("prefs_off")
                );
                pair!(
                    contrast,
                    l("prefs_high_contrast"),
                    l("prefs_on"),
                    l("prefs_off")
                );
                body = body.child(note(
                    t,
                    "当前使用纯色回退。强调色、密度和辅助选项仅保留预览偏好。",
                ));
            }
            body
        }),
        Language => render_section(|| {
            pair!(
                english,
                l("prefs_display_language"),
                "English",
                l("prefs_simplified_chinese")
            );
            pair!(utc, l("prefs_time_zone"), "UTC", l("prefs_local"));
            pair!(slash, l("prefs_date_format"), "YYYY/MM/DD", "YYYY-MM-DD");
            pair!(
                twelve,
                l("prefs_clock"),
                l("prefs_12_hour"),
                l("prefs_24_hour")
            );
            pair!(
                millis,
                l("prefs_precision"),
                l("prefs_milliseconds"),
                l("prefs_seconds")
            );
            body = body
                .child(kv_row(
                    t,
                    if v.english {
                        "Format preview"
                    } else {
                        l("prefs_format_preview")
                    },
                    v.example(),
                ))
                .child(note(
                    t,
                    l("prefs_display_only_capture_timestamps_and_source_files_stay_unchanged"),
                ));
            body
        }),
        Terminal => render_section(|| {
            cycle!(
                font,
                l("prefs_monospace_font"),
                ["Cascadia Mono", "Consolas", l("prefs_system_monospace")]
            );
            step!(terminal_size, l("prefs_terminal_font_size_px"), 10, 24, 1);
            pair!(hex, l("prefs_display_format"), "HEX", l("prefs_text"));
            cycle!(
                ending,
                l("prefs_text_send_line_ending"),
                ["LF", "CRLF", l("prefs_none")]
            );
            pair!(
                timestamp,
                l("prefs_timestamps"),
                l("prefs_show"),
                l("prefs_hide")
            );
            pair!(wrap, l("prefs_wrap_lines"), l("prefs_on"), l("prefs_off"));
            pair!(
                scroll,
                l("prefs_auto_scroll"),
                l("prefs_on"),
                l("prefs_off")
            );
            body = body.child(note(
                    t,
                    l("prefs_defaults_for_new_sessions_only_font_falls_back_to_system_monospace_wrapping_never_changes_sent_bytes"),
                ));
            body
        }),
        Connection => render_section(|| {
            body = body.child(row(
                t,
                l("prefs_uart_baud_rate"),
                change("baud", v.baud.to_string(), cx, |d| {
                    d.baud = match d.baud {
                        115200 => 230400,
                        230400 => 9600,
                        _ => 115200,
                    }
                }),
            ));
            cycle!(frame, l("prefs_data_parity_stop"), ["8N1", "8E1", "8O1"]);
            cycle!(
                flow,
                l("prefs_flow_control"),
                [l("prefs_none"), "RTS/CTS", "XON/XOFF"]
            );
            step!(ble, l("prefs_ble_scan_sec"), 1, 60, 1);
            step!(tcp, l("prefs_tcp_timeout_sec"), 1, 120, 1);
            step!(mqtt, l("prefs_mqtt_keep_alive_sec"), 5, 600, 5);
            body = body.child(note(
                t,
                l("prefs_existing_connections_are_unchanged_credentials_are_not_saved"),
            ));
            body
        }),
        Plot => render_section(|| {
            pair!(
                header,
                l("prefs_csv_header"),
                l("prefs_present"),
                l("prefs_none")
            );
            step!(skip, l("prefs_skip_rows"), 0, 10000, 1);
            pair!(
                stats,
                l("prefs_show_statistics"),
                l("prefs_on"),
                l("prefs_off")
            );
            pair!(
                linked,
                l("prefs_x_viewports"),
                l("prefs_linked"),
                l("prefs_independent")
            );
            step!(window, l("prefs_live_window_sec"), 1, 3600, 1);
            body = body.child(note(
                    t,
                    l("prefs_for_new_plots_and_import_previews_existing_column_selections_offsets_and_views_are_unchanged"),
                ));
            body
        }),
        Storage => render_section(|| {
            body = body.child(if let Some(input) = prefs.path.as_ref() {
                row(
                    t,
                    l("prefs_recording_folder"),
                    div()
                        .w(px(330.))
                        .child(Input::new(input).aria_label(l("prefs_recording_folder"))),
                )
            } else {
                row(
                    t,
                    l("prefs_recording_folder"),
                    Button::new("path")
                        .label(v.path.clone())
                        .outline()
                        .on_click(cx.listener(|this, _, window, cx| editor(this, window, cx))),
                )
            });
            step!(lines, l("prefs_display_budget_lines"), 500, 100000, 500);
            step!(mib, l("prefs_segment_size_mib"), 16, 1024, 16);
            pair!(
                raw,
                l("prefs_raw_binary"),
                l("prefs_preselected"),
                l("prefs_not_preselected")
            );
            pair!(
                text,
                l("prefs_utf_8_text"),
                l("prefs_preselected"),
                l("prefs_not_preselected")
            );
            body = body.child(note(
                    t,
                    l("prefs_the_recording_directory_format_is_checked_without_accessing_it_preselecting_does_not_start_or_move_recordings"),
                ));
            body.child(sharing::panel(t, &prefs.sharing, cx))
        }),
        Shortcuts => render_section(|| {
            for (key, action) in [
                ("Enter", l("prefs_terminal_submit_single_line")),
                ("Shift + Enter", l("prefs_terminal_insert_a_newline")),
                (l("prefs_shift_drag"), l("prefs_plot_measure_a_range")),
                ("Ctrl + Z", l("prefs_plot_undo_viewport")),
                ("Esc", l("prefs_dialog_cancel")),
            ] {
                body = body.child(kv_row(t, key, action));
            }
            body = body.child(note(
                    t,
                    l("prefs_read_only_shortcut_reference_input_composition_and_dialogs_take_precedence"),
                ));
            body
        }),
        About => render_section(|| {
            let summary = diagnostic(
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                context.mock(),
            );
            body = body
                .child(kv_row(t, "Janus", summary.clone()))
                .child(kv_row(
                    t,
                    l("prefs_update_service"),
                    l("prefs_unavailable_latest_version_not_checked"),
                ))
                .child(kv_row(
                    t,
                    l("prefs_settings_file"),
                    if prefs.revision == 0 {
                        l("prefs_not_yet_loaded_or_saved").to_owned()
                    } else {
                        format!(
                            "{} {}",
                            l("prefs_local_preferences_revision"),
                            prefs.revision
                        )
                    },
                ))
                .child(
                    Button::new("about-data")
                        .label(l("prefs_view_recording_folder"))
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| select(this, Storage, cx))),
                )
                .child(
                    Button::new("home")
                        .label(l("prefs_open_welcome_page"))
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.goto(Route::Home);
                            cx.notify()
                        })),
                )
                .child(
                    Button::new("diagnostics")
                        .label(l("prefs_diagnostics_summary"))
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preferences.summary = !this.preferences.summary;
                            this.preferences.transfer = None;
                            cx.notify()
                        })),
                );
            if prefs.summary {
                body = body
                        .child(note(t, summary.clone()))
                        .child(note(
                            t,
                            l("prefs_the_summary_is_handed_to_the_system_clipboard_only_when_you_click_nothing_is_sent"),
                        ))
                        .child(
                            Button::new("copy-diagnostics")
                                .label(l("prefs_copy_diagnostics_summary"))
                                .outline()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // This is a user-initiated write, not part of startup,
                                    // render smoke, or the in-memory diagnostics tests.
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        summary.clone(),
                                    ));
                                    this.preferences.transfer = Some(l("prefs_copy_requested"));
                                    cx.notify();
                                })),
                        );
                if let Some(status) = prefs.transfer {
                    body = body.child(note(t, status));
                }
            }
            body = body.child(
                Button::new("license")
                    .label(l("prefs_apache_2_0_view_license"))
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preferences.license = !this.preferences.license;
                        cx.notify()
                    })),
            );
            if prefs.license {
                body = body.child(note(t, include_str!("../../../../LICENSE")));
            }
            body
        }),
    };
    let mut content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .child(head)
        .child(card(t, None, body.into_any_element()));
    if editable {
        let dirty = state.dirty(section);
        let result = state.draft.validate(section);
        let message = result.err().or(state.note).unwrap_or(if dirty {
            l("prefs_this_section_has_unapplied_changes")
        } else {
            l("prefs_apply_for_this_run_only_saving_commits_this_section_and_stores_all_applied_values")
        });
        content = content.child(note(t, message)).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("discard")
                        .label(l("prefs_discard_changes"))
                        .outline()
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let p = &mut this.preferences;
                            p.state.discard();
                            if p.state.section == Storage {
                                p.path = None
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("save-prefs")
                        .label(l("prefs_save_locally"))
                        .outline()
                        .disabled(result.is_err())
                        .on_click(cx.listener(|this, _, _, cx| apply(this, cx, true))),
                )
                .child(
                    Button::new("apply")
                        .label(l("prefs_apply"))
                        .primary()
                        .disabled(!dirty || result.is_err())
                        .on_click(cx.listener(|this, _, _, cx| apply(this, cx, false))),
                ),
        );
    }
    div()
        .flex()
        .gap_4()
        .items_start()
        .child(nav)
        .child(content)
        .into_any_element()
}
