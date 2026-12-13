//! In-process regression for AccessKit ID collisions that are invisible in
//! ordinary hidden draws. Only run in an explicit JANUS_SMOKE_AX=1 Mock smoke.
pub(crate) fn activate() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumThreadWindows(
            thread: u32,
            cb: unsafe extern "system" fn(isize, isize) -> i32,
            param: isize,
        ) -> i32;
        fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    unsafe extern "system" fn request(hwnd: isize, _: isize) -> i32 {
        const WM_GETOBJECT: u32 = 0x003D;
        const UIA_ROOT_OBJECT_ID: isize = -25;
        // SAFETY: a synchronous request to our own thread's windows only. No
        // pointers or input events are passed, and no COM reference is held.
        unsafe {
            SendMessageW(hwnd, WM_GETOBJECT, 0, UIA_ROOT_OBJECT_ID);
        }
        1
    }
    // SAFETY: the callback uses the Win32 WNDENUMPROC ABI and the thread ID
    // comes from the caller, never an external process or desktop enumeration.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), request, 0);
    }
}
