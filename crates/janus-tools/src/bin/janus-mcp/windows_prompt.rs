//! No native edit control owns the secret. The window exposes a static title,
//! buttons and a paint-only mask; plaintext is held only in process memory.
use std::{ptr, time::Instant};
use windows::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT,
            WPARAM,
        },
        Graphics::Gdi::{
            BeginPaint, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, DrawTextW, EndPaint, HBRUSH,
            InvalidateRect, PAINTSTRUCT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const ENTRY_SYMBOLS: usize = 52;
const CLASS: PCWSTR = w!("JanusMcpPrivatePairingDialog");
const TITLE: PCWSTR = w!("Janus MCP pairing");

struct Input {
    symbols: [u8; ENTRY_SYMBOLS],
    len: usize,
}

impl Input {
    fn empty() -> Self {
        Self {
            symbols: [0; ENTRY_SYMBOLS],
            len: 0,
        }
    }

    fn key(&mut self, byte: u8) {
        if byte == 8 && self.len > 0 {
            self.len -= 1;
            self.symbols[self.len] = 0;
            return;
        }
        if self.len == ENTRY_SYMBOLS {
            return;
        }
        let value = match byte.to_ascii_uppercase() {
            value @ b'A'..=b'Z' => value - b'A',
            value @ b'2'..=b'7' => value - b'2' + 26,
            _ => return,
        };
        self.symbols[self.len] = value;
        self.len += 1;
    }

    fn decode(&self) -> Option<[u8; 32]> {
        if self.len != ENTRY_SYMBOLS || self.symbols[51] & 15 != 0 {
            return None;
        }
        let mut result = [0; 32];
        let mut accumulator = 0u16;
        let mut bits = 0;
        let mut index = 0;
        for value in self.symbols {
            accumulator = (accumulator << 5) | u16::from(value);
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                result[index] = (accumulator >> bits) as u8;
                index += 1;
            }
        }
        Some(result)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.symbols.fill(0);
    }
}

enum Kind {
    EnterInvite(Input),
    Confirm,
}

struct State {
    kind: Kind,
    deadline: Instant,
    accepted: bool,
    invalid: bool,
}

impl State {
    fn attempt(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            return true;
        }
        self.accepted = match &self.kind {
            Kind::EnterInvite(input) => input.decode().is_some(),
            Kind::Confirm => true,
        };
        self.invalid = !self.accepted;
        self.accepted
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: lifetime and access belong to the single dialog thread. run
    // keeps the Box alive until WM_NCDESTROY removes the window's own pointer.
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Do not hold references to State across calls that can re-enter this callback.
        match msg {
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_TIMER => {
                if Instant::now() >= (*ptr).deadline {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_COMMAND if wp.0 & 0xffff == 1 => {
                let close = (*ptr).attempt();
                if close {
                    let _ = DestroyWindow(hwnd);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
                LRESULT(0)
            }
            WM_COMMAND if wp.0 & 0xffff == 2 => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_CHAR if wp.0 == 27 => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_CHAR if wp.0 == 13 => {
                let close = (*ptr).attempt();
                if close {
                    let _ = DestroyWindow(hwnd);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
                LRESULT(0)
            }
            WM_CHAR => {
                if let Kind::EnterInvite(input) = &mut (*ptr).kind
                    && let Ok(byte) = u8::try_from(wp.0)
                {
                    input.key(byte);
                    (*ptr).invalid = false;
                }
                let _ = InvalidateRect(Some(hwnd), None, true);
                LRESULT(0)
            }
            WM_PAINT => {
                let (message, masked) = match &(*ptr).kind {
                    Kind::EnterInvite(input) => (
                        "Type the 52-character invitation shown by the Janus desktop app.",
                        if (*ptr).invalid {
                            "Enter all 52 characters.".to_owned()
                        } else {
                            "•".repeat(input.len)
                        },
                    ),
                    Kind::Confirm => (
                        "Allow this Janus MCP adapter to connect to the verified local Janus app?",
                        String::new(),
                    ),
                };
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut bounds = RECT {
                    left: 20,
                    top: 18,
                    right: 550,
                    bottom: 58,
                };
                DrawTextW(
                    dc,
                    &mut message.encode_utf16().collect::<Vec<_>>(),
                    &mut bounds,
                    DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
                );
                let mut bounds = RECT {
                    left: 20,
                    top: 63,
                    right: 550,
                    bottom: 98,
                };
                DrawTextW(
                    dc,
                    &mut masked.encode_utf16().collect::<Vec<_>>(),
                    &mut bounds,
                    DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
                );
                let _ = EndPaint(hwnd, &paint);
                LRESULT(0)
            }
            // There is intentionally no edit control or clipboard path.
            WM_PASTE | WM_COPY | WM_CUT | WM_SETTEXT => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn run(kind: Kind, deadline: Instant) -> Option<Kind> {
    run_dialog(kind, deadline, true, |_| {})
}

fn run_dialog(
    kind: Kind,
    deadline: Instant,
    visible: bool,
    on_created: impl FnOnce(HWND),
) -> Option<Kind> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut state = Box::new(State {
        kind,
        deadline,
        accepted: false,
        invalid: false,
    });
    // SAFETY: synchronous Win32 window operations occur on the owning worker
    // thread, with borrowed process HINSTANCE and heap-backed state held until
    // after DestroyWindow and message dispatch returns.
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(PCWSTR::null()).ok()?.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            hbrBackground: HBRUSH(6_usize as *mut _), // COLOR_WINDOW + 1
            ..Default::default()
        };
        // A second phase reuses this already registered class in this process.
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return None;
        }
        let style = WS_CAPTION | WS_SYSMENU;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            TITLE,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            590,
            209,
            None,
            None,
            Some(instance),
            Some(ptr::from_mut(&mut *state).cast()),
        )
        .ok()?;
        let created = [(1isize, w!("Continue"), 385), (2, w!("Cancel"), 475)]
            .into_iter()
            .all(|(id, title, x)| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    title,
                    WS_CHILD | WS_VISIBLE,
                    x,
                    115,
                    80,
                    30,
                    Some(hwnd),
                    Some(HMENU(id as *mut _)),
                    Some(instance),
                    None,
                )
                .is_ok()
            });
        if !created || SetTimer(Some(hwnd), 1, 100, None) == 0 {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        if visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        on_created(hwnd);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        // Covers GetMessage error; normal close already destroyed the HWND.
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
    if state.accepted && Instant::now() < deadline {
        Some(state.kind)
    } else {
        None
    }
}

pub fn invitation(deadline: Instant) -> Option<[u8; 32]> {
    match run(Kind::EnterInvite(Input::empty()), deadline)? {
        Kind::EnterInvite(input) => input.decode(),
        Kind::Confirm => None,
    }
}

pub fn confirm(deadline: Instant) -> bool {
    matches!(run(Kind::Confirm, deadline), Some(Kind::Confirm))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owned_hidden_window_exposes_only_static_title_not_invitation() {
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        let result = run_dialog(Kind::EnterInvite(Input::empty()), deadline, false, |hwnd| {
            // SAFETY: the test owns this HWND on its current thread.
            unsafe {
                for value in b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRSQ" {
                    SendMessageW(hwnd, WM_CHAR, Some(WPARAM(usize::from(*value))), None);
                }
                let mut exposed = [0u16; 128];
                let len = SendMessageW(
                    hwnd,
                    WM_GETTEXT,
                    Some(WPARAM(exposed.len())),
                    Some(LPARAM(exposed.as_mut_ptr() as isize)),
                )
                .0 as usize;
                assert_eq!(
                    String::from_utf16_lossy(&exposed[..len]),
                    "Janus MCP pairing"
                );
                let secret_like_text = [b'Z' as u16, 0];
                SendMessageW(
                    hwnd,
                    WM_SETTEXT,
                    None,
                    Some(LPARAM(secret_like_text.as_ptr() as isize)),
                );
                SendMessageW(hwnd, WM_CHAR, Some(WPARAM(13)), None);
            }
        });
        let Some(Kind::EnterInvite(input)) = result else {
            panic!("synthetic native entry must complete");
        };
        assert!(input.decode().is_some());
    }
    #[test]
    fn invitation_decoding_is_fixed_canonical_and_mask_has_no_input() {
        let mut input = Input::empty();
        for index in 0..52 {
            if index == 13 {
                input.key(b'-');
            }
            input.key(if index == 51 { b'q' } else { b'a' });
        }
        assert_eq!(input.decode().unwrap()[31], 1);
        input.key(8);
        assert!(input.decode().is_none());
        input.key(b'r');
        assert!(input.decode().is_none());
    }
}
