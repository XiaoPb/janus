//! Linux installed-only vendor library discovery. Explicit parent-side local
//! administrator trust can pin the installed digest; it is not independent SEGGER proof.
//! The loader must still be in a fresh sanitized worker and use only the
//! absolute verified path with RTLD_NOW|RTLD_LOCAL. Trusted system libraries
//! and the system dynamic loader remain part of the platform trust boundary.
use super::rtt_vendor_unix as selection;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

const ROOT: &str = "/opt/SEGGER";
const MAX_LIBRARY: u64 = 128 * 1024 * 1024;

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unverified SEGGER Linux installation",
    )
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unsupported SEGGER ELF library")
}
fn protected(m: &Metadata, owner: u32, directory: bool) -> bool {
    m.uid() == owner && m.mode() & 0o022 == 0 && if directory { m.is_dir() } else { m.is_file() }
}
fn local_filesystem(file: &File) -> io::Result<()> {
    let mut st = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(file.as_raw_fd(), st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // Explicit local, POSIX-permission-capable filesystems only. Unknown,
    // FUSE, network, overlay and permission-emulated volumes fail closed.
    match unsafe { st.assume_init() }.f_type as u64 & 0xffff_ffff {
        0xef53 | 0x58465342 | 0x9123683e | 0xf2f52010 | 0x2fc12fc1 => Ok(()),
        _ => Err(denied()),
    }
}
fn name(s: &OsStr) -> io::Result<CString> {
    let b = s.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(denied());
    }
    CString::new(b).map_err(|_| denied())
}
fn open_at(
    parent: &File,
    child: &OsStr,
    directory: bool,
    owner: u32,
    check_fs: bool,
) -> io::Result<File> {
    open_checked(
        parent.as_raw_fd(),
        &name(child)?,
        directory,
        owner,
        check_fs,
    )
}
fn open_checked(
    parent: libc::c_int,
    child: &CString,
    directory: bool,
    owner: u32,
    check_fs: bool,
) -> io::Result<File> {
    // Reject devices, FIFOs and sockets before opening, not after open().
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent,
            child.as_ptr(),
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
    if stat.st_mode & libc::S_IFMT != kind || stat.st_uid != owner || stat.st_mode & 0o022 != 0 {
        return Err(denied());
    }
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent, child.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let after = file.metadata()?;
    if !protected(&after, owner, directory)
        || after.dev() != stat.st_dev as u64
        || after.ino() != stat.st_ino as u64
    {
        return Err(denied());
    }
    if check_fs {
        local_filesystem(&file)?;
    }
    Ok(file)
}

fn link_at(parent: &File, child: &OsStr, owner: u32) -> io::Result<Option<PathBuf>> {
    let child = name(child)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            child.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFLNK {
        return Ok(None);
    }
    if stat.st_uid != owner {
        return Err(denied());
    }
    let mut buf = [0u8; 256];
    let n = unsafe {
        libc::readlinkat(
            parent.as_raw_fd(),
            child.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n <= 0 || n as usize >= buf.len() {
        return Err(denied());
    }
    Ok(Some(PathBuf::from(OsStr::from_bytes(&buf[..n as usize]))))
}
fn lib_name(s: &OsStr) -> bool {
    let b = s.as_bytes();
    b == b"libjlinkarm.so"
        || b.strip_prefix(b"libjlinkarm.so.").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 24
                && suffix.iter().all(|c| c.is_ascii_digit() || *c == b'.')
        })
}
fn same_directory_target<'a>(link: &'a Path, expected_parent: &Path) -> io::Result<&'a OsStr> {
    if link.is_absolute() {
        if link.parent() != Some(expected_parent) {
            return Err(denied());
        }
    } else if link.components().count() != 1 {
        return Err(denied());
    }
    let file = link.file_name().ok_or_else(denied)?;
    name(file)?;
    Ok(file)
}
fn choose_dir(
    parent: &File,
    base: &Path,
    owner: u32,
    check_fs: bool,
) -> io::Result<(File, PathBuf)> {
    // A root-owned official alias may name a same-root versioned release;
    // a protected real JLink directory is also valid. Never follow unknown
    // symlinks or load from an arbitrary environment/CWD path.
    let selected = if let Some(target) = link_at(parent, OsStr::new("JLink"), owner)? {
        let name = same_directory_target(&target, base)?
            .to_str()
            .ok_or_else(denied)?;
        if selection::release_version(name).is_none() {
            return Err(denied());
        }
        name.to_owned()
    } else {
        match open_at(parent, OsStr::new("JLink"), true, owner, check_fs) {
            Ok(dir) => return Ok((dir, base.join("JLink"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        selection::installed_releases(base)?
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no installed SEGGER release"))?
    };
    let dir = open_at(parent, OsStr::new(&selected), true, owner, check_fs)?;
    Ok((dir, base.join(selected)))
}

fn choose_lib(
    parent: &File,
    base: &Path,
    owner: u32,
    check_fs: bool,
) -> io::Result<(File, PathBuf)> {
    let mut selected = PathBuf::from("libjlinkarm.so");
    for _ in 0..4 {
        let child = selected.as_os_str();
        match link_at(parent, child, owner)? {
            Some(target) => {
                let s = same_directory_target(&target, base)?;
                if !lib_name(s) || s == child {
                    return Err(denied());
                }
                selected = PathBuf::from(s);
            }
            None => {
                return Ok((
                    open_at(parent, child, false, owner, check_fs)?,
                    base.join(child),
                ));
            }
        }
    }
    Err(denied())
}
fn same_object(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.size() == b.size()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn identity(m: &Metadata) -> [u8; 24] {
    let mut id = [0; 24];
    id[..8].copy_from_slice(&m.dev().to_le_bytes());
    id[8..16].copy_from_slice(&m.ino().to_le_bytes());
    id[16..].copy_from_slice(&m.size().to_le_bytes());
    id
}
fn read_verified(file: &File, digest: Option<[u8; 32]>, owner: u32) -> io::Result<[u8; 32]> {
    let before = file.metadata()?;
    if !protected(&before, owner, false)
        || digest == Some([0; 32])
        || before.size() <= 64
        || before.size() > MAX_LIBRARY
    {
        return Err(denied());
    }
    // Read through a new reference to the same open description; reset offset
    // for repeated verification. No reopening the original path.
    use std::io::{Seek, SeekFrom};
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    let mut data = Vec::with_capacity(before.size() as usize);
    reader.take(MAX_LIBRARY + 1).read_to_end(&mut data)?;
    let actual = <[u8; 32]>::from(Sha256::digest(&data));
    if data.len() as u64 != before.size()
        || !same_object(&before, &file.metadata()?)
        || actual == [0; 32]
        || digest.is_some_and(|expected| expected != actual)
    {
        return Err(denied());
    }
    inspect_elf(&data)?;
    Ok(actual)
}
fn u16_at(b: &[u8], n: usize) -> io::Result<u16> {
    b.get(n..n.checked_add(2).ok_or_else(invalid)?)
        .map(|s| u16::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(invalid)
}
fn u32_at(b: &[u8], n: usize) -> io::Result<u32> {
    b.get(n..n.checked_add(4).ok_or_else(invalid)?)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(invalid)
}
fn u64_at(b: &[u8], n: usize) -> io::Result<u64> {
    b.get(n..n.checked_add(8).ok_or_else(invalid)?)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(invalid)
}
fn slice(b: &[u8], offset: u64, len: u64) -> io::Result<&[u8]> {
    let start = usize::try_from(offset).map_err(|_| invalid())?;
    let end =
        usize::try_from(offset.checked_add(len).ok_or_else(invalid)?).map_err(|_| invalid())?;
    b.get(start..end).ok_or_else(invalid)
}
fn native_machine() -> u16 {
    if cfg!(target_arch = "x86_64") {
        62
    } else if cfg!(target_arch = "aarch64") {
        183
    } else {
        0
    }
}
fn inspect_elf(data: &[u8]) -> io::Result<()> {
    if data.get(..7) != Some(b"\x7fELF\x02\x01\x01")
        || !matches!(data.get(7), Some(0 | 3))
        || data.get(8) != Some(&0)
        || u16_at(data, 16)? != 3
        || native_machine() == 0
        || u16_at(data, 18)? != native_machine()
        || u32_at(data, 20)? != 1
        || u16_at(data, 52)? != 64
        || u16_at(data, 54)? != 56
    {
        return Err(invalid());
    }
    let count = u16_at(data, 56)? as u64;
    if !(1..=128).contains(&count) {
        return Err(invalid());
    }
    let table = slice(data, u64_at(data, 32)?, count * 56)?;
    let mut loads = Vec::new();
    let mut dynamic = None;
    for p in table.chunks_exact(56) {
        let ty = u32_at(p, 0)?;
        let offset = u64_at(p, 8)?;
        let va = u64_at(p, 16)?;
        let size = u64_at(p, 32)?;
        if ty == 1 || ty == 2 {
            slice(data, offset, size)?;
        }
        match ty {
            1 => {
                if size > u64_at(p, 40)? || va.checked_add(size).is_none() {
                    return Err(invalid());
                }
                loads.push((va, offset, size));
            }
            2 => {
                if dynamic.replace(slice(data, offset, size)?).is_some() {
                    return Err(invalid());
                }
            }
            3 => return Err(invalid()), // Executable interpreter, not a shared library.
            _ => {}
        }
    }
    let dyns = dynamic.ok_or_else(invalid)?;
    if dyns.is_empty() || dyns.len() % 16 != 0 || dyns.len() / 16 > 4096 {
        return Err(invalid());
    }
    let mut strings = None;
    let mut strings_len = None;
    let mut dependencies = Vec::new();
    let mut ended = false;
    for d in dyns.chunks_exact(16) {
        let tag = u64_at(d, 0)?;
        let val = u64_at(d, 8)?;
        match tag {
            0 => {
                ended = true;
                break;
            }
            1 => {
                if dependencies.len() >= 64 {
                    return Err(invalid());
                }
                dependencies.push(val);
            }
            5 => {
                if strings.replace(val).is_some() {
                    return Err(invalid());
                }
            }
            10 => {
                if strings_len.replace(val).is_some() {
                    return Err(invalid());
                }
            }
            // No embedded search paths, loader audit/filter or PIE flag.
            15 | 29 | 0x6ffffefb | 0x6ffffefc | 0x7ffffffd | 0x7fffffff => return Err(invalid()),
            0x6ffffffb if val & 0x08000000 != 0 => return Err(invalid()),
            _ => {}
        }
    }
    if !ended {
        return Err(invalid());
    }
    let address = strings.ok_or_else(invalid)?;
    let len = strings_len.ok_or_else(invalid)?;
    let mut candidates = loads.into_iter().filter_map(|(va, offset, size)| {
        let delta = address.checked_sub(va)?;
        if delta.checked_add(len)? > size {
            return None;
        }
        offset.checked_add(delta)
    });
    let offset = candidates.next().ok_or_else(invalid)?;
    if candidates.next().is_some() {
        return Err(invalid());
    }
    let strtab = slice(data, offset, len)?;
    for index in dependencies {
        let rest = strtab
            .get(usize::try_from(index).map_err(|_| invalid())?..)
            .ok_or_else(invalid)?;
        let n = rest.iter().position(|b| *b == 0).ok_or_else(invalid)?;
        // Bounded system-only SONAME allowlist. The exact package must still
        // remain subject to platform loader and ABI checks in the worker.
        if !matches!(
            &rest[..n],
            b"libc.so.6"
                | b"libdl.so.2"
                | b"libm.so.6"
                | b"libpthread.so.0"
                | b"librt.so.1"
                | b"libudev.so.1"
                | b"libusb-1.0.so.0"
                | b"libstdc++.so.6"
                | b"libgcc_s.so.1"
                | b"ld-linux-x86-64.so.2"
                | b"ld-linux-aarch64.so.1"
        ) {
            return Err(invalid());
        }
    }
    Ok(())
}
pub(super) struct PreparedCandidate {
    path: PathBuf,
    file: File,
    _dirs: Vec<File>,
    digest: [u8; 32],
    hex: String,
    stamp: Metadata,
    release: String,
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
        &self.hex
    }
    pub(super) fn identity_key(&self) -> [u8; 24] {
        identity(&self.stamp)
    }
    pub(super) fn revalidate(&self) -> io::Result<()> {
        self.verify_mapped_identity(&self.path)?;
        read_verified(&self.file, Some(self.digest), 0)?;
        self.verify_mapped_identity(&self.path)
    }
    /// Used for each export's dladdr pathname after the full pre-load check.
    /// Cheap identity/permission validation only; no hash or ELF parsing.
    pub(super) fn verify_mapped_identity(&self, path: &Path) -> io::Result<()> {
        if path != self.path {
            return Err(denied());
        }
        let (dirs, file, current_path) = open_install(Some(&self.release))?;
        let current = file.metadata()?;
        let pinned = self.file.metadata()?;
        if current_path != self.path
            || !protected(&pinned, 0, false)
            || !same_object(&current, &self.stamp)
            || !same_object(&pinned, &self.stamp)
            || dirs.len() != self._dirs.len()
        {
            return Err(denied());
        }
        for (old, new) in self._dirs.iter().zip(dirs.iter()) {
            let a = old.metadata()?;
            let b = new.metadata()?;
            if !protected(&a, 0, true) || a.dev() != b.dev() || a.ino() != b.ino() {
                return Err(denied());
            }
        }
        Ok(())
    }
    pub(super) fn verify_mapped_file(&self, path: &Path) -> io::Result<()> {
        if path != self.path {
            return Err(denied());
        }
        self.revalidate()
    }
}
fn open_install(release: Option<&str>) -> io::Result<(Vec<File>, File, PathBuf)> {
    let root = open_checked(libc::AT_FDCWD, &CString::new("/").unwrap(), true, 0, true)?;
    let opt = open_at(&root, OsStr::new("opt"), true, 0, true)?;
    let segger = open_at(&opt, OsStr::new("SEGGER"), true, 0, true)?;
    let (dir, base) = if let Some(release) = release {
        if !selection::release_name(release) {
            return Err(denied());
        }
        (
            open_at(&segger, OsStr::new(release), true, 0, true)?,
            Path::new(ROOT).join(release),
        )
    } else {
        choose_dir(&segger, Path::new(ROOT), 0, true)?
    };
    let (file, path) = choose_lib(&dir, &base, 0, true)?;
    Ok((vec![root, opt, segger, dir], file, path))
}

/// None is reserved for explicit local parent admission. Worker must pass Some.
pub(super) fn prepare_vendor_profile(
    expected_digest: Option<[u8; 32]>,
) -> io::Result<PreparedCandidate> {
    if expected_digest == Some([0; 32]) {
        return Err(denied());
    }
    let (dirs, file, path) = open_install(None)?;
    let release = path
        .parent()
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
        .ok_or_else(denied)?
        .to_owned();
    let library = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(denied)?;
    let version = selection::expected_version(&release, selection::library_version(library))?;
    let stamp = file.metadata()?;
    let actual_digest = read_verified(&file, expected_digest, 0)?;
    if !same_object(&stamp, &file.metadata()?) {
        return Err(denied());
    }
    Ok(PreparedCandidate {
        path,
        file,
        _dirs: dirs,
        digest: actual_digest,
        hex: actual_digest.iter().map(|b| format!("{b:02x}")).collect(),
        stamp,
        release,
        version,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn rejects_zero_and_untrusted_names() {
        assert!(prepare_vendor_profile(Some([0; 32])).is_err());
        assert!(lib_name(OsStr::new("libjlinkarm.so.9.80.0")));
        assert!(!lib_name(OsStr::new("libjlinkarm.so.bad")));
        assert!(same_directory_target(Path::new("../bad"), Path::new(ROOT)).is_err());
        assert!(same_directory_target(Path::new("/tmp/libjlinkarm.so"), Path::new(ROOT)).is_err());
        assert!(
            same_directory_target(Path::new("/opt/SEGGER/JLink_V980"), Path::new(ROOT)).is_ok()
        );
    }
    #[test]
    fn rejects_short_wrong_arch_and_wrong_type_elf() {
        assert!(inspect_elf(&[]).is_err());
        let mut b = [0u8; 64];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..18].copy_from_slice(&2u16.to_le_bytes());
        assert!(inspect_elf(&b).is_err());
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[18..20].copy_from_slice(&0xffffu16.to_le_bytes());
        assert!(inspect_elf(&b).is_err());
    }
    #[test]
    fn bounded_dynamic_table_rejects_search_paths_and_foreign_dependencies() {
        // Synthetic header/table structure only, not an executable fixture.
        if native_machine() == 0 {
            return;
        }
        let mut b = vec![0u8; 512];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[18..20].copy_from_slice(&native_machine().to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        b[64..68].copy_from_slice(&1u32.to_le_bytes());
        b[96..104].copy_from_slice(&512u64.to_le_bytes());
        b[104..112].copy_from_slice(&512u64.to_le_bytes());
        b[120..124].copy_from_slice(&2u32.to_le_bytes());
        b[128..136].copy_from_slice(&200u64.to_le_bytes());
        b[152..160].copy_from_slice(&80u64.to_le_bytes());
        for (i, (tag, val)) in [(5u64, 400u64), (10, 32), (1, 1), (0, 0), (0, 0)]
            .into_iter()
            .enumerate()
        {
            let off = 200 + 16 * i;
            b[off..off + 8].copy_from_slice(&tag.to_le_bytes());
            b[off + 8..off + 16].copy_from_slice(&val.to_le_bytes());
        }
        b[400..410].copy_from_slice(b"\0libc.so.6");
        assert!(inspect_elf(&b).is_ok());
        // This does not grant production trust: the synthetic bytes are never
        // loaded and the private helper uses only this test owner's identity.
        let path = std::env::temp_dir().join(format!(
            "janus-vendor-elf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            file.write_all(&b).unwrap();
            let owner = file.metadata().unwrap().uid();
            let expected = <[u8; 32]>::from(Sha256::digest(&b));
            assert_eq!(read_verified(&file, None, owner).unwrap(), expected);
            assert_eq!(
                read_verified(&file, Some(expected), owner).unwrap(),
                expected
            );
            assert!(read_verified(&file, Some([0; 32]), owner).is_err());
            assert!(read_verified(&file, Some([1; 32]), owner).is_err());
        }
        std::fs::remove_file(path).unwrap();

        b[248..256].copy_from_slice(&29u64.to_le_bytes());
        assert!(inspect_elf(&b).is_err());
        b[248..256].copy_from_slice(&0u64.to_le_bytes());
        b[401..410].copy_from_slice(b"badlib.so");
        assert!(inspect_elf(&b).is_err());
        b[401..410].copy_from_slice(b"libc.so.6");
        b[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(inspect_elf(&b).is_err());
    }

    #[test]
    fn synthetic_current_symlink_and_permissions() {
        // Isolated owner-matching fixture only; production always uses uid0
        // and the explicit local filesystem gate.
        let base = std::env::temp_dir().join(format!(
            "janus-vendor-linux-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        let version = base.join("JLink_V980");
        std::fs::create_dir(&version).unwrap();
        std::fs::set_permissions(&version, std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink("JLink_V980", base.join("JLink")).unwrap();
        let parent = File::open(&base).unwrap();
        let owner = parent.metadata().unwrap().uid();
        let (dir, path) = choose_dir(&parent, &base, owner, false).unwrap();
        assert_eq!(path, version);
        // Current official alias selection follows a new protected release.
        let other = base.join("JLink_V981");
        std::fs::create_dir(&other).unwrap();
        std::fs::remove_file(base.join("JLink")).unwrap();
        symlink("JLink_V981", base.join("JLink")).unwrap();
        assert_eq!(choose_dir(&parent, &base, owner, false).unwrap().1, other);
        std::fs::write(version.join("libjlinkarm.so.9"), b"test only").unwrap();
        std::fs::set_permissions(
            version.join("libjlinkarm.so.9"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        symlink("libjlinkarm.so.9", version.join("libjlinkarm.so")).unwrap();
        assert!(choose_lib(&dir, &version, owner, false).is_ok());
        // A FIFO in the protected fixture is rejected by the stat preflight.
        let fifo = version.join("libjlinkarm.so.8");
        let c = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(open_at(&dir, OsStr::new("libjlinkarm.so.8"), false, owner, false).is_err());
        std::fs::remove_file(&fifo).unwrap();
        std::fs::set_permissions(
            version.join("libjlinkarm.so.9"),
            std::fs::Permissions::from_mode(0o666),
        )
        .unwrap();
        assert!(choose_lib(&dir, &version, owner, false).is_err());
        std::fs::remove_file(version.join("libjlinkarm.so")).unwrap();
        symlink("/tmp/libjlinkarm.so", version.join("libjlinkarm.so")).unwrap();
        assert!(choose_lib(&dir, &version, owner, false).is_err());
        std::fs::remove_file(version.join("libjlinkarm.so")).unwrap();
        std::fs::remove_file(version.join("libjlinkarm.so.9")).unwrap();
        std::fs::remove_file(base.join("JLink")).unwrap();
        std::fs::remove_dir(&version).unwrap();
        // No alias: highest installed version is discovered.
        assert_eq!(choose_dir(&parent, &base, owner, false).unwrap().1, other);
        // A physical current directory is preferred and may have no name version.
        std::fs::create_dir(base.join("JLink")).unwrap();
        assert_eq!(
            choose_dir(&parent, &base, owner, false).unwrap().1,
            base.join("JLink")
        );
        std::fs::remove_dir(base.join("JLink")).unwrap();
        std::fs::remove_dir(&other).unwrap();
        std::fs::remove_dir(&base).unwrap();
    }
}
