//! Verify the private Unix socket passed as both inherited worker descriptors.
//! Credentials come from the OS, not the protocol hello or environment.
use std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf};
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "RTT worker parent not verified",
    )
}
#[cfg(target_os = "linux")]
fn peer(fd: i32) -> io::Result<(libc::pid_t, libc::uid_t)> {
    let mut cred = unsafe { std::mem::zeroed::<libc::ucred>() };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    } != 0
        || len as usize != std::mem::size_of_val(&cred)
    {
        return Err(denied());
    }
    Ok((cred.pid, cred.uid))
}
#[cfg(target_os = "macos")]
fn peer(fd: i32) -> io::Result<(libc::pid_t, libc::uid_t)> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of_val(&pid) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    } != 0
        || len as usize != std::mem::size_of_val(&pid)
    {
        return Err(denied());
    }
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
        return Err(denied());
    }
    Ok((pid, uid))
}
#[cfg(target_os = "linux")]
fn parent_image(pid: libc::pid_t) -> io::Result<PathBuf> {
    Ok(PathBuf::from(format!("/proc/{pid}/exe")))
}
#[cfg(target_os = "macos")]
fn parent_image(pid: libc::pid_t) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut path = [0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if n <= 0 || n as usize >= path.len() {
        return Err(denied());
    }
    let end = path.iter().position(|&b| b == 0).ok_or_else(denied)?;
    if end == 0 {
        return Err(denied());
    }
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&path[..end])))
}
fn descriptor(fd: i32) -> io::Result<(u64, u64)> {
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return Err(denied());
    }
    Ok((st.st_dev as u64, st.st_ino as u64))
}
pub(super) fn verify() -> io::Result<()> {
    let pid = unsafe { libc::getppid() };
    let uid = unsafe { libc::geteuid() };
    if pid <= 1
        || uid != unsafe { libc::getuid() }
        || descriptor(0)? != descriptor(1)?
        || peer(0)? != (pid, uid)
        || peer(1)? != (pid, uid)
    {
        return Err(denied());
    }
    let parent = fs::metadata(parent_image(pid)?)?;
    let current = fs::metadata(std::env::current_exe()?)?;
    if !current.is_file()
        || parent.dev() != current.dev()
        || parent.ino() != current.ino()
        || unsafe { libc::getppid() } != pid
    {
        return Err(denied());
    }
    // Stop inherited vendor subprocesses from retaining the private socket.
    for fd in [0, 1] {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(denied());
        }
    }
    Ok(())
}
