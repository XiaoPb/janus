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

/// SEGGER's published pack grammar: major up to two digits, a two-digit
/// minor, optional alphabetic patch (a=1..z=26), or dotted numeric form.
/// The resulting number is the documented/observed DLL ABI version encoding.
fn numeric_version(major: u32, minor: u32, patch: u32) -> Option<u32> {
    if major > 99 || !(10..=99).contains(&minor) || patch > 26 {
        return None;
    }
    Some(major * 10000 + minor * 100 + patch)
}
fn digits(s: &str, min: usize, max: usize) -> Option<u32> {
    ((min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}
fn dotted_version(s: &str) -> Option<u32> {
    let mut parts = s.split('.');
    let major = digits(parts.next()?, 1, 2)?;
    let minor = digits(parts.next()?, 1, 2)?;
    let patch = digits(parts.next()?, 1, 2)?;
    if parts.next().is_some() {
        return None;
    }
    numeric_version(major, minor, patch)
}
pub(super) fn release_version(name: &str) -> Option<u32> {
    let value = name.strip_prefix("JLink_V")?;
    if value.matches('.').count() == 2 {
        return dotted_version(value);
    }
    let last = *value.as_bytes().last()?;
    let (number, patch) = if last.is_ascii_lowercase() {
        (value.get(..value.len() - 1)?, u32::from(last - b'a' + 1))
    } else {
        (value, 0)
    };
    if let Some((major, minor)) = number.split_once('.') {
        return numeric_version(digits(major, 1, 2)?, digits(minor, 2, 2)?, patch);
    }
    if !(3..=4).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let split = number.len() - 2;
    numeric_version(
        digits(&number[..split], 1, 2)?,
        digits(&number[split..], 2, 2)?,
        patch,
    )
}
pub(super) fn release_name(name: &str) -> bool {
    name == "JLink" || release_version(name).is_some()
}
pub(super) fn expected_version(
    release: &str,
    library_version: Option<u32>,
) -> io::Result<Option<u32>> {
    let folder = release_version(release);
    if let (Some(a), Some(b)) = (folder, library_version) {
        if a != b {
            return Err(denied());
        }
    }
    Ok(folder.or(library_version))
}
pub(super) fn library_version(name: &str) -> Option<u32> {
    let value = name
        .strip_prefix("libjlinkarm.so.")
        .or_else(|| name.strip_prefix("libjlinkarm.")?.strip_suffix(".dylib"))?;
    dotted_version(value)
}
pub(super) fn valid_runtime_version(version: u32) -> bool {
    numeric_version(version / 10000, version / 100 % 100, version % 100) == Some(version)
}
/// No user-controlled search directories; enumerate only a previously checked
/// official root, with a hard count cap. Protected candidate opens always use
/// the existing descriptor-based platform checks. Alias preference is handled
/// by each platform using readlinkat and strict same-directory resolution.
pub(super) fn installed_releases(root: &Path) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    for (i, entry) in fs::read_dir(root)?.enumerate() {
        if i >= 256 {
            return Err(denied());
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if let Some(version) = release_version(&name) {
            result.push((version, name));
        }
    }
    result.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    // Different textual versions with the same highest parsed version are
    // ambiguous rather than an invitation to select arbitrary file contents.
    if result
        .first()
        .zip(result.get(1))
        .is_some_and(|(a, b)| a.0 == b.0)
    {
        return Err(denied());
    }
    Ok(result.into_iter().map(|(_, name)| name).collect())
}
/// Compile-time architecture capability, not a claim that the local vendor
/// installation or runtime API is present, trusted, or usable. Prepare and the
/// worker still independently enforce the full dynamic security contract.
pub(super) const fn backend_supported() -> bool {
    cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
}

pub(super) fn prepare(expected: Option<[u8; 32]>) -> io::Result<PreparedCandidate> {
    if !backend_supported() {
        return Err(denied());
    }
    #[cfg(target_os = "linux")]
    return discovery::prepare_vendor_profile(expected);
    #[cfg(target_os = "macos")]
    return discovery::prepare_vendor_profile(expected, None);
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
    fn official_version_grammar_and_optional_authoritative_metadata() {
        for (name, expected) in [
            ("JLink_V980", 98000),
            ("JLink_V794i", 79409),
            ("JLink_V7.94i", 79409),
            ("JLink_V9.80", 98000),
            ("JLink_V10.10.10", 101010),
            ("JLink_V1010j", 101010),
            ("JLink_V010", 1000),
        ] {
            assert_eq!(release_version(name), Some(expected));
            assert!(valid_runtime_version(expected));
        }
        for invalid in [
            "JLink_V",
            "JLink_V980xevil",
            "JLink_V980/",
            "../JLink_V980",
            "JLink_V9.8.0",
            "JLink_V9.80.27",
            "JLink_V980A",
        ] {
            assert!(release_version(invalid).is_none());
        }
        assert_eq!(library_version("libjlinkarm.so.9.80.0"), Some(98000));
        assert_eq!(library_version("libjlinkarm.7.94.9.dylib"), Some(79409));
        assert_eq!(library_version("libjlinkarm.so.9"), None);
        assert_eq!(expected_version("JLink", None).unwrap(), None);
        assert_eq!(expected_version("JLink", Some(98000)).unwrap(), Some(98000));
        assert!(expected_version("JLink_V980", Some(79409)).is_err());
        assert!(!valid_runtime_version(0));
        assert!(!valid_runtime_version(u32::MAX));
    }
    #[test]
    fn bounded_installed_directory_order_and_same_version_conflict() {
        let root = std::env::temp_dir().join(format!(
            "janus-segger-order-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        for name in ["JLink_V794i", "JLink_V980", "JLink_V1010j", "unrelated"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        assert_eq!(
            installed_releases(&root).unwrap(),
            vec!["JLink_V1010j", "JLink_V980", "JLink_V794i"]
        );
        fs::create_dir(root.join("JLink_V10.10.10")).unwrap();
        assert!(installed_releases(&root).is_err());
        for name in [
            "JLink_V794i",
            "JLink_V980",
            "JLink_V1010j",
            "unrelated",
            "JLink_V10.10.10",
        ] {
            fs::remove_dir(root.join(name)).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
