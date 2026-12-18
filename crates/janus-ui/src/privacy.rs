use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, IntoElement, ParentElement, Render,
    Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
    component::{
        Disableable as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::ui::{Tokens, design::space, regular_button};

// Bump only when a revised privacy policy needs a fresh acceptance.
const POLICY_VERSION: &[u8] = b"2026-12-18.1\n";
const RECEIPT: &str = "privacy-acceptance";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn policy_url(locale: &str) -> &'static str {
    if locale == "en" || locale.starts_with("en-") {
        "https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.en.md"
    } else {
        "https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.md"
    }
}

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

type Resume = Box<dyn FnOnce(&mut App, AnyWindowHandle)>;

struct PrivacyGate {
    en: bool,
    failed: bool,
    resume: Option<Resume>,
}

pub(crate) fn open(cx: &mut App, resume: impl FnOnce(&mut App, AnyWindowHandle) + 'static) {
    let bounds = Bounds::centered(None, size(px(576.), px(360.)), cx);
    let opening = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(480.), px(360.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Janus".into()),
                ..Default::default()
            }),
            focus: true,
            ..Default::default()
        },
        cx,
        move |_, cx| {
            cx.new(|_| PrivacyGate {
                en: false,
                failed: false,
                resume: Some(Box::new(resume)),
            })
        },
    );
    cx.spawn(async move |cx| {
        if opening.await.is_ok() {
            cx.update(|cx| cx.activate(true));
        } else {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

impl Render for PrivacyGate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let en = self.en;
        let tr = |zh, english| if en { english } else { zh };
        let tokens = Tokens::for_theme(crate::theme_for_appearance(window.appearance()));
        let pending = self.resume.is_none();
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(space::LG))
            .p(px(space::PAGE))
            .bg(rgb(tokens.surface))
            .text_color(rgb(tokens.ink))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().child(tr("隐私与数据", "Privacy and data")))
                    .child(
                        regular_button(Button::new("privacy-language").ghost())
                            .label(tr("English", "简体中文"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.en = !this.en;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_sm().child(tr(
                "Janus 在本机处理设备数据，不会自动上传给开发者。你主动连接的设备、服务或授权的本机 MCP 客户端，可能接收你发送或授权访问的数据。继续不会授予 MCP 权限，也不会开启录制、共享或自动更新。",
                "Janus processes device data locally and does not automatically upload it to the developer. Devices, services, or local MCP clients you authorize may receive data you send or grant access to. Continuing does not grant MCP access or enable recording, sharing, or automatic updates.",
            )))
            .child(
                div().child(
                    regular_button(Button::new("privacy-policy").outline())
                        .label(tr("查看隐私声明", "Read privacy policy"))
                        .on_click(move |_, _, cx| cx.open_url(policy_url(if en { "en" } else { "zh-CN" }))),
                ),
            )
            .when(self.failed, |this| {
                this.child(div().text_sm().text_color(rgb(tokens.danger)).child(tr(
                    "无法保存同意记录。请检查配置目录的写入权限后重试。",
                    "Could not save your choice. Check that the configuration folder is writable, then try again.",
                )))
            })
            .child(
                div()
                    .flex()
                    .gap(px(space::MD))
                    .child(div().flex_1().child(
                        regular_button(Button::new("privacy-decline").outline())
                            .w_full()
                            .label(tr("不同意并退出", "Decline and exit")).disabled(pending)
                            .on_click(|_, _, cx| cx.quit()),
                    ))
                    .child(div().flex_1().child(
                        regular_button(Button::new("privacy-accept").primary())
                            .w_full()
                            .label(tr("同意并继续", "Agree and continue")).disabled(pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if pending || this.resume.is_none() {
                                    return;
                                }
                                if !crate::platform_paths::config_dir().is_some_and(|dir| save_at(&dir).is_ok()) {
                                    this.failed = true;
                                    cx.notify();
                                    return;
                                }
                                this.failed = false;
                                if let Some(resume) = this.resume.take() {
                                    let gate = window.window_handle();
                                    cx.defer(move |cx| resume(cx, gate));
                                }
                                cx.notify();
                            })),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
