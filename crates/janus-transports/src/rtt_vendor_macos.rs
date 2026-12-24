//! Guarded installed-only macOS vendor library preparation; no DLL/dylib loading.
//! The intended native version and trust requirements must come from production policy, not
//! preferences, IPC, environment, or a caller path. POSIX handles pin identity,
//! not rename/write exclusion; directory/ACL trust is therefore mandatory.
use super::rtt_vendor_unix as selection;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, c_void},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::{
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ROOT: &str = "/Applications/SEGGER";
const MAX_ASSET: u64 = 128 * 1024 * 1024;
const CPU_X64: u32 = 0x0100_0007;
const CPU_ARM64: u32 = 0x0100_000c;

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unverified macOS vendor library",
    )
}
fn profile_ok(digest: Option<[u8; 32]>, team: Option<&str>) -> bool {
    digest.is_none_or(|d| d != [0; 32])
        && team.is_none_or(|team| {
            team.len() == 10
                && team
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}
fn digest_matches(expected: Option<[u8; 32]>, actual: [u8; 32]) -> bool {
    actual != [0; 32] && expected.is_none_or(|digest| digest == actual)
}
fn release_target(target: &str) -> Option<&str> {
    let name = target
        .strip_prefix("/Applications/SEGGER/")
        .unwrap_or(target);
    selection::release_version(name).is_some().then_some(name)
}
fn library_name(name: &str) -> bool {
    if name == "libjlinkarm.dylib" {
        return true;
    }
    let Some(v) = name
        .strip_prefix("libjlinkarm.")
        .and_then(|v| v.strip_suffix(".dylib"))
    else {
        return false;
    };
    !v.is_empty()
        && v.len() <= 32
        && v.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}
fn library_target<'a>(target: &'a str, release: &str) -> Option<&'a str> {
    let prefix = format!("{ROOT}/{release}/");
    let name = target.strip_prefix(&prefix).unwrap_or(target);
    library_name(name).then_some(name)
}
fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn u32be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn u64be(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}
fn system_import(name: &[u8]) -> bool {
    let Some(end) = name.iter().position(|&b| b == 0) else {
        return false;
    };
    let Ok(name) = std::str::from_utf8(&name[..end]) else {
        return false;
    };
    let allowed = name.starts_with("/usr/lib/")
        || name.starts_with("/System/Library/Frameworks/")
        || name.starts_with("/System/Library/PrivateFrameworks/");
    allowed
        && name
            .split('/')
            .skip(1)
            .all(|p| !p.is_empty() && p != "." && p != ".." && !p.chars().any(char::is_control))
}
fn thin_cpu(b: &[u8]) -> Option<u32> {
    if u32le(b, 0)? != 0xfeedfacf || u32le(b, 12)? != 6 {
        return None;
    } // MH_MAGIC_64, MH_DYLIB
    let cpu = u32le(b, 4)?;
    if !matches!(cpu, CPU_X64 | CPU_ARM64) {
        return None;
    }
    let n = u32le(b, 16)? as usize;
    let commands = u32le(b, 20)? as usize;
    if n == 0 || n > 8192 || commands > 2 * 1024 * 1024 || commands > b.len().checked_sub(32)? {
        return None;
    }
    let mut at = 32usize;
    let end = at.checked_add(commands)?;
    let mut signature = false;
    for _ in 0..n {
        let cmd = u32le(b, at)?;
        let len = u32le(b, at.checked_add(4)?)? as usize;
        if len < 8 || !len.is_multiple_of(8) || at.checked_add(len)? > end {
            return None;
        }
        let c = b.get(at..at + len)?;
        match cmd {
            0x1d => {
                // LC_CODE_SIGNATURE: exactly one embedded, bounded signature
                if signature || len != 16 {
                    return None;
                }
                let offset = u32le(c, 8)? as usize;
                let size = u32le(c, 12)? as usize;
                if size == 0 || offset < end || offset.checked_add(size)? > b.len() {
                    return None;
                }
                signature = true;
            }
            0xc | 0x80000018 | 0x8000001f | 0x80000023 | 0x20 => {
                // Dynamic imports, reexports/weak/lazy/upward imports must use
                // only fixed Apple OS paths, never @loader_path/@rpath or CWD.
                let offset = u32le(c, 8)? as usize;
                if len < 24 || offset < 24 || !system_import(c.get(offset..)?) {
                    return None;
                }
            }
            0x8000001c | 0x27 | 0xe | 0xf => return None, // no RPATH, dyld environment, alternate loader
            _ => {}
        }
        at += len;
    }
    (at == end && signature).then_some(cpu)
}
fn valid_macho(b: &[u8], host: u32) -> bool {
    fn check(b: &[u8], host: u32) -> Option<bool> {
        let magic = u32be(b, 0)?;
        if !matches!(magic, 0xcafebabe | 0xcafebabf) {
            return Some(thin_cpu(b)? == host);
        }
        let wide = magic == 0xcafebabf;
        let width = if wide { 32usize } else { 20usize };
        let n = u32be(b, 4)? as usize;
        if !(1..=16).contains(&n) {
            return None;
        }
        let table_end = 8usize.checked_add(n.checked_mul(width)?)?;
        if table_end > b.len() {
            return None;
        }
        let mut seen = Vec::<(usize, usize, u32)>::with_capacity(n);
        for i in 0..n {
            let at = 8 + i * width;
            let cpu = u32be(b, at)?;
            let (offset, size, align) = if wide {
                (
                    usize::try_from(u64be(b, at + 8)?).ok()?,
                    usize::try_from(u64be(b, at + 16)?).ok()?,
                    u32be(b, at + 24)?,
                )
            } else {
                (
                    u32be(b, at + 8)? as usize,
                    u32be(b, at + 12)? as usize,
                    u32be(b, at + 16)?,
                )
            };
            let end = offset.checked_add(size)?;
            if align > 30
                || offset < table_end
                || size < 32
                || end > b.len()
                || offset % (1usize << align) != 0
                || seen
                    .iter()
                    .any(|&(lo, hi, old)| old == cpu || (offset < hi && lo < end))
            {
                return None;
            }
            if thin_cpu(b.get(offset..end)?)? != cpu
                || u32le(b.get(offset..end)?, 8)? != u32be(b, at + 4)?
            {
                return None;
            }
            seen.push((offset, end, cpu));
        }
        Some(seen.iter().any(|&(_, _, cpu)| cpu == host))
    }
    check(b, host).unwrap_or(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}
fn identify(f: &File) -> io::Result<Identity> {
    let m = f.metadata()?;
    Ok(Identity {
        dev: m.dev(),
        ino: m.ino(),
    })
}
// Darwin native ACL API from <sys/acl.h>. A positive _PC_EXTENDED_SECURITY_NP,
// local ownership-enforcing APFS/HFS and descriptor identity are required;
// ambiguous permission or retrieval errors never become a trust grant.
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_uint) -> *mut c_void;
    fn acl_free(acl: *mut c_void) -> libc::c_int;
}
fn protected(f: &File, directory: bool) -> io::Result<Identity> {
    let m = f.metadata()?;
    if m.uid() != 0 || m.mode() & 0o022 != 0 || (if directory { !m.is_dir() } else { !m.is_file() })
    {
        return Err(denied());
    }
    let mut fsinfo = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let fd = f.as_raw_fd();
    if unsafe { libc::fstatfs(fd, fsinfo.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let fsinfo = unsafe { fsinfo.assume_init() };
    if fsinfo.f_flags & libc::MNT_LOCAL as u32 == 0
        || fsinfo.f_flags & libc::MNT_IGNORE_OWNERSHIP as u32 != 0
    {
        return Err(denied());
    }
    let fsname = fsinfo.f_fstypename.map(|b| b as u8);
    let n = fsname.iter().position(|b| *b == 0).ok_or_else(denied)?;
    if !matches!(&fsname[..n], b"apfs" | b"hfs")
        || unsafe { libc::fpathconf(fd, libc::_PC_EXTENDED_SECURITY_NP) } != 1
    {
        return Err(denied());
    }
    // On an existing pinned object with supported extended security ENOENT
    // represents no ACL. Do not interpret other errors as no ACL; any returned
    // ACL is conservatively rejected (including otherwise harmless deny ACEs).
    let acl = unsafe { acl_get_fd_np(fd, 0x100) };
    if !acl.is_null() {
        unsafe { acl_free(acl) };
        return Err(denied());
    }
    if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
        return Err(denied());
    }
    if identify(f)?
        != (Identity {
            dev: m.dev(),
            ino: m.ino(),
        })
    {
        return Err(denied());
    }
    Ok(Identity {
        dev: m.dev(),
        ino: m.ino(),
    })
}
fn component(name: &str) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(denied());
    }
    CString::new(name).map_err(|_| denied())
}
struct Pin {
    file: File,
    id: Identity,
    directory: bool,
}
fn open_at(parent: libc::c_int, name: &str, directory: bool) -> io::Result<Pin> {
    let c = if parent == libc::AT_FDCWD && name == "/" {
        CString::new("/").unwrap()
    } else {
        component(name)?
    };
    // Prevent a device/fifo/socket open even before metadata verification.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent,
            c.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    let kind = if directory {
        libc::S_IFDIR
    } else {
        libc::S_IFREG
    };
    if stat.st_mode & libc::S_IFMT != kind || stat.st_uid != 0 || stat.st_mode & 0o022 != 0 {
        return Err(denied());
    }
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent, c.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let id = protected(&file, directory)?;
    if id.dev != stat.st_dev as u64 || id.ino != stat.st_ino as u64 {
        return Err(denied());
    }
    Ok(Pin {
        file,
        id,
        directory,
    })
}
fn roots() -> io::Result<Vec<Pin>> {
    let mut pins = vec![open_at(libc::AT_FDCWD, "/", true)?];
    for name in ["Applications", "SEGGER"] {
        pins.push(open_at(pins.last().unwrap().file.as_raw_fd(), name, true)?);
    }
    Ok(pins)
}
fn alias(parent: &Pin, name: &str) -> io::Result<Option<String>> {
    let name = component(name)?;
    let fd = parent.file.as_raw_fd();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(err)
        };
    }
    let st = unsafe { stat.assume_init() };
    if st.st_mode & libc::S_IFMT != libc::S_IFLNK {
        return Ok(None);
    }
    if st.st_uid != 0 {
        return Err(denied());
    }
    let mut bytes = [0u8; 1024];
    let n = unsafe { libc::readlinkat(fd, name.as_ptr(), bytes.as_mut_ptr().cast(), bytes.len()) };
    if n <= 0 || n as usize >= bytes.len() {
        return Err(denied());
    }
    let name = std::str::from_utf8(&bytes[..n as usize]).map_err(|_| denied())?;
    Ok(Some(name.to_owned()))
}
fn host_cpu() -> io::Result<u32> {
    if cfg!(target_arch = "x86_64") {
        Ok(CPU_X64)
    } else if cfg!(target_arch = "aarch64") {
        Ok(CPU_ARM64)
    } else {
        Err(denied())
    }
}
fn inspect_asset(pin: &Pin, expected: Option<[u8; 32]>) -> io::Result<([u8; 32], String)> {
    let meta = pin.file.metadata()?;
    if meta.len() == 0 || meta.len() > MAX_ASSET {
        return Err(denied());
    }
    let mut f = pin.file.try_clone()?;
    f.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(MAX_ASSET + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(denied());
    }
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    if !digest_matches(expected, hash) || !valid_macho(&bytes, host_cpu()?) {
        return Err(denied());
    }
    let after = pin.file.metadata()?;
    if after.len() != meta.len()
        || after.modified()? != meta.modified()?
        || protected(&pin.file, false)? != pin.id
    {
        return Err(denied());
    }
    let hex = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok((hash, hex))
}
fn signing_requirement(team: Option<&str>) -> io::Result<String> {
    if !profile_ok(None, team) {
        return Err(denied());
    }
    // The official legal organization is verified from SEGGER public license.
    // Exact Apple-issued certificate organization is still an installation
    // requirement, not an assertion that an actual Mac certificate has been
    // observed. Never match a substring or unsigned display metadata.
    let mut requirement = String::from(
        r#"=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.O] = "SEGGER Microcontroller GmbH""#,
    );
    if let Some(team) = team {
        requirement.push_str(&format!(r#" and certificate leaf[subject.OU] = "{team}""#));
    }
    Ok(requirement)
}
fn verify_signature(path: &Path, team: Option<&str>) -> io::Result<()> {
    // Apple's exact absolute system verifier. Digest and Mach-O were read
    // from protected descriptors before invoking it. The dynamic host digest
    // is never returned as an admitted candidate unless this verification
    // succeeds and the same identity/hash are rechecked.
    // OS trust evaluation may consult system services; no offline/fresh
    // revocation guarantee is claimed. Discard output to bound memory.
    let requirement = signing_requirement(team)?;
    let mut child = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--all-architectures", "-R"])
        .arg(requirement)
        .arg(path)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(denied())
                };
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(denied());
            }
        }
    }
}
fn open_release(release: &str, library: &str) -> io::Result<Vec<Pin>> {
    if !selection::release_name(release) || !library_name(library) {
        return Err(denied());
    }
    let mut pins = roots()?;
    pins.push(open_at(
        pins.last().unwrap().file.as_raw_fd(),
        release,
        true,
    )?);
    pins.push(open_at(
        pins.last().unwrap().file.as_raw_fd(),
        library,
        false,
    )?);
    Ok(pins)
}
pub(super) struct PreparedCandidate {
    pins: Vec<Pin>,
    path: PathBuf,
    release: String,
    library: String,
    expected: [u8; 32],
    digest: String,
    team: Option<String>,
    version: Option<u32>,
}
impl PreparedCandidate {
    pub(super) fn runtime_version(&self) -> Option<u32> {
        self.version
    }
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
    pub(super) fn sha256(&self) -> &str {
        &self.digest
    }
    pub(super) fn identity_key(&self) -> [u8; 24] {
        let mut result = [0; 24];
        let id = self.pins.last().unwrap().id;
        result[..8].copy_from_slice(&id.dev.to_le_bytes());
        result[8..16].copy_from_slice(&id.ino.to_le_bytes());
        result
    }
    fn verify_path(&self) -> io::Result<()> {
        let current = open_release(&self.release, &self.library)?;
        if self.pins.len() != current.len() {
            return Err(denied());
        }
        for (old, new) in self.pins.iter().zip(current.iter()) {
            if protected(&old.file, old.directory)? != old.id || new.id != old.id {
                return Err(denied());
            }
        }
        Ok(())
    }
    pub(super) fn revalidate(&self) -> io::Result<()> {
        self.verify_path()?;
        if inspect_asset(self.pins.last().unwrap(), Some(self.expected))?.1 != self.digest {
            return Err(denied());
        }
        verify_signature(&self.path, self.team.as_deref())?;
        self.verify_path()?;
        if inspect_asset(self.pins.last().unwrap(), Some(self.expected))?.1 != self.digest {
            return Err(denied());
        }
        Ok(())
    }
    /// Exact mapped file pathname and descriptor identities only. This is
    /// used for each resolved export before any vendor execution, between
    /// full verify_mapped_file/revalidate gates; it is not a signature check.
    pub(super) fn verify_mapped_identity(&self, path: &Path) -> io::Result<()> {
        // Raw OS-string equality deliberately rejects alternate textual paths,
        // including dot/extra separator normalization. Caller uses dyld image
        // observation, never a caller-supplied candidate path.
        if path.as_os_str() != self.path.as_os_str() {
            return Err(denied());
        }
        self.verify_path()
    }
    pub(super) fn verify_mapped_file(&self, path: &Path) -> io::Result<()> {
        self.verify_mapped_identity(path)?;
        self.revalidate()
    }
}
fn candidate(
    release: &str,
    expected: Option<[u8; 32]>,
    team: Option<&str>,
) -> io::Result<PreparedCandidate> {
    if !selection::release_name(release) {
        return Err(denied());
    }
    let mut pins = roots()?;
    pins.push(open_at(
        pins.last().unwrap().file.as_raw_fd(),
        release,
        true,
    )?);
    let library = match alias(pins.last().unwrap(), "libjlinkarm.dylib")? {
        Some(target) => library_target(&target, release)
            .ok_or_else(denied)?
            .to_owned(),
        None => "libjlinkarm.dylib".to_owned(),
    };
    pins.push(open_at(
        pins.last().unwrap().file.as_raw_fd(),
        &library,
        false,
    )?);
    let version = selection::expected_version(release, selection::library_version(&library))?;
    let (expected, digest) = inspect_asset(pins.last().unwrap(), expected)?;
    let path = Path::new(ROOT).join(release).join(&library);
    let prepared = PreparedCandidate {
        pins,
        path,
        release: release.to_owned(),
        library,
        expected,
        digest,
        team: team.map(str::to_owned),
        version,
    };
    prepared.revalidate()?;
    Ok(prepared)
}
pub(super) fn prepare_vendor_profile(
    expected_digest: Option<[u8; 32]>,
    expected_team_id: Option<&str>,
) -> io::Result<PreparedCandidate> {
    if !profile_ok(expected_digest, expected_team_id) {
        return Err(denied());
    }
    // The root-owned official alias is a selection hint only. Resolve it
    // to a single protected same-root versioned directory; reject escapes.
    let parents = roots()?;
    let parent = parents.last().unwrap();
    let release = if let Some(current) = alias(parent, "JLink")? {
        release_target(&current).ok_or_else(denied)?.to_owned()
    } else {
        match open_at(parent.file.as_raw_fd(), "JLink", true) {
            Ok(_) => "JLink".to_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                selection::installed_releases(Path::new(ROOT))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "no installed SEGGER release")
                    })?
            }
            Err(e) => return Err(e),
        }
    };
    candidate(&release, expected_digest, expected_team_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn thin(cpu: u32) -> Vec<u8> {
        let mut b = vec![0; 80];
        for (offset, value) in [
            (0, 0xfeedfacf_u32),
            (4, cpu),
            (12, 6),
            (16, 1),
            (20, 16),
            (32, 0x1d),
            (36, 16),
            (40, 48),
            (44, 32),
        ] {
            b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        b
    }
    #[test]
    fn macho_thin_and_fat_require_host_arch_and_valid_ranges() {
        let x = thin(CPU_X64);
        let a = thin(CPU_ARM64);
        assert!(valid_macho(&x, CPU_X64));
        assert!(!valid_macho(&x, CPU_ARM64));
        assert!(valid_macho(&a, CPU_ARM64));
        let mut fat = vec![0u8; 4096 * 2 + 80];
        fat[..4].copy_from_slice(&0xcafebabe_u32.to_be_bytes());
        fat[4..8].copy_from_slice(&2u32.to_be_bytes());
        for (at, cpu, offset, slice) in [(8, CPU_X64, 4096, &x), (28, CPU_ARM64, 8192, &a)] {
            fat[at..at + 4].copy_from_slice(&cpu.to_be_bytes());
            fat[at + 8..at + 12].copy_from_slice(&(offset as u32).to_be_bytes());
            fat[at + 12..at + 16].copy_from_slice(&(slice.len() as u32).to_be_bytes());
            fat[at + 16..at + 20].copy_from_slice(&12u32.to_be_bytes());
            fat[offset..offset + slice.len()].copy_from_slice(slice);
        }
        assert!(valid_macho(&fat, CPU_X64));
        assert!(valid_macho(&fat, CPU_ARM64));
        fat[36..40].copy_from_slice(&4096u32.to_be_bytes());
        assert!(!valid_macho(&fat, CPU_X64));
        let mut wrong = x.clone();
        wrong[12..16].copy_from_slice(&2u32.to_le_bytes());
        assert!(!valid_macho(&wrong, CPU_X64));
        let mut missing = x;
        missing[32..36].copy_from_slice(&0u32.to_le_bytes());
        assert!(!valid_macho(&missing, CPU_X64));
    }
    #[test]
    fn aliases_are_single_official_names_no_parent_or_escape() {
        assert_eq!(release_target("JLink_V980"), Some("JLink_V980"));
        assert_eq!(
            release_target("/Applications/SEGGER/JLink_V980"),
            Some("JLink_V980")
        );
        for bad in [
            "JLink_V",
            "../JLink_V980",
            "/tmp/JLink_V980",
            "JLink_V980/",
            "JLink_V980/../JLink_V980",
            "JLink_Vabc",
            "JLink_V980\\x",
        ] {
            assert!(release_target(bad).is_none(), "{bad}");
        }
        assert!(library_name("libjlinkarm.dylib"));
        assert!(library_name("libjlinkarm.9.80.0.dylib"));
        assert!(!library_name("../libjlinkarm.dylib"));
        assert!(!library_name("libjlinkarm.abc.dylib"));
        assert!(!library_name("libjlinkarm..dylib"));
        assert_eq!(
            library_target(
                "/Applications/SEGGER/JLink_V980/libjlinkarm.9.80.dylib",
                "JLink_V980"
            ),
            Some("libjlinkarm.9.80.dylib")
        );
        assert!(library_target("/tmp/libjlinkarm.9.80.dylib", "JLink_V980").is_none());
        assert!(library_target("../JLink_V981/libjlinkarm.9.80.dylib", "JLink_V980").is_none());
    }
    #[test]
    fn dependency_paths_reject_loader_redirection() {
        assert!(system_import(b"/usr/lib/libSystem.B.dylib\0"));
        assert!(system_import(
            b"/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation\0"
        ));
        for bad in [
            b"@rpath/libfoo.dylib\0".as_slice(),
            b"/usr/local/lib/other.dylib\0",
            b"/usr/lib/../local/lib/x.dylib\0",
            b"/usr/lib/no-terminator",
        ] {
            assert!(!system_import(bad));
        }
    }
    #[test]
    fn pinned_profile_requires_signed_vendor_even_when_digest_is_dynamic() {
        assert!(profile_ok(Some([1; 32]), Some("ABCDEFGHI0")));
        assert!(profile_ok(None, None));
        assert!(!profile_ok(Some([0; 32]), Some("ABCDEFGHI0")));
        assert!(!profile_ok(Some([1; 32]), Some("INVALID")));
        assert!(!profile_ok(Some([1; 32]), Some("ABCD\"EFGHI")));
        assert!(!profile_ok(Some([1; 32]), Some("abcdefghij")));
        assert!(digest_matches(None, [1; 32]));
        assert!(digest_matches(Some([1; 32]), [1; 32]));
        assert!(!digest_matches(None, [0; 32]));
        assert!(!digest_matches(Some([2; 32]), [1; 32]));
        let dynamic = signing_requirement(None).unwrap();
        assert!(dynamic.contains("anchor apple generic"));
        assert!(dynamic.contains("1.2.840.113635.100.6.1.13"));
        assert!(dynamic.contains(r#"certificate leaf[subject.O] = "SEGGER Microcontroller GmbH""#));
        let pinned = signing_requirement(Some("ABCDEFGHI0")).unwrap();
        assert!(pinned.starts_with(&dynamic));
        assert!(pinned.contains(r#"certificate leaf[subject.OU] = "ABCDEFGHI0""#));
        assert!(signing_requirement(Some("not a team")).is_err());
    }
}
