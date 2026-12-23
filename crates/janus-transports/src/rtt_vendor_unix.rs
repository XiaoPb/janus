//! Platform adapter for a user-installed, reviewed SEGGER native library.
//! No profile is activated from environment, settings, source path or display name.
use super::rtt_vendor_contract::Error;
#[cfg(target_os = "linux")]
use super::rtt_vendor_linux as discovery;
#[cfg(target_os = "macos")]
use super::rtt_vendor_macos as discovery;
pub(super) use discovery::PreparedCandidate;
use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, c_void},
    fs::{self, File},
    io,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

#[derive(Clone, Copy)]
pub(super) struct Profile {
    pub id: u32,
    pub version: u32,
    pub digest: Option<[u8; 32]>,
    #[cfg(target_os = "macos")]
    pub team: Option<&'static str>,
}
// The previously evaluated 9.80 API shape, not a claim of Linux/macOS actual
// library or hardware validation. Linux explicit mode trusts the local system
// administrator's protected installation. macOS additionally requires Apple
// Developer ID Application signature for the exact vendor legal organization.
// Actual file digest is bound parent-to-child; no arbitrary path is admitted.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
static PROFILES: &[Profile] = &[Profile {
    id: 98000,
    version: 98000,
    digest: None,
    #[cfg(target_os = "macos")]
    team: None,
}];
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
static PROFILES: &[Profile] = &[];
pub(super) fn profiles() -> &'static [Profile] {
    PROFILES
}
pub(super) fn profile(id: u32) -> Option<Profile> {
    let mut matches = profiles()
        .iter()
        .filter(|p| p.id == id && p.digest != Some([0; 32]));
    let first = *matches.next()?;
    if matches.next().is_some() {
        None
    } else {
        Some(first)
    }
}
pub(super) fn prepare(
    profile: Profile,
    expected: Option<[u8; 32]>,
) -> io::Result<PreparedCandidate> {
    let digest = match (profile.digest, expected) {
        (Some(a), Some(b)) if a != b => return Err(denied()),
        (Some(a), _) => Some(a),
        (_, b) => b,
    };
    #[cfg(target_os = "linux")]
    return discovery::prepare_vendor_profile(digest);
    #[cfg(target_os = "macos")]
    return discovery::prepare_vendor_profile(digest, profile.team);
}

/// User-scoped reservation, independent of the program's in-memory claim. USB
/// exclusivity also comes from the vendor implementation; an abandoned file
/// lock is NOT evidence of confirmed device Close and does not clear quarantine.
pub(super) struct ProbeReservation(File);
fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "untrusted RTT native lock")
}
impl ProbeReservation {
    pub fn take(serial: u32) -> Result<Self, Error> {
        Self::take_inner(serial).map_err(|_| Error::Unverified)
    }
    fn take_inner(serial: u32) -> io::Result<Self> {
        let uid = unsafe { libc::geteuid() };
        // A fixed absolute local OS temporary root, not user TMPDIR. The macOS
        // /tmp alias resolves to /private/tmp; use the physical name directly.
        let root = if cfg!(target_os = "macos") {
            "/private/tmp"
        } else {
            "/tmp"
        };
        let dir = Path::new(root).join(format!("janus-rtt-vendor-{uid}"));
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        let parent = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&dir)?;
        let md = parent.metadata()?;
        if !md.is_dir() || md.uid() != uid || md.mode() & 0o777 != 0o700 {
            return Err(denied());
        }
        let name =
            std::ffi::CString::new(format!("{:x}.lock", Sha256::digest(serial.to_le_bytes())))
                .map_err(|_| denied())?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_CREAT | libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let md = file.metadata()?;
        if !md.is_file() || md.uid() != uid || md.nlink() != 1 || md.mode() & 0o777 != 0o600 {
            return Err(denied());
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}
impl Drop for ProbeReservation {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// The loader reads only a verified, protected installed file. Validate the
/// actual mapped object from the mandatory version symbol before calling it.
/// Parent launch must clear loader environment before exec; child checks again.
pub(super) fn load(guard: &PreparedCandidate) -> Result<Library, Error> {
    if std::env::vars_os().any(|(name, _)| {
        let n = name.to_string_lossy();
        n.starts_with("LD_")
            || n.starts_with("DYLD_")
            || n == "GLIBC_TUNABLES"
            || n.starts_with("JLINK_")
            || n.starts_with("SEGGER_")
    }) {
        return Err(Error::Unverified);
    }
    guard
        .verify_mapped_identity(guard.path())
        .map_err(|_| Error::Unverified)?;
    let lib = unsafe { Library::open(Some(guard.path()), RTLD_NOW | RTLD_LOCAL) }
        .map_err(|_| Error::Unverified)?;
    let version =
        unsafe { lib.get::<unsafe extern "system" fn() -> i32>(b"JLINKARM_GetDLLVersion\0") }
            .map_err(|_| Error::Unverified)?;
    let mapped = verify_symbol(guard, (*version) as *const c_void)?;
    // Full signature+digest check once on the actual mapped version export.
    // Subsequent export lookups check cheap pinned identity; Stage::Resolve
    // revalidates completely before any hardware operation.
    guard
        .verify_mapped_file(&mapped)
        .map_err(|_| Error::Unverified)?;
    Ok(lib)
}
pub(super) fn verify_symbol(
    guard: &PreparedCandidate,
    address: *const c_void,
) -> Result<std::path::PathBuf, Error> {
    let mut info = unsafe { std::mem::zeroed::<libc::Dl_info>() };
    if unsafe { libc::dladdr(address, &mut info) } == 0 || info.dli_fname.is_null() {
        return Err(Error::Unverified);
    }
    // dladdr's path is the actual object owning this symbol, not an arbitrary
    // request path. A symbol resolved from a dependency cannot authorize it.
    use std::os::unix::ffi::OsStrExt;
    let mapped = unsafe { CStr::from_ptr(info.dli_fname) };
    let path = Path::new(std::ffi::OsStr::from_bytes(mapped.to_bytes()));
    guard
        .verify_mapped_identity(path)
        .map_err(|_| Error::Unverified)?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_registry_cannot_be_populated_by_runtime_input() {
        assert!(profile(0).is_none());
        assert!(profile(u32::MAX).is_none());
        assert!(profiles().iter().all(|p| p.digest != Some([0; 32])));
    }
}
