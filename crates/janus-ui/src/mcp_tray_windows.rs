//! Native notification-area ownership for the primary Janus window.
//! This module is used only on the GPUI thread. The tray HWND never calls GPUI.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, mem::size_of, rc::Rc};
use tokio::sync::mpsc;
use windows::Win32::{
    Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, SetLastError,
        WIN32_ERROR, WPARAM,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
            NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, IDI_APPLICATION,
            IsIconic, IsWindow, IsWindowVisible, LoadIconW, MF_STRING, PostMessageW,
            RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW,
            SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_NCDESTROY,
            WM_NULL, WNDCLASSW, WS_POPUP,
        },
    },
};
use windows::core::{Error, HRESULT, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("Janus.McpTray.Window");
const ICON_ID: u16 = 1;
const CALLBACK_MESSAGE: u32 = WM_APP + 1;
const KEY_SELECT: u32 = NIN_SELECT | 1;
const OPEN_MENU_ID: usize = 1;
const EXIT_MENU_ID: usize = 2;
const E_FAIL: HRESULT = HRESULT(0x80004005_u32 as i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayEvent {
    Reopen,
    Exit,
    /// Explorer returned and Janus could not restore its notification icon.
    Unavailable,
}

struct State {
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    main: HWND,
    taskbar_created: u32,
    chinese: bool,
    events: mpsc::UnboundedSender<TrayEvent>,
    installed: Cell<bool>,
    disposed: Cell<bool>,
    destroyed: Cell<bool>,
    in_menu: Cell<bool>,
}

pub(crate) struct Tray {
    window: HWND,
    // Keep the reference-counted state alive during a nested menu message loop.
    state: Rc<State>,
}

impl Tray {
    pub(crate) fn register(
        window: &gpui_kit::Window,
        chinese: bool,
    ) -> Result<(Self, mpsc::UnboundedReceiver<TrayEvent>)> {
        let window_handle = HasWindowHandle::window_handle(window)
            .map_err(|_| Error::new(E_FAIL, "No native window handle"))?;
        let RawWindowHandle::Win32(raw) = window_handle.as_raw() else {
            return Err(Error::new(E_FAIL, "Not a Windows window"));
        };
        Self::register_hwnd(HWND(raw.hwnd.get() as _), chinese)
    }

    fn register_hwnd(
        main: HWND,
        chinese: bool,
    ) -> Result<(Self, mpsc::UnboundedReceiver<TrayEvent>)> {
        // SAFETY: This runs on the thread that owns 'main'. The class name
        // and WndProc live for the process. Resource 1 is IDI_JANUS.
        unsafe {
            if !IsWindow(Some(main)).as_bool() {
                return Err(Error::new(E_FAIL, "The main window is not available"));
            }
            let module = GetModuleHandleW(PCWSTR::null())?;
            let instance = module.into();
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(procedure),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if taskbar_created == 0 {
                return Err(Error::from_thread());
            }
            let icon = LoadIconW(Some(instance), PCWSTR(1_usize as _))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
            // Hidden top-level window is deliberate: TaskbarCreated is a
            // broadcast, and message-only windows cannot receive it.
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            let (events, receiver) = mpsc::unbounded_channel();
            let state = Rc::new(State {
                icon,
                main,
                taskbar_created,
                chinese,
                events,
                installed: Cell::new(false),
                disposed: Cell::new(false),
                destroyed: Cell::new(false),
                in_menu: Cell::new(false),
            });
            let tray = Self { window, state };
            // A successful SetWindowLongPtrW can return zero (old value).
            SetLastError(WIN32_ERROR(0));
            if SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&tray.state) as isize) == 0
                && GetLastError().0 != 0
            {
                return Err(Error::from_thread());
            }
            add_icon(window, &tray.state)?;
            Ok((tray, receiver))
        }
    }

    /// Hide only after Windows confirms the icon exists as a recovery route.
    pub(crate) fn hide_main(&self) -> bool {
        if !self.state.installed.get() {
            return false;
        }
        // SAFETY: main is borrowed from GPUI and operated only on its UI thread.
        unsafe {
            let main = self.state.main;
            if !IsWindow(Some(main)).as_bool() || !IsWindowVisible(main).as_bool() {
                return false;
            }
            let _ = ShowWindow(main, SW_HIDE);
            !IsWindowVisible(main).as_bool()
        }
    }

    /// Used for user-initiated reopen, or recovery if Explorer loses the icon.
    pub(crate) fn restore_main(&self) -> bool {
        // SAFETY: same UI-thread ownership as hide_main.
        unsafe {
            let main = self.state.main;
            if !IsWindow(Some(main)).as_bool() {
                return false;
            }
            // SW_SHOW preserves maximized state. Recover an actually
            // minimized window without changing it on every normal reopen.
            let _ = ShowWindow(
                main,
                if IsIconic(main).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            let _ = SetForegroundWindow(main);
            IsWindowVisible(main).as_bool()
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.state.disposed.set(true);
        if self.state.destroyed.get() {
            return;
        }
        // SAFETY: clear the borrowed Rc pointer before dropping our strong
        // reference; the WndProc owns a clone during any nested menu dispatch.
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            if self.state.installed.replace(false) {
                let _ = Shell_NotifyIconW(NIM_DELETE, &identity(self.window));
            }
            let _ = DestroyWindow(self.window);
        }
        // LoadIconW returns a shared icon owned by Windows; do not destroy it.
    }
}

fn identity(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: u32::from(ICON_ID),
        ..Default::default()
    }
}

fn add_icon(window: HWND, state: &State) -> Result<()> {
    let mut tip = [0; 128];
    let label = if state.chinese {
        "Janus 本机 MCP"
    } else {
        "Janus Local MCP"
    };
    for (target, value) in tip.iter_mut().take(127).zip(label.encode_utf16()) {
        *target = value;
    }
    let mut icon = NOTIFYICONDATAW {
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: CALLBACK_MESSAGE,
        hIcon: state.icon,
        szTip: tip,
        ..identity(window)
    };
    // SAFETY: all pointers point to initialized structures for synchronous Shell calls.
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if !Shell_NotifyIconW(NIM_ADD, &icon).as_bool() {
            let code = GetLastError().0;
            return Err(Error::new(
                E_FAIL,
                format!("Shell_NotifyIconW NIM_ADD rejected (last-error {code})"),
            ));
        }
        icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        SetLastError(WIN32_ERROR(0));
        if !Shell_NotifyIconW(NIM_SETVERSION, &icon).as_bool() || state.disposed.get() {
            let code = GetLastError().0;
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
            return Err(Error::new(
                E_FAIL,
                format!("Shell_NotifyIconW NIM_SETVERSION rejected (last-error {code})"),
            ));
        }
    }
    state.installed.set(true);
    Ok(())
}

fn menu(window: HWND, state: &State, wparam: WPARAM) -> Option<TrayEvent> {
    let [open, exit] = if state.chinese {
        [w!("打开 Janus"), w!("退出 Janus")]
    } else {
        [w!("Open Janus"), w!("Exit Janus")]
    };
    let mut pt = POINT {
        x: (wparam.0 as u16 as i16).into(),
        y: ((wparam.0 >> 16) as u16 as i16).into(),
    };
    // SAFETY: Menu is owned by this function and destroyed after synchronous
    // TrackPopupMenu. An outer Rc keeps state valid even if the application
    // exits and drops the tray during the menu's nested message loop.
    unsafe {
        if pt.x == -1 && pt.y == -1 && GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let menu = CreatePopupMenu().ok()?;
        let prepared = AppendMenuW(menu, MF_STRING, OPEN_MENU_ID, open).is_ok()
            && AppendMenuW(menu, MF_STRING, EXIT_MENU_ID, exit).is_ok();
        let command = if prepared {
            let _ = SetForegroundWindow(window);
            TrackPopupMenu(
                menu,
                TPM_NONOTIFY | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                window,
                None,
            )
            .0 as usize
        } else {
            0
        };
        // Menu activation and synthetic follow-up per Win32 popup guidance.
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match command {
            OPEN_MENU_ID => Some(TrayEvent::Reopen),
            EXIT_MENU_ID => Some(TrayEvent::Exit),
            _ => None,
        }
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: GWLP_USERDATA is assigned/cleared only by Tray on this UI
    // thread. Take a strong reference before APIs that may dispatch messages.
    let ptr = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const State;
    if !ptr.is_null() {
        let state = unsafe {
            Rc::increment_strong_count(ptr);
            Rc::from_raw(ptr)
        };
        if message == WM_NCDESTROY {
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, 0) };
            state.destroyed.set(true);
            if state.installed.replace(false) {
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &identity(window)) };
            }
            if !state.disposed.replace(true) {
                let _ = state.events.send(TrayEvent::Unavailable);
            }
        }
        if message == state.taskbar_created {
            state.installed.set(false);
            if !state.disposed.get() && add_icon(window, &state).is_err() {
                let _ = state.events.send(TrayEvent::Unavailable);
            }
            return LRESULT(0);
        }
        if message == CALLBACK_MESSAGE && !state.disposed.get() && state.installed.get() {
            let event = if (lparam.0 as usize >> 16) as u16 == ICON_ID {
                match (lparam.0 as usize & 0xffff) as u32 {
                    NIN_SELECT | KEY_SELECT => Some(TrayEvent::Reopen),
                    WM_CONTEXTMENU if !state.in_menu.replace(true) => {
                        let event = menu(window, &state, wparam);
                        state.in_menu.set(false);
                        event
                    }
                    _ => None,
                }
            } else {
                None
            };
            if !state.disposed.get()
                && let Some(event) = event
            {
                let _ = state.events.send(event);
            }
            return LRESULT(0);
        }
    }
    // SAFETY: all unhandled Win32 messages must use the default procedure.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

    #[test]
    fn registration_without_main_window_fails_before_creating_tray() {
        assert!(Tray::register_hwnd(HWND::default(), false).is_err());
    }

    #[test]
    #[ignore = "requires Explorer and an interactive Windows desktop"]
    fn native_tray_register_hide_click_restore_and_cleanup() {
        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        // Use an isolated native window and the real Explorer notification area;
        // no changes to the running Janus, its settings or clients.
        let main = TestWindow(
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("Janus tray test"),
                    WS_POPUP,
                    0,
                    0,
                    100,
                    80,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap(),
        );
        let _ = unsafe { ShowWindow(main.0, SW_SHOW) };
        let (tray, mut events) = Tray::register_hwnd(main.0, false).unwrap();
        assert!(tray.hide_main());
        assert!(!unsafe { IsWindowVisible(main.0) }.as_bool());
        let callback = LPARAM(((usize::from(ICON_ID) << 16) | NIN_SELECT as usize) as isize);
        let _ = unsafe {
            SendMessageW(
                tray.window,
                CALLBACK_MESSAGE,
                Some(WPARAM(0)),
                Some(callback),
            )
        };
        assert_eq!(events.try_recv().unwrap(), TrayEvent::Reopen);
        assert!(tray.restore_main());
        assert!(unsafe { IsWindowVisible(main.0) }.as_bool());
        let tray_window = tray.window;
        drop(tray);
        assert!(!unsafe { IsWindow(Some(tray_window)) }.as_bool());
    }
}
