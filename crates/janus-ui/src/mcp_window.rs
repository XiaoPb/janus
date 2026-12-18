//! Windows UI lifecycle for a foreground owner of a resident local MCP listener.
use crate::{
    JanusApp, Language,
    mcp_tray_windows::{Tray, TrayEvent},
};
use gpui_kit::{AnyWindowHandle, App, Context, WeakEntity, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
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

impl JanusApp {
    fn request_primary_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
        let prompt = window.prompt(
            crate::gpui::PromptLevel::Info,
            if en {
                "Close Janus?"
            } else {
                "关闭 Janus？"
            },
            Some(if en {
                "Keep Janus in the system tray to leave local MCP running."
            } else {
                "收起到系统托盘后，本机 MCP 仍保持运行。"
            }),
            if en {
                &["Cancel", "Exit Janus", "Keep in system tray"]
            } else {
                &["取消", "退出 Janus", "收起到系统托盘"]
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let choice = prompt.await.ok();
            let result = cx.update(|cx| {
                parent
                    .update(cx, |_, window, cx| {
                        this.update(cx, |app, cx| {
                            app.mcp_window.asking = false;
                            match choice {
                                Some(1) => {
                                    app.preferences.mcp_resident.stop();
                                    cx.quit();
                                    None
                                }
                                Some(2) if app.preferences.mcp_resident.running() => {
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
        let notice = window.prompt(
            crate::gpui::PromptLevel::Info,
            if en {
                "System tray unavailable"
            } else {
                "系统托盘不可用"
            },
            Some(if en {
                "Janus is still open; local MCP has not been stopped."
            } else {
                "Janus 窗口仍打开，本机 MCP 未停止。"
            }),
            if en { &["OK"] } else { &["确定"] },
            cx,
        );
        cx.spawn(async move |_, _| {
            let _ = notice.await;
        })
        .detach();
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
