//! User-reviewed, local-only feedback. GitHub receives just a fixed issue type.
use super::*;
use crate::runtime_log::{self, Recent};
use gpui_kit::component::Sizable as _;
use std::{cell::OnceCell, io::Write, path::Path};

const EMAIL: &str = "lzh175603@163.com";
const BUG: &str = "https://github.com/XiaoPb/janus/issues/new?title=%5BBug%5D%20";
const IDEA: &str = "https://github.com/XiaoPb/janus/issues/new?title=%5BFeature%5D%20";

#[derive(Default)]
pub(super) struct State {
    reveal: bool,
    omit_logs: bool,
    log: OnceCell<Recent>,
    saving: bool,
}

fn report(summary: &str, locale: &str, v: &Values, state: &State, recent: &Recent) -> String {
    let en = locale == "en";
    let w = |z, e| visual::word(en, z, e);
    let mut text = format!(
        "## {}\n- {summary} ({})\n- Locale: {locale}\n\n## {}\n- Theme: {:?}, density: {:?}, size: {}\n- Log: {}",
        w("环境", "Environment"),
        std::env::consts::ARCH,
        w("设置", "Settings"),
        v.theme_mode(),
        v.density,
        v.size,
        v.app_log_level.label()
    );
    if !state.omit_logs && !recent.lines.is_empty() {
        text.push_str(w("\n\n## 最近日志", "\n\n## Recent logs"));
        if state.reveal && !recent.filename.is_empty() {
            text.push_str("\nlog/app/");
            text.push_str(&recent.filename);
        }
        for line in &recent.lines {
            text.push('\n');
            text.push_str(line);
        }
    }
    text
}

fn write_report(path: &Path, text: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn save(app: &mut JanusApp, text: String, _en: bool, cx: &mut Context<'_, JanusApp>) {
    if app.preferences.feedback.saving {
        return;
    }
    let Some(dir) = crate::platform_paths::export_start_dir(
        app.preferences.state.applied.storage_root(),
        || Some(".".into()),
    ) else {
        settings_notice(
            app,
            crate::operation_notice::NoticeKind::Error,
            "无法选择保存位置",
            "Couldn't choose save location",
        );
        cx.notify();
        return;
    };
    let name = format!(
        "Janus-feedback-{}.txt",
        janus_core::time::local_now().strftime("%Y%m%d-%H%M%S")
    );
    let picker = cx.prompt_for_new_path(&dir, Some(&name));
    app.preferences.feedback.saving = true;
    app.preferences.transfer = None;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(mut path))) => Some(
                cx.background_spawn(async move {
                    if path.extension().is_none() {
                        path.set_extension("txt");
                    }
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
                        && write_report(&path, &text).is_ok()
                })
                .await,
            ),
            Ok(Ok(None)) => None,
            _ => Some(false),
        };
        let _ = this.update(cx, |app, cx| {
            let p = &mut app.preferences;
            if p.feedback.saving {
                p.feedback.saving = false;
                p.transfer = None;
                if let Some(ok) = result {
                    let (kind, zh, en_text) = if ok {
                        (
                            crate::operation_notice::NoticeKind::Success,
                            "反馈已保存",
                            "Feedback saved",
                        )
                    } else {
                        (
                            crate::operation_notice::NoticeKind::Error,
                            "反馈保存失败",
                            "Couldn't save feedback",
                        )
                    };
                    settings_notice(app, kind, zh, en_text);
                }
                cx.notify();
            }
        });
    })
    .detach();
}

#[inline(never)]
fn actions(
    p: &Preferences,
    locale: &'static str,
    text: String,
    cx: &mut Context<'_, JanusApp>,
) -> Div {
    let en = locale == "en";
    let w = |z, e| visual::word(en, z, e);
    let logs = p.state.applied.storage_root().map(runtime_log::directory);
    let copy = text.clone();
    div()
        .flex()
        .flex_wrap()
        .gap(px(space::SM))
        .child(
            regular_button(Button::new("feedback-bug"))
                .primary()
                .label(w("在 GitHub 上报告问题", "Report a bug on GitHub"))
                .on_click(cx.listener(|_, _, _, cx| cx.open_url(BUG))),
        )
        .child(
            regular_button(Button::new("feedback-idea"))
                .neutral_outline()
                .label(w("在 GitHub 上提建议", "Suggest a feature on GitHub"))
                .on_click(cx.listener(|_, _, _, cx| cx.open_url(IDEA))),
        )
        .child(
            regular_button(Button::new("copy-diagnostics"))
                .neutral_outline()
                .label(w("复制反馈内容", "Copy feedback"))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    app.preferences.transfer = Some(labels(locale, "prefs_copy_requested"));
                    cx.notify();
                })),
        )
        .child(
            regular_button(Button::new("feedback-save"))
                .neutral_outline()
                .label(w("保存为文本文件", "Save as text"))
                .disabled(p.feedback.saving)
                .on_click(cx.listener(move |app, _, _, cx| save(app, text.clone(), en, cx))),
        )
        .child(
            regular_button(Button::new("feedback-logs"))
                .neutral_outline()
                .label(w("显示日志文件", "Show log files"))
                .disabled(logs.is_none())
                .on_click(cx.listener(move |_, _, window, cx| {
                    let Some(path) = logs.clone() else { return };
                    let owner = folder_open::owner_window(window);
                    cx.spawn(async move |this, cx| {
                        if cx
                            .background_spawn(async move { folder_open::open(&path, owner) })
                            .await
                            .is_err()
                        {
                            let _ = this.update(cx, |app, cx| {
                                settings_notice(
                                    app,
                                    crate::operation_notice::NoticeKind::Error,
                                    "无法打开目录。",
                                    "Cannot open folder.",
                                );
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                })),
        )
}

#[inline(never)]
pub(super) fn panel(
    t: &Tokens,
    locale: &'static str,
    summary: String,
    p: &Preferences,
    cx: &mut Context<'_, JanusApp>,
) -> Div {
    let w = |z, e| visual::word(locale == "en", z, e);
    let s = &p.feedback;
    let recent = s.log.get_or_init(runtime_log::recent);
    let text = report(&summary, locale, &p.state.applied, s, recent);
    let options = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::MD))
        .child(
            Checkbox::new("feedback-hide")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .label(w("隐藏文件和文件夹名称", "Hide file and folder names"))
                .checked(!s.reveal)
                .on_change(cx.listener(|app, value: &bool, _, cx| {
                    app.preferences.feedback.reveal = !*value;
                    app.preferences.transfer = None;
                    cx.notify();
                })),
        )
        .child(
            Checkbox::new("feedback-recent")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .label(w("附上最近的日志", "Include recent logs"))
                .checked(!s.omit_logs)
                .on_change(cx.listener(|app, value: &bool, _, cx| {
                    app.preferences.feedback.omit_logs = !*value;
                    app.preferences.transfer = None;
                    cx.notify();
                })),
        )
        .child(div().flex_1())
        .child(
            regular_button(Button::new("feedback-refresh"))
                .neutral_outline()
                .label(w("刷新", "Refresh"))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.preferences.feedback.log.take();
                    app.preferences.transfer = None;
                    cx.notify();
                })),
        );
    let preview = div()
        .id("feedback-preview")
        .overflow_y_scroll()
        .flex_none()
        .h(px(control::FORM * 7.))
        .bg(crate::theme::glass::fill(
            *t,
            t.background,
            crate::theme::glass::Layer::Preview,
        ))
        .rounded(crate::ui::design::corner::MD)
        .p(px(space::MD))
        .text_sm()
        .text_color(rgb(t.ink))
        .child(text.clone());
    div()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .child(note(
            t,
            w(
                "反馈内容不会自动发送。",
                "Feedback is not sent automatically.",
            ),
        ))
        .child(options)
        .child(preview)
        .child(actions(p, locale, text, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(space::SM))
                .child(note(
                    t,
                    format!("{} {EMAIL}", w("也可以把问题发送到", "You can also email")),
                ))
                .child(
                    regular_button(Button::new("feedback-email"))
                        .neutral_outline()
                        .label(w("复制", "Copy"))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(EMAIL.to_owned()));
                            app.preferences.transfer = Some(labels(locale, "prefs_copy_requested"));
                            cx.notify();
                        })),
                ),
        )
        .children(p.transfer.map(|status| note(t, status)))
}

#[cfg(test)]
mod tests {
    use super::{BUG, IDEA, Recent, State, Values, report};
    #[test]
    fn feedback_destination_is_a_blank_issue_not_an_upload() {
        for url in [BUG, IDEA] {
            assert!(matches!(
                url.strip_prefix("https://github.com/XiaoPb/janus/issues/new?title="),
                Some("%5BBug%5D%20" | "%5BFeature%5D%20")
            ));
        }
    }
    #[test]
    fn feedback_never_shares_storage_root_or_hidden_filename() {
        let v = Values {
            path: "private-root".into(),
            ..Values::default()
        };
        let mut recent = Recent::default();
        recent.filename = "janus-001.log".into();
        recent.lines.push_back("Info application_started".into());
        let mut s = State::default();
        let render = |state: &State| report("janus", "en", &v, state, &recent);
        assert!(!render(&s).contains("janus-001"));
        assert!(render(&s).contains("application_started"));
        s.reveal = true;
        assert!(render(&s).contains("log/app/janus-001.log"));
        assert!(!render(&s).contains("private-root"));
        s.omit_logs = true;
        assert!(!render(&s).contains("application_started"));
    }
}
