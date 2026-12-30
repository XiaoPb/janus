//! Windows UI lifecycle for a foreground owner of a resident local MCP listener.
use crate::{
    JanusApp, Language,
    mcp_tray_windows::{Tray, TrayEvent},
};
use crate::{
    theme::glass,
    ui::{
        Tokens,
        design::{self, shell, space},
        regular_button,
    },
};
use gpui_kit::{AnyWindowHandle, App, Context, WeakEntity, Window};
use gpui_kit::{
    ParentElement, Styled,
    component::{
        WindowExt,
        button::{Button, ButtonVariants as _},
    },
    div, px, rgb,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, rc::Rc};
use tokio::sync::oneshot;
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, SW_SHOW, ShowWindow},
};

#[derive(Default)]
pub(crate) struct State {
    asking: bool,
    tray: Option<Tray>,
    hidden_children: Vec<AnyWindowHandle>,
}

impl State {
    pub(crate) fn hidden(&self) -> bool {
        self.tray.is_some()
    }
}

pub(crate) fn install(window: &mut Window, cx: &App, app: WeakEntity<JanusApp>) {
    window.on_window_should_close(cx, move |window, cx| {
        app.update(cx, |app, cx| app.request_primary_close(window, cx))
            .unwrap_or(true)
    });
}

fn child_visibility(handle: AnyWindowHandle, cx: &mut App, visible: bool) -> bool {
    handle
        .update(cx, |_, window, _| {
            let Ok(raw) = HasWindowHandle::window_handle(window) else {
                return false;
            };
            let RawWindowHandle::Win32(raw) = raw.as_raw() else {
                return false;
            };
            let hwnd = HWND(raw.hwnd.get() as *mut _);
            // Handles are used only while the corresponding GPUI window is retained.
            unsafe {
                if visible {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    true
                } else if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    !IsWindowVisible(hwnd).as_bool()
                } else {
                    false
                }
            }
        })
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseChoice {
    Cancel,
    Exit,
    Tray,
}

fn close_dialog(
    window: &mut Window,
    cx: &mut App,
    t: Tokens,
    en: bool,
    unavailable: bool,
) -> oneshot::Receiver<CloseChoice> {
    let (sender, receiver) = oneshot::channel();
    let pending = Rc::new(RefCell::new(Some(sender)));
    let (title, detail) = match (unavailable, en) {
        (false, true) => (
            "Close Janus?",
            "Keep Janus in the system tray to leave local MCP running.",
        ),
        (false, false) => ("关闭 Janus？", "收起到系统托盘后，本机 MCP 仍保持运行。"),
        (true, true) => (
            "System tray unavailable",
            "Janus is still open; local MCP has not been stopped.",
        ),
        (true, false) => ("系统托盘不可用", "Janus 窗口仍打开，本机 MCP 未停止。"),
    };
    window.open_dialog(cx, move |dialog, window, _| {
        let material = glass::Glass::overlay(window);
        let cancel = pending.clone();
        let action = |id: &'static str, label: &'static str, choice| {
            let pending = pending.clone();
            let button = regular_button(Button::new(id)).label(label);
            let button = match choice {
                CloseChoice::Exit => button.danger(),
                CloseChoice::Tray => button.primary(),
                CloseChoice::Cancel => button,
            };
            button.on_click(move |_, window, cx| {
                // Take before dismissal: on_close may run synchronously.
                let sender = pending.borrow_mut().take();
                if let Some(sender) = sender {
                    window.close_dialog(cx);
                    let _ = sender.send(choice);
                }
            })
        };
        let footer = material.scope(t, 0, || {
            let row = div().flex().flex_wrap().justify_end().gap(px(space::SM));
            if unavailable {
                row.child(action(
                    "tray-ok",
                    if en { "OK" } else { "确定" },
                    CloseChoice::Cancel,
                ))
            } else {
                row.child(action(
                    "close-cancel",
                    if en { "Cancel" } else { "取消" },
                    CloseChoice::Cancel,
                ))
                .child(action(
                    "close-exit",
                    if en { "Exit Janus" } else { "退出 Janus" },
                    CloseChoice::Exit,
                ))
                .child(action(
                    "close-tray",
                    if en {
                        "Keep in system tray"
                    } else {
                        "收起到系统托盘"
                    },
                    CloseChoice::Tray,
                ))
            }
        });
        dialog
            .title(title)
            .centered()
            .width(
                px(shell::CLOSE_DIALOG_WIDTH).min(window.viewport_size().width - px(space::PAGE)),
            )
            .overlay_closable(false)
            .bg(glass::control::overlay_fill(t, &material))
            .text_color(rgb(t.ink))
            .border_color(rgb(t.line))
            .rounded(if material.enabled {
                design::glass::PANEL_RADIUS
            } else {
                design::corner::LG
            })
            .on_close(move |_, _, _| {
                if let Some(sender) = cancel.borrow_mut().take() {
                    let _ = sender.send(CloseChoice::Cancel);
                }
            })
            .content(move |content, _, _| content.child(detail))
            .footer(footer)
    });
    receiver
}

impl JanusApp {
    pub(crate) fn request_primary_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.guard_factory_close(window, cx) || self.guard_dashboard_close(window, cx) {
            return false;
        }
        if !self.preferences.mcp_resident.running() {
            return true;
        }
        if self.mcp_window.asking
            || self.mcp_window.hidden()
            || self.preferences.mcp_resident.waiting_for_trust()
        {
            return false;
        }
        self.mcp_window.asking = true;
        let en = self.language == Language::English;
        let parent = Window::window_handle(window);
        let prompt = close_dialog(window, cx, self.ui_tokens(), en, false);
        cx.spawn(async move |this, cx| {
            let choice = prompt.await.ok();
            let result = cx.update(|cx| {
                parent
                    .update(cx, |_, window, cx| {
                        this.update(cx, |app, cx| {
                            app.mcp_window.asking = false;
                            if app.preferences.mcp_resident.waiting_for_trust() {
                                return None;
                            }
                            match choice {
                                Some(CloseChoice::Exit) => {
                                    app.preferences.mcp_resident.stop();
                                    cx.quit();
                                    None
                                }
                                Some(CloseChoice::Tray)
                                    if app.preferences.mcp_resident.running() =>
                                {
                                    app.park_mcp(window, cx, en)
                                }
                                _ => None,
                            }
                        })
                        .ok()
                        .flatten()
                    })
                    .ok()
                    .flatten()
            });
            if let Some(mut rx) = result
                && let Some(event) = rx.recv().await
            {
                let _ = cx.update(|cx| {
                    parent.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |app, cx| app.tray_event(event, window, cx));
                    })
                });
            }
        })
        .detach();
        false
    }

    fn park_mcp(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        en: bool,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<TrayEvent>> {
        let registered = Tray::register(window, !en);
        let Ok((tray, rx)) = registered else {
            self.tray_unavailable(window, cx, en);
            return None;
        };
        if !tray.hide_main() {
            self.tray_unavailable(window, cx, en);
            return None;
        }
        let primary = Window::window_handle(window).window_id();
        self.mcp_window.hidden_children = cx
            .windows()
            .into_iter()
            .filter(|h| h.window_id() != primary && child_visibility(*h, cx, false))
            .collect();
        self.mcp_window.tray = Some(tray);
        Some(rx)
    }

    fn tray_unavailable(&self, window: &mut Window, cx: &mut Context<Self>, en: bool) {
        drop(close_dialog(window, cx, self.ui_tokens(), en, true));
    }

    fn tray_event(&mut self, event: TrayEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tray) = self.mcp_window.tray.take() else {
            return;
        };
        match event {
            TrayEvent::Exit => {
                drop(tray);
                self.preferences.mcp_resident.stop();
                cx.quit();
            }
            TrayEvent::Reopen | TrayEvent::Unavailable => {
                for child in std::mem::take(&mut self.mcp_window.hidden_children) {
                    child_visibility(child, cx, true);
                }
                if !tray.restore_main() {
                    self.preferences.mcp_resident.stop();
                    cx.quit();
                    return;
                }
                window.activate_window();
                if matches!(event, TrayEvent::Unavailable) {
                    self.tray_unavailable(window, cx, self.language == Language::English);
                }
            }
        }
    }
}

#[cfg(all(test, feature = "fixture-driver"))]
#[gpui_kit::test]
fn themed_close_routes_clicks_and_escape(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{AppContext, IntoElement, Render, base::Root, test::TestWindowExt as _};
    struct Probe;
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|_| Probe);
        Root::new(view, w, cx)
    });
    for (id, choice, en, enabled) in [
        ("close-cancel", CloseChoice::Cancel, false, true),
        ("escape", CloseChoice::Cancel, true, true),
        ("close-tray", CloseChoice::Tray, false, true),
        ("close-exit", CloseChoice::Exit, true, false),
        ("tray-ok", CloseChoice::Cancel, true, true),
    ] {
        let mut rx = cx.update(|w, cx| {
            glass::Glass {
                enabled,
                rim: 75,
                ..Default::default()
            }
            .retire_disabled(w);
            assert_eq!(glass::Glass::overlay(w).enabled, enabled);
            close_dialog(
                w,
                cx,
                if en { Tokens::DARK } else { Tokens::LIGHT },
                en,
                id == "tray-ok",
            )
        });
        cx.run_until_parked();
        cx.update(|w, cx| w.render_frame(cx));
        if id == "escape" {
            cx.simulate_keystrokes("escape");
        } else {
            cx.update(|w, cx| {
                assert!(w.find(id).visible(), "{id}");
                w.click(id, cx);
            });
        }
        cx.run_until_parked();
        assert_eq!(rx.try_recv(), Ok(choice), "{id}");
    }
    cx.update(|w, _| {
        glass::close_window(Window::window_handle(w).window_id());
        assert!(!glass::Glass::overlay(w).enabled);
    });
}
