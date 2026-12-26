use crate::ui::NeutralOutline as _;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Render, Role, ScrollHandle, StatefulInteractiveElement as _, Styled, Window,
    WindowControlArea, WindowOptions,
    base::{Scrollbar, ScrollbarMode},
    component::{
        Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        text::{MarkdownExtensions, TextView, TextViewState},
    },
    div,
    prelude::FluentBuilder as _,
    px, rgb, rgba,
};

use crate::{
    JanusApp,
    components::{
        app_icon::{Icon, IconId},
        brand_mark::BrandMark,
        title_bar::wordmark,
    },
    ui::{
        Tokens,
        design::{control, corner, shell, space},
        regular_button,
    },
};

// Bump only when a revised privacy policy needs a fresh acceptance.
const POLICY_VERSION: &[u8] = b"2026-12-21.1\n";
const RECEIPT: &str = "privacy-acceptance";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn check_path(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular receipt file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn accepted_at(dir: &Path) -> bool {
    if !dir.is_absolute() {
        return false;
    }
    let path = dir.join(RECEIPT);
    if !matches!(check_path(&path), Ok(true)) {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut bytes = [0; POLICY_VERSION.len() + 1];
    let mut len = 0;
    // Read one byte more than expected, so a valid prefix alone does not count.
    while len < bytes.len() {
        match file.read(&mut bytes[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    &bytes[..len] == POLICY_VERSION
}

pub(crate) fn accepted() -> bool {
    crate::platform_paths::config_dir().is_some_and(|dir| accepted_at(&dir))
}

fn save_at(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected absolute config directory",
        ));
    }
    fs::create_dir_all(dir)?;
    let destination = dir.join(RECEIPT);
    check_path(&destination)?;
    // A unique temporary file in the same directory keeps the replacement atomic.
    // Retry existing names rather than modifying an unexpected file.
    for _ in 0..32 {
        let nonce = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{RECEIPT}.{}.{}.tmp", std::process::id(), nonce));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file
            .write_all(POLICY_VERSION)
            .and_then(|()| file.sync_all());
        drop(file);
        let result = result
            .and_then(|()| check_path(&destination))
            .and_then(|_| fs::rename(&path, &destination));
        if result.is_err() {
            let _ = fs::remove_file(&path);
        }
        return result;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free receipt staging path",
    ))
}

const POLICY_ZH: &str = include_str!("../../../docs/store/privacy.md");
const POLICY_EN: &str = include_str!("../../../docs/store/privacy.en.md");
const POLICY_PANEL_WIDTH: f32 = shell::MIN_WINDOW_WIDTH - space::PAGE * 4.;
const POLICY_PANEL_INSET: f32 = shell::TITLE_ROW + space::MD;

type Resume = Box<dyn FnOnce(&mut App, AnyWindowHandle, Entity<PrivacyGate>)>;

pub(crate) struct PrivacyGate {
    en: bool,
    failed: bool,
    reader: [Entity<TextViewState>; 2],
    scroll: [ScrollHandle; 2],
    resume: Option<Resume>,
    active: Option<Entity<JanusApp>>,
}

impl PrivacyGate {
    pub(crate) fn enter(&mut self, workspace: Entity<JanusApp>, cx: &mut Context<Self>) {
        self.active = Some(workspace);
        cx.notify();
    }
}

pub(crate) fn open(
    cx: &mut App,
    mut options: WindowOptions,
    resume: impl FnOnce(&mut App, AnyWindowHandle, Entity<PrivacyGate>) + 'static,
) {
    // Even explicit hardware probes cannot run until the user sees this gate.
    options.show = true;
    options.focus = true;
    if let Some(titlebar) = &mut options.titlebar {
        titlebar.title = Some("Janus".into());
    }
    let opening = gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|cx| PrivacyGate {
            en: false,
            failed: false,
            reader: [
                cx.new(|cx| TextViewState::markdown(POLICY_ZH, cx)),
                cx.new(|cx| TextViewState::markdown(POLICY_EN, cx)),
            ],
            scroll: Default::default(),
            resume: Some(Box::new(resume)),
            active: None,
        })
    });
    cx.spawn(async move |cx| {
        if opening.await.is_ok() {
            cx.update(|cx| cx.activate(true));
        } else {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

// The background is a static main-window shell, not an initialized JanusApp.
// No focusable controls or workspace hotkeys exist behind the consent modal.
fn locked_shell(tokens: Tokens) -> impl IntoElement {
    let icons = [
        IconId::Home,
        IconId::Uart,
        IconId::Ble,
        IconId::Tcp,
        IconId::Plot,
        IconId::Settings,
    ];
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(rgb(tokens.background))
        .text_color(rgb(tokens.ink))
        .child(
            div()
                .flex()
                .items_center()
                .h(px(shell::TITLE_ROW))
                .window_control_area(WindowControlArea::Drag)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space::SM))
                        .pl(px(space::LG))
                        .child(BrandMark::Caption.render(px(control::ICON_COMPACT), tokens))
                        .child(wordmark(tokens.brand_wordmark)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .occlude()
                        .window_control_area(WindowControlArea::Close)
                        .w(px(shell::CAPTION_BUTTON_WIDTH))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconId::Close).size(px(control::INLINE_ICON))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .w(px(shell::RAIL_COMPACT_WIDTH))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(space::LG))
                        .pt(px(space::MD))
                        .children(icons.map(|icon| Icon::new(icon).size(px(control::NAV_ICON)))),
                )
                .child(
                    div()
                        .flex_1()
                        .mr(px(shell::FRAME_INSET))
                        .rounded(corner::LG)
                        .border_1()
                        .border_color(rgb(tokens.line))
                        .bg(rgb(tokens.surface)),
                ),
        )
        .child(div().h(px(shell::STATUS_HEIGHT)))
}

fn policy_reader(
    state: &Entity<TextViewState>,
    scroll: &ScrollHandle,
    en: bool,
) -> impl IntoElement {
    let view = div()
        .id(if en {
            "privacy-policy-en"
        } else {
            "privacy-policy-zh"
        })
        .size_full()
        .min_h_0()
        .pr(px(space::MD))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(
            TextView::new(state)
                .markdown_extensions(MarkdownExtensions::default().raw_html(false))
                // The whole policy is available offline. References stay visible
                // as text, not interactions that could leave a pending modal.
                .link(|_, _| None),
        );

    // A scrollbar is discoverable before the first scroll; the user may not
    // have a wheel. Keep its hit area separate from the selectable text.
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(view)
        .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
}

pub(crate) fn show_policy(en: bool, window: &mut Window, cx: &mut App) {
    let document = cx.new(|cx| TextViewState::markdown(if en { POLICY_EN } else { POLICY_ZH }, cx));
    let scroll = ScrollHandle::new();
    window.open_dialog(cx, move |dialog, window, _| {
        let viewport = window.viewport_size();
        dialog
            .title(if en { "Privacy policy" } else { "隐私说明" })
            .width(px(POLICY_PANEL_WIDTH).min(viewport.width - px(space::PAGE)))
            .content({
                let document = document.clone();
                let scroll = scroll.clone();
                move |content, window, _| {
                    content.child(
                        div()
                            .h(window.viewport_size().height * 0.55)
                            .flex()
                            .flex_col()
                            .child(policy_reader(&document, &scroll, en)),
                    )
                }
            })
    });
}

impl Render for PrivacyGate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(workspace) = &self.active {
            return workspace.clone().into_any_element();
        }

        let en = self.en;
        let tr = |zh, english| if en { english } else { zh };
        let tokens = Tokens::for_theme(crate::theme_for_appearance(window.appearance()));
        let pending = self.resume.is_none();
        div()
            .relative()
            .size_full()
            .child(locked_shell(tokens))
            .child(
                div()
                    .absolute()
                    .top(px(shell::TITLE_ROW))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .occlude()
                    .bg(rgba((tokens.overlay() << 8) | 0x66)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(POLICY_PANEL_INSET))
                    .bottom(px(space::XXL))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("privacy-consent")
                            .role(Role::Dialog)
                            .aria_label(tr("隐私说明", "Privacy policy"))
                            .w(px(POLICY_PANEL_WIDTH))
                            .min_h_0()
                            .occlude()
                            .border_1()
                            .border_color(rgb(tokens.line))
                            .rounded(corner::LG)
                            .bg(rgb(tokens.surface))
                            .text_color(rgb(tokens.ink))
                            .flex()
                            .flex_col()
                            .gap(px(space::MD))
                            .p(px(space::XXL))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        regular_button(Button::new("privacy-language").ghost())
                                            .label(tr("English", "简体中文"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.en = !this.en;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(policy_reader(&self.reader[usize::from(en)], &self.scroll[usize::from(en)], en))
                            .when(self.failed, |this| {
                                this.child(div().text_sm().text_color(rgb(tokens.danger)).child(tr(
                                    "无法保存同意记录。请检查配置目录的写入权限后重试。",
                                    "Could not save your choice. Check that the configuration folder is writable, then try again.",
                                )))
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(space::MD))
                                    .child(
                                        regular_button(Button::new("privacy-decline").neutral_outline())
                                            .label(tr("不同意并退出", "Decline and exit"))
                                            .disabled(pending)
                                            .on_click(|_, _, cx| cx.quit()),
                                    )
                                    .child(
                                        regular_button(Button::new("privacy-accept").primary())
                                            .label(tr("同意并继续", "Agree and continue"))
                                            .disabled(pending)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                if this.resume.is_none() {
                                                    return;
                                                }
                                                if !crate::platform_paths::config_dir().is_some_and(|dir| save_at(&dir).is_ok()) {
                                                    this.failed = true;
                                                    cx.notify();
                                                    return;
                                                }
                                                this.failed = false;
                                                if let Some(resume) = this.resume.take() {
                                                    let handle = window.window_handle();
                                                    let gate = cx.entity();
                                                    cx.defer(move |cx| resume(cx, handle, gate));
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_complete_local_policy_in_both_languages() {
        for policy in [POLICY_ZH, POLICY_EN] {
            assert!(policy.starts_with("# Janus"));
            assert!(policy.matches("\n## ").count() >= 4);
            assert!(policy.contains("lzh175603@163.com"));
        }
    }

    #[test]
    fn previous_policy_requires_fresh_acceptance_before_network_use() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(RECEIPT), b"2026-12-18.1\n").unwrap();
        assert!(!accepted_at(dir.path()));
        save_at(dir.path()).unwrap();
        assert!(accepted_at(dir.path()));
    }

    #[test]
    fn only_the_exact_current_receipt_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECEIPT);
        assert!(!accepted_at(dir.path()));
        for bad in [
            &b""[..],
            &b"2026-12-17.1\n"[..],
            &b"bad\xff"[..],
            &b"2026-12-18.1\nmore"[..],
        ] {
            fs::write(&path, bad).unwrap();
            assert!(!accepted_at(dir.path()));
        }
        save_at(dir.path()).unwrap();
        assert!(accepted_at(dir.path()));
        assert_eq!(fs::read(path).unwrap(), POLICY_VERSION);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn directory_collisions_and_relative_paths_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let non_file = dir.path().join(RECEIPT);
        fs::create_dir(&non_file).unwrap();
        assert!(!accepted_at(dir.path()));
        assert!(save_at(dir.path()).is_err());
        assert!(non_file.is_dir());
        assert!(!accepted_at(Path::new(".")));
        assert!(save_at(Path::new(".")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_receipt_is_neither_read_nor_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::write(&target, POLICY_VERSION).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(RECEIPT)).unwrap();
        assert!(!accepted_at(dir.path()));
        assert!(save_at(dir.path()).is_err());
        assert_eq!(fs::read(target).unwrap(), POLICY_VERSION);
    }
}
