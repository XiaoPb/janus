//! The Windows GUI launches this same image with two inherited anonymous pipes.
//! Reject direct terminal/manual worker invocation and unexpected pipe peer.
use std::{io, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
            Pipes::GetNamedPipeServerProcessId,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::PWSTR,
};
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "RTT worker parent not verified",
    )
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
pub(super) fn verify() -> io::Result<()> {
    let mut pids = [0u32; 2];
    for (slot, kind) in pids.iter_mut().zip([STD_INPUT_HANDLE, STD_OUTPUT_HANDLE]) {
        let pipe = unsafe { GetStdHandle(kind) }.map_err(|_| denied())?;
        unsafe { GetNamedPipeServerProcessId(pipe, slot) }.map_err(|_| denied())?;
    }
    if pids[0] == 0 || pids[0] != pids[1] || pids[0] == std::process::id() {
        return Err(denied());
    }
    let process = Handle(
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pids[0]) }
            .map_err(|_| denied())?,
    );
    let mut path = vec![0u16; 32768];
    let mut n = path.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut n,
        )
    }
    .map_err(|_| denied())?;
    if n == 0 || n as usize >= path.len() {
        return Err(denied());
    }
    let peer = PathBuf::from(std::ffi::OsString::from_wide(&path[..n as usize]));
    if std::fs::canonicalize(peer).map_err(|_| denied())?
        != std::fs::canonicalize(std::env::current_exe()?).map_err(|_| denied())?
    {
        return Err(denied());
    }
    Ok(())
}
