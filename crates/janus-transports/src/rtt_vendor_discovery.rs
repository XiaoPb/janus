//! Read-only installed candidate observation and guarded load preparation.
//! Does not load or execute any DLL.
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Architecture {
    X64,
    X86,
    Arm64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeInfo {
    pub arch: Architecture,
    pub embedded_certificate: bool,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid PE candidate")
}
fn u16_at(b: &[u8], n: usize) -> u16 {
    u16::from_le_bytes(b[n..n + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(b[n..n + 4].try_into().unwrap())
}
pub fn inspect_pe(mut file: impl Read + Seek) -> io::Result<PeInfo> {
    let len = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Err(invalid());
    }
    let offset = u64::from(u32_at(&dos, 60));
    if !(64..=1024 * 1024).contains(&offset) || offset + 24 > len {
        return Err(invalid());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut coff = [0u8; 24];
    file.read_exact(&mut coff)?;
    if &coff[..4] != b"PE\0\0" || u16_at(&coff, 22) & 0x2000 == 0 {
        return Err(invalid());
    }
    let (arch, magic, n_dirs, data_dir) = match u16_at(&coff, 4) {
        0x8664 => (Architecture::X64, 0x20b, 108, 112),
        0x14c => (Architecture::X86, 0x10b, 92, 96),
        0xaa64 => (Architecture::Arm64, 0x20b, 108, 112),
        _ => return Err(invalid()),
    };
    let count = u16_at(&coff, 20) as usize;
    if count < n_dirs + 4 || count > 1024 || offset + 24 + count as u64 > len {
        return Err(invalid());
    }
    let mut opt = vec![0u8; count];
    file.read_exact(&mut opt)?;
    if u16_at(&opt, 0) != magic {
        return Err(invalid());
    }
    let dirs = u32_at(&opt, n_dirs);
    let embedded_certificate = if dirs <= 4 {
        false
    } else {
        let pos = data_dir + 4 * 8;
        if pos + 8 > opt.len() {
            return Err(invalid());
        }
        let start = u64::from(u32_at(&opt, pos));
        let size = u64::from(u32_at(&opt, pos + 4));
        if start == 0 && size == 0 {
            false
        } else {
            if start % 8 != 0
                || size < 8
                || start < offset + 24 + count as u64
                || start.checked_add(size).is_none_or(|end| end > len)
            {
                return Err(invalid());
            }
            file.seek(SeekFrom::Start(start))?;
            let mut cert = [0u8; 8];
            file.read_exact(&mut cert)?;
            if !(8..=size).contains(&u64::from(u32_at(&cert, 0))) || u16_at(&cert, 6) != 2 {
                return Err(invalid());
            }
            true
        }
    };
    Ok(PeInfo {
        arch,
        embedded_certificate,
    })
}

#[cfg(windows)]
pub mod windows_observation {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, File, OpenOptions},
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::{Component, Path, PathBuf, Prefix},
    };
    use windows::{
        Win32::{
            Foundation::{HANDLE, HWND},
            Security::{
                Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW},
                WinTrust::*,
            },
            Storage::FileSystem::GetDriveTypeW,
        },
        core::PCWSTR,
    };
    #[derive(Clone, Debug)]
    pub struct Candidate {
        pub release_dir: String,
        pub path: PathBuf,
        pub length: u64,
        pub sha256: String,
        pub info: PeInfo,
        pub cached_signature: SignatureObservation,
    }
    #[derive(Clone, Debug)]
    pub struct SignatureObservation {
        pub policy_code: i32,
        pub state_close_code: i32,
        pub observed_signer: Option<String>,
        pub signer_cert_sha256: Option<String>,
        pub publisher_verified: bool,
    }
    /// Plain local drive paths and normal components only; reject parents and
    /// reparse points before canonicalization. This is read-only observation,
    /// not a load-time identity guarantee in an adversarially writable directory.
    fn local_screen(path: &Path) -> io::Result<()> {
        let mut components = path.components();
        let drive = match components.next() {
            Some(Component::Prefix(x)) => match x.kind() {
                Prefix::Disk(d) => d,
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        };
        // A drive letter may be a mapped share or removable medium. Windows
        // DRIVE_FIXED is 3; reject before any filesystem read of its children.
        let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
            return Err(invalid());
        }
        if components.next() != Some(Component::RootDir) {
            return Err(invalid());
        }
        if !components.all(|c| matches!(c, Component::Normal(_))) {
            return Err(invalid());
        }
        // Inspect the parent before a child so a reparse directory cannot
        // redirect a child metadata request to a remote server.
        let ancestors = path.ancestors().collect::<Vec<_>>();
        for item in ancestors.into_iter().rev() {
            if !item.is_absolute() {
                continue;
            }
            if fs::symlink_metadata(item)?.file_attributes() & 0x400 != 0 {
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn plausible_version(name: &str) -> bool {
        if !name
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("JLink_V"))
        {
            return false;
        }
        let suffix = &name[7..];
        !suffix.is_empty()
            && suffix.len() <= 16
            && suffix.as_bytes()[0].is_ascii_digit()
            && suffix
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || x == b'.')
    }
    pub fn discover(root: &Path) -> io::Result<Vec<Candidate>> {
        local_screen(root)?;
        let real_root = fs::canonicalize(root)?;
        let mut result = Vec::new();
        for (index, entry) in fs::read_dir(root)?.enumerate() {
            if index >= 256 {
                return Err(invalid());
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !plausible_version(name) || !entry.file_type()?.is_dir() {
                continue;
            }
            local_screen(&entry.path())?;
            let candidate = entry.path().join("JLink_x64.dll");
            match local_screen(&candidate) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
            let real = fs::canonicalize(&candidate)?;
            if real.parent().and_then(Path::parent) != Some(real_root.as_path()) {
                return Err(invalid());
            }
            let mut file = File::open(&candidate)?;
            let before = file.metadata()?;
            if !before.is_file() || before.len() > 128 * 1024 * 1024 {
                return Err(invalid());
            }
            let info = inspect_pe(&mut file)?;
            if info.arch != Architecture::X64 {
                return Err(invalid());
            }
            file.seek(SeekFrom::Start(0))?;
            let mut hash = Sha256::new();
            let mut block = [0u8; 64 * 1024];
            let mut len_hashed = 0u64;
            loop {
                let n = file.read(&mut block)?;
                if n == 0 {
                    break;
                }
                len_hashed += n as u64;
                if len_hashed > before.len() {
                    return Err(invalid());
                }
                hash.update(&block[..n]);
            }
            if len_hashed != before.len() {
                return Err(invalid());
            }
            let sha256 = format!("{:x}", hash.finalize());
            let after = file.metadata()?;
            if before.len() != after.len() || before.modified()? != after.modified()? {
                return Err(invalid());
            }
            let cached_signature = offline_signature(&candidate, &file);
            result.push(Candidate {
                release_dir: name.into(),
                path: real,
                length: before.len(),
                sha256,
                info,
                cached_signature,
            });
        }
        result.sort_by(|a, b| a.release_dir.cmp(&b.release_dir));
        Ok(result)
    }
    const MAX_DLL: u64 = 128 * 1024 * 1024;
    fn denied() -> io::Error {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "vendor DLL eligibility check failed",
        )
    }
    #[repr(u8)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub enum RejectCause {
        Missing = 1,
        Path = 2,
        Acl = 3,
        Io = 4,
        Pe = 5,
        Version = 6,
        Unsigned = 7,
        Trust = 8,
        TrustClose = 9,
        Publisher = 10,
        Identity = 11,
        Conflict = 12,
        Exports = 13,
        Imports = 14,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Rejection {
        pub cause: RejectCause,
        pub code: u32,
        pub version: u32,
    }
    impl std::fmt::Display for Rejection {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "vendor eligibility: {:?} (0x{:08X})",
                self.cause, self.code
            )
        }
    }
    impl std::error::Error for Rejection {}
    fn rejection(cause: RejectCause, code: u32) -> io::Error {
        let kind = match cause {
            RejectCause::Missing => io::ErrorKind::NotFound,
            RejectCause::Io => io::ErrorKind::Other,
            _ => io::ErrorKind::PermissionDenied,
        };
        io::Error::new(
            kind,
            Rejection {
                cause,
                code,
                version: 0,
            },
        )
    }
    pub fn classify(e: &io::Error, fallback: RejectCause) -> Rejection {
        if let Some(r) = e.get_ref().and_then(|r| r.downcast_ref::<Rejection>()) {
            return *r;
        }
        Rejection {
            cause: if e.kind() == io::ErrorKind::NotFound {
                RejectCause::Missing
            } else {
                fallback
            },
            code: e.raw_os_error().unwrap_or(0) as u32,
            version: 0,
        }
    }
    fn classify_at(e: io::Error, fallback: RejectCause) -> io::Error {
        let r = classify(&e, fallback);
        io::Error::new(e.kind(), r)
    }
    fn with_version(e: io::Error, version: Option<[u16; 4]>, fallback: RejectCause) -> io::Error {
        let mut r = classify(&e, fallback);
        r.version = version.and_then(version_code).unwrap_or(0);
        io::Error::new(e.kind(), r)
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DiscoveryRejection {
        pub source: DiscoverySource,
        pub rejection: Rejection,
    }
    fn record(reports: &mut Vec<DiscoveryRejection>, source: DiscoverySource, e: &io::Error) {
        let rejection = classify(e, RejectCause::Io);
        // One record per source/category; bounded by the finite enum cross-product.
        if let Some(old) = reports
            .iter_mut()
            .find(|r| r.source == source && r.rejection.cause == rejection.cause)
        {
            if rejection.version > old.rejection.version {
                old.rejection = rejection;
            }
        } else {
            reports.push(DiscoveryRejection { source, rejection });
        }
    }
    pub fn version_code(version: [u16; 4]) -> Option<u32> {
        let [major, minor, patch, _] = version;
        if major == 0 || minor > 99 || patch > 99 {
            return None;
        }
        u32::from(major)
            .checked_mul(10_000)?
            .checked_add(u32::from(minor) * 100 + u32::from(patch))
    }
    fn digest_valid(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
    }
    fn reviewed_match(actual: &str, reviewed: &str) -> bool {
        digest_valid(actual) && digest_valid(reviewed) && actual.eq_ignore_ascii_case(reviewed)
    }
    #[cfg(test)]
    fn eligible(
        info: PeInfo,
        digest: &str,
        sign: &SignatureObservation,
        reviewed: &str,
        publisher: &str,
    ) -> bool {
        info.arch == Architecture::X64
            && info.embedded_certificate
            && reviewed_match(digest, reviewed)
            && sign.policy_code == 0
            && sign.state_close_code == 0
            && sign
                .signer_cert_sha256
                .as_deref()
                .is_some_and(|s| reviewed_match(s, publisher))
    }

    // Known folder instead of environment variables or caller-provided paths.
    fn installed_root() -> io::Result<PathBuf> {
        use windows::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{
                FOLDERID_ProgramFilesX64, KF_FLAG_DEFAULT_PATH, KF_FLAG_DONT_VERIFY,
                KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
            },
        };
        let ptr = unsafe {
            SHGetKnownFolderPath(
                &FOLDERID_ProgramFilesX64,
                KNOWN_FOLDER_FLAG(KF_FLAG_DEFAULT_PATH.0 | KF_FLAG_DONT_VERIFY.0),
                None,
            )
        }
        .map_err(|_| denied())?;
        let value = unsafe { ptr.to_string() }.map_err(|_| denied());
        unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
        Ok(PathBuf::from(value?).join("SEGGER"))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DiscoverySource {
        Standard,
        RegistryOfficial,
        RegistryUninstall,
        RegistryUser,
    }
    // Registry records are discovery hints, never evidence of trust. Reject
    // dangerous path syntax before accessing even the first child directory.
    fn registry_directory(value: &str) -> Option<PathBuf> {
        let value = value.trim_end_matches('\\');
        let bytes = value.as_bytes();
        if bytes.len() < 4
            || bytes.len() > 4096
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'\\'
        {
            return None;
        }
        if value[3..].split('\\').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || part.ends_with(['.', ' '])
                || reserved_device_name(part)
                || part.chars().any(|ch| {
                    ch.is_control()
                        || matches!(ch, ':' | '/' | '"' | '<' | '>' | '|' | '*' | '?' | '%')
                })
        }) {
            return None;
        }
        Some(PathBuf::from(value))
    }
    fn reserved_device_name(part: &str) -> bool {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    }
    fn segger_uninstall(publisher: &str, display: &str) -> bool {
        if !publisher.eq_ignore_ascii_case("SEGGER")
            && !publisher.eq_ignore_ascii_case("SEGGER Microcontroller GmbH")
        {
            return false;
        }
        let Some(version) = display.strip_prefix("J-Link V") else {
            return false;
        };
        let version = version
            .strip_suffix(" (64bit Windows)")
            .or_else(|| version.strip_suffix(" (32bit Windows)"))
            .unwrap_or(version);
        plausible_version(&format!("JLink_V{version}"))
    }
    #[derive(Default)]
    struct RegistryHints {
        official: Vec<PathBuf>,
        uninstall: Vec<PathBuf>,
        user: Vec<PathBuf>,
    }
    fn registry_hints() -> RegistryHints {
        use windows::{
            Win32::{Foundation::ERROR_SUCCESS, System::Registry::*},
            core::{PCWSTR, PWSTR, w},
        };
        struct Key(HKEY);
        impl Drop for Key {
            fn drop(&mut self) {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
        fn open(hive: HKEY, path: PCWSTR, view: REG_SAM_FLAGS) -> Option<Key> {
            let mut key = HKEY::default();
            let code = unsafe { RegOpenKeyExW(hive, path, None, KEY_READ | view, &mut key) };
            (code == ERROR_SUCCESS).then(|| Key(key))
        }
        fn value(key: HKEY, name: PCWSTR) -> Option<String> {
            let mut buf = [0u16; 4096];
            let mut bytes = (buf.len() * 2) as u32;
            if unsafe {
                RegGetValueW(
                    key,
                    PCWSTR::null(),
                    name,
                    RRF_RT_REG_SZ,
                    None,
                    Some(buf.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            } != ERROR_SUCCESS
                || bytes < 2
                || bytes % 2 != 0
            {
                return None;
            }
            let chars = buf.get(..bytes as usize / 2)?;
            if chars.last() != Some(&0) || chars[..chars.len() - 1].contains(&0) {
                return None;
            }
            String::from_utf16(&chars[..chars.len() - 1]).ok()
        }
        fn add(out: &mut Vec<PathBuf>, value: String) {
            if let Some(path) = registry_directory(&value)
                && !out.contains(&path)
            {
                out.push(path);
            }
        }
        let mut hints = RegistryHints::default();
        for (hive, user) in [(HKEY_LOCAL_MACHINE, false), (HKEY_CURRENT_USER, true)] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                if let Some(key) = open(hive, w!("SOFTWARE\\SEGGER\\J-Link"), view)
                    && let Some(path) = value(key.0, w!("InstallPath"))
                {
                    add(
                        if user {
                            &mut hints.user
                        } else {
                            &mut hints.official
                        },
                        path,
                    );
                }
                let Some(key) = open(
                    hive,
                    w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
                    view,
                ) else {
                    continue;
                };
                let mut entries = Vec::new();
                // Limit registry enumeration and discard incomplete results rather
                // than select an arbitrary prefix of an oversized candidate set.
                let mut complete = false;
                for index in 0..4096 {
                    let mut name = [0u16; 256];
                    let mut len = name.len() as u32;
                    let code = unsafe {
                        RegEnumKeyExW(
                            key.0,
                            index,
                            Some(PWSTR(name.as_mut_ptr())),
                            &mut len,
                            None,
                            None,
                            None,
                            None,
                        )
                    };
                    if code.0 == 259 {
                        complete = true;
                        break;
                    }
                    if code != ERROR_SUCCESS || len as usize >= name.len() {
                        break;
                    }
                    name[len as usize] = 0;
                    let Some(entry) = open(key.0, PCWSTR(name.as_ptr()), view) else {
                        continue;
                    };
                    let (Some(publisher), Some(display)) = (
                        value(entry.0, w!("Publisher")),
                        value(entry.0, w!("DisplayName")),
                    ) else {
                        continue;
                    };
                    if segger_uninstall(&publisher, &display)
                        && let Some(path) = value(entry.0, w!("InstallLocation"))
                    {
                        add(&mut entries, path);
                    }
                    if entries.len() > 64 {
                        break;
                    }
                }
                if complete {
                    let out = if user {
                        &mut hints.user
                    } else {
                        &mut hints.uninstall
                    };
                    for path in entries {
                        if !out.contains(&path) {
                            out.push(path);
                        }
                    }
                }
            }
        }
        hints
    }
    #[cfg(test)]
    fn accept_unique<T>(
        found: &mut Option<(Identity, T)>,
        id: Identity,
        candidate: T,
    ) -> io::Result<()> {
        match found {
            Some((old, _)) if *old != id => Err(denied()),
            Some(_) => Ok(()),
            None => {
                *found = Some((id, candidate));
                Ok(())
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Identity {
        volume: u64,
        id: [u8; 16],
    }
    fn identity(file: &File) -> io::Result<Identity> {
        use windows::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let mut value = FILE_ID_INFO::default();
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileIdInfo,
                (&raw mut value).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        }
        .map_err(|_| denied())?;
        Ok(Identity {
            volume: value.VolumeSerialNumber,
            id: value.FileId.Identifier,
        })
    }

    // Any effective allow ACE granting mutation to a non-system principal is
    // disqualifying (even if another deny ACE might restrict it). This
    // conservative policy intentionally fails closed on unfamiliar ACLs.
    fn dangerous(mask: u32) -> bool {
        const MUTATE: u32 = 0x1000_0000
            | 0x4000_0000
            | 0x0200_0000
            | 0x0001_0000
            | 0x0004_0000
            | 0x0008_0000
            | 0x0000_0002
            | 0x0000_0004
            | 0x0000_0010
            | 0x0000_0040
            | 0x0000_0100;
        mask & MUTATE != 0
    }
    fn trusted_acl(file: &File, volume_root: bool) -> io::Result<()> {
        use windows::{
            Win32::{
                Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree},
                Security::{
                    Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
                    *,
                },
            },
            core::w,
        };
        struct Local(*mut core::ffi::c_void);
        impl Drop for Local {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
                }
            }
        }
        let mut owner = PSID::default();
        let mut dacl = std::ptr::null_mut();
        let mut desc = PSECURITY_DESCRIPTOR::default();
        let status = unsafe {
            GetSecurityInfo(
                HANDLE(file.as_raw_handle()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut dacl),
                None,
                Some(&mut desc),
            )
        };
        let _descriptor = Local(desc.0);
        if status != ERROR_SUCCESS {
            return Err(rejection(RejectCause::Acl, status.0));
        }
        if dacl.is_null() || owner.0.is_null() || !unsafe { IsValidAcl(dacl) }.as_bool() {
            return Err(denied());
        }
        let mut installer = PSID::default();
        // Windows service SID for NT SERVICE\TrustedInstaller.
        unsafe {
            ConvertStringSidToSidW(
                w!("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"),
                &mut installer,
            )
        }
        .map_err(|_| denied())?;
        let _installer = Local(installer.0);
        let trusted = |sid: PSID| unsafe {
            !sid.0.is_null()
                && IsValidSid(sid).as_bool()
                && (IsWellKnownSid(sid, WinLocalSystemSid).as_bool()
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool()
                    || EqualSid(sid, installer).is_ok())
        };
        if !trusted(owner) {
            return Err(denied());
        }
        let n = unsafe { (*dacl).AceCount };
        if n > 1024 {
            return Err(denied());
        }
        for index in 0..u32::from(n) {
            let mut raw = std::ptr::null_mut();
            unsafe { GetAce(dacl, index, &mut raw) }.map_err(|_| denied())?;
            if raw.is_null() {
                return Err(denied());
            }
            let header = unsafe { &*raw.cast::<ACE_HEADER>() };
            if !matches!(header.AceType, 0 | 1) {
                return Err(denied());
            }
            let size = usize::from(header.AceSize);
            if size < 16 {
                return Err(denied());
            }
            if header.AceFlags & 8 != 0 || header.AceType == 1 {
                continue;
            }
            let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
            // At the already pinned volume root, creating a new sibling directory cannot
            // replace the selected existing child. Deny every other mutation bit.
            let mask = if volume_root {
                ace.Mask & !0x4
            } else {
                ace.Mask
            };
            if dangerous(mask) {
                let sid = (&raw const ace.SidStart).cast::<u8>();
                // A SID starts with revision/count, then six authority bytes
                // and four bytes per subauthority. Keep validation inside ACE.
                let count = unsafe { *sid.add(1) } as usize;
                if count > 15 || 8 + 8 + 4 * count > size || !trusted(PSID(sid.cast_mut().cast())) {
                    return Err(denied());
                }
            }
        }
        Ok(())
    }
    fn exclusive_read(path: &Path, directory: bool) -> io::Result<File> {
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        let mut options = OpenOptions::new();
        options
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | if directory { FILE_SHARE_WRITE.0 } else { 0 })
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT.0
                    | if directory {
                        FILE_FLAG_BACKUP_SEMANTICS.0
                    } else {
                        0
                    },
            );
        if directory {
            options.access_mode(0x0002_0000 | 0x80);
        }
        options.open(path)
    }
    fn exact_normalized_path(actual: &[u16], expected: &[u16]) -> bool {
        // Only ASCII case changes; never accept a short path, UNC path, extra
        // component, separator substitution or Unicode normalization.
        let lower = |n: u16| if (65..=90).contains(&n) { n + 32 } else { n };
        actual.len() == expected.len()
            && actual
                .iter()
                .zip(expected)
                .all(|(&a, &b)| lower(a) == lower(b))
    }
    fn case_variant_path(path: &Path, actual: &[u16]) -> Option<PathBuf> {
        // GetFinalPathNameByHandleW returns the DOS prefix. Its parent must
        // exactly equal the already pinned canonical parent (not an alias).
        if actual.get(..4)? != [92, 92, 63, 92] {
            return None;
        }
        let canonical = PathBuf::from(std::ffi::OsString::from_wide(&actual[4..]));
        let same_parent = match (path.parent(), canonical.parent()) {
            (None, None) => true, // fixed local volume root, independently opened
            (Some(a), Some(b)) => a.as_os_str().encode_wide().eq(b.as_os_str().encode_wide()),
            _ => false,
        };
        same_parent.then_some(canonical)
    }
    struct Pinned {
        path: PathBuf,
        file: File,
        id: Identity,
        directory: bool,
    }
    impl Pinned {
        fn open(path: PathBuf, directory: bool) -> io::Result<Self> {
            use windows::Win32::Storage::FileSystem::{
                GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW,
            };
            // Open one component at a time while earlier ancestors stay pinned.
            // OPEN_REPARSE_POINT enables detection, never dereference it.
            let file =
                exclusive_read(&path, directory).map_err(|e| classify_at(e, RejectCause::Io))?;
            let meta = file
                .metadata()
                .map_err(|e| classify_at(e, RejectCause::Io))?;
            if meta.file_attributes() & 0x400 != 0
                || directory != meta.is_dir()
                || !directory && !meta.is_file()
            {
                return Err(rejection(RejectCause::Path, 0));
            }
            // Confirm the normalized path is precisely the expected local
            // DOS path, not a device, alternate stream, or reparse redirect.
            let mut final_name = [0u16; 32768];
            let n = unsafe {
                GetFinalPathNameByHandleW(
                    HANDLE(file.as_raw_handle()),
                    &mut final_name,
                    GETFINALPATHNAMEBYHANDLE_FLAGS(0),
                )
            } as usize;
            if n == 0 || n >= final_name.len() {
                return Err(rejection(
                    RejectCause::Path,
                    io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32,
                ));
            }
            let mut expected = vec![b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
            expected.extend(path.as_os_str().encode_wide());
            if !exact_normalized_path(&final_name[..n], &expected) {
                return Err(rejection(RejectCause::Path, 0));
            }
            let id = identity(&file).map_err(|e| classify_at(e, RejectCause::Identity))?;
            let path = if final_name[..n] != expected {
                let canonical = case_variant_path(&path, &final_name[..n])
                    .ok_or_else(|| rejection(RejectCause::Path, 0))?;
                // Prior parent is pinned and its spelling was canonicalized
                // at its own step. Reopen only the normalized spelling of
                // this child, without following a final reparse point, and
                // require the same volume/file ID (case-sensitive NTFS safe).
                let same = exclusive_read(&canonical, directory)
                    .map_err(|e| classify_at(e, RejectCause::Path))?;
                let m = same
                    .metadata()
                    .map_err(|e| classify_at(e, RejectCause::Path))?;
                if m.file_attributes() & 0x400 != 0
                    || directory != m.is_dir()
                    || !directory && !m.is_file()
                    || identity(&same).map_err(|e| classify_at(e, RejectCause::Identity))? != id
                {
                    return Err(rejection(RejectCause::Identity, 0));
                }
                canonical
            } else {
                path
            };
            let volume_root = directory && path.components().count() == 2;
            trusted_acl(&file, volume_root).map_err(|e| classify_at(e, RejectCause::Acl))?;
            Ok(Self {
                path,
                file,
                id,
                directory,
            })
        }
        fn revalidate(&self) -> io::Result<()> {
            if identity(&self.file)? != self.id {
                return Err(denied());
            }
            let other = Self::open(self.path.clone(), self.directory)?;
            if other.id != self.id {
                return Err(denied());
            }
            Ok(())
        }
    }
    fn pin_root(root: &Path) -> io::Result<Vec<Pinned>> {
        // Validate syntax before any disk access; no network or parent traversal.
        let mut components = root.components();
        let drive = match components.next() {
            Some(Component::Prefix(x)) => match x.kind() {
                Prefix::Disk(d) => d,
                _ => return Err(denied()),
            },
            _ => return Err(denied()),
        };
        if components.next() != Some(Component::RootDir) {
            return Err(denied());
        }
        let drive_root = PathBuf::from(format!("{}:\\", char::from(drive)));
        let wide: Vec<u16> = drive_root
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } != 3 {
            return Err(denied());
        }
        let mut pinned = vec![Pinned::open(drive_root.clone(), true)?];
        let mut path = drive_root;
        for component in components {
            let Component::Normal(name) = component else {
                return Err(rejection(RejectCause::Path, 0));
            };
            path.push(name);
            let canonical_parent = &pinned.last().expect("pinned root").path;
            pinned.push(Pinned::open(canonical_parent.join(name), true)?);
        }
        if path != root {
            return Err(denied());
        }
        Ok(pinned)
    }
    pub const REQUIRED_EXPORTS: &[&str] = &[
        "JLINKARM_GetDLLVersion",
        "JLINKARM_ExecCommand",
        "JLINKARM_EMU_SelectByUSBSN",
        "JLINKARM_OpenEx",
        "JLINKARM_Close",
        "JLINKARM_GetFirmwareString",
        "JLINKARM_GetEmbeddedFWString",
        "JLINKARM_DEVICE_GetIndex",
        "JLINKARM_TIF_Select",
        "JLINKARM_SetSpeed",
        "JLINKARM_GetSpeed",
        "JLINKARM_IsConnected",
        "JLINKARM_Connect",
        "JLINKARM_IsHalted",
        "JLINKARM_IsOpen",
        "JLINK_RTTERMINAL_Control",
        "JLINK_RTTERMINAL_Read",
        "JLINK_RTTERMINAL_Write",
    ];
    #[derive(Clone, Copy)]
    struct PeSection {
        rva: u32,
        len: u32,
        raw: u32,
        bytes: u32,
        flags: u32,
    }
    fn verify_exports(file: &File) -> io::Result<()> {
        // Read only the bounded headers/tables; no load/foreign call until
        // actual native code exports (not forwarders) have been established.
        let mut f = file.try_clone()?;
        let len = f.metadata()?.len();
        fn read(f: &mut File, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
            f.seek(SeekFrom::Start(offset))?;
            f.read_exact(bytes)
        }
        let fail = || rejection(RejectCause::Exports, 0);
        let mut dos = [0u8; 64];
        read(&mut f, 0, &mut dos)?;
        let pe = u64::from(u32_at(&dos, 60));
        if &dos[..2] != b"MZ" || !(64..=1024 * 1024).contains(&pe) {
            return Err(fail());
        }
        let mut coff = [0u8; 24];
        read(&mut f, pe, &mut coff)?;
        let count = usize::from(u16_at(&coff, 6));
        let size = usize::from(u16_at(&coff, 20));
        if &coff[..4] != b"PE\0\0"
            || u16_at(&coff, 4) != 0x8664
            || !(1..=96).contains(&count)
            || !(128..=1024).contains(&size)
        {
            return Err(fail());
        }
        let mut opt = vec![0; size];
        read(&mut f, pe + 24, &mut opt)?;
        if u16_at(&opt, 0) != 0x20b || u32_at(&opt, 108) < 2 {
            return Err(fail());
        }
        let mut sections = Vec::new();
        for i in 0..count {
            let mut raw = [0u8; 40];
            read(&mut f, pe + 24 + size as u64 + 40 * i as u64, &mut raw)?;
            let s = PeSection {
                rva: u32_at(&raw, 12),
                len: u32_at(&raw, 8).max(u32_at(&raw, 16)),
                raw: u32_at(&raw, 20),
                bytes: u32_at(&raw, 16),
                flags: u32_at(&raw, 36),
            };
            if u64::from(s.raw) + u64::from(s.bytes) > len || s.rva.checked_add(s.len).is_none() {
                return Err(fail());
            }
            sections.push(s);
        }
        let mapped = |rva: u32, n: u32| -> Option<(u64, PeSection)> {
            let mut matches = sections.iter().filter_map(|s| {
                let off = rva.checked_sub(s.rva)?;
                (off.checked_add(n)? <= s.bytes && off.checked_add(n)? <= s.len)
                    .then_some((u64::from(s.raw) + u64::from(off), *s))
            });
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        };
        let read_rva = |f: &mut File, rva: u32, buf: &mut [u8]| -> io::Result<()> {
            let (o, _) =
                mapped(rva, u32::try_from(buf.len()).map_err(|_| fail())?).ok_or_else(fail)?;
            read(f, o, buf)
        };
        let text = |f: &mut File, rva: u32| -> io::Result<Vec<u8>> {
            let (o, s) = mapped(rva, 1).ok_or_else(fail)?;
            let cap = (s.bytes - (rva - s.rva)).min(128) as usize;
            let mut buf = vec![0; cap];
            read(f, o, &mut buf)?;
            let end = buf.iter().position(|b| *b == 0).ok_or_else(fail)?;
            buf.truncate(end);
            Ok(buf)
        };
        let (export_rva, export_size) = (u32_at(&opt, 112), u32_at(&opt, 116));
        let end = export_rva.checked_add(export_size).ok_or_else(fail)?;
        if export_rva == 0 || export_size < 40 {
            return Err(fail());
        }
        let mut ed = [0u8; 40];
        read_rva(&mut f, export_rva, &mut ed)?;
        let functions = u32_at(&ed, 20);
        let names = u32_at(&ed, 24);
        if !(1..=65536).contains(&functions) || !(1..=65536).contains(&names) {
            return Err(fail());
        }
        let mut name_table = vec![0; names as usize * 4];
        let mut ord_table = vec![0; names as usize * 2];
        let mut fn_table = vec![0; functions as usize * 4];
        read_rva(&mut f, u32_at(&ed, 32), &mut name_table)?;
        read_rva(&mut f, u32_at(&ed, 36), &mut ord_table)?;
        read_rva(&mut f, u32_at(&ed, 28), &mut fn_table)?;
        let mut found = vec![false; REQUIRED_EXPORTS.len()];
        for i in 0..names as usize {
            let n = text(&mut f, u32_at(&name_table, i * 4))?;
            let Some(index) = REQUIRED_EXPORTS.iter().position(|s| s.as_bytes() == n) else {
                continue;
            };
            let ordinal = usize::from(u16_at(&ord_table, 2 * i));
            if found[index] || ordinal >= functions as usize {
                return Err(rejection(RejectCause::Exports, index as u32 + 1));
            }
            let address = u32_at(&fn_table, 4 * ordinal);
            if address == 0
                || (export_rva..end).contains(&address)
                || mapped(address, 1).is_none_or(|(_, s)| s.flags & 0x2000_0000 == 0)
            {
                return Err(rejection(RejectCause::Exports, index as u32 + 1));
            }
            found[index] = true;
        }
        if let Some(index) = found.iter().position(|v| !*v) {
            return Err(rejection(RejectCause::Exports, index as u32 + 1));
        }
        // The actual loader remains System32-only. Reject path-bearing import
        // names and malformed tables before LoadLibrary, not after DllMain.
        let imports = |file: &mut File, rva: u32, size: u32, delay: bool| -> io::Result<()> {
            if rva == 0 && size == 0 {
                return Ok(());
            }
            let step = if delay { 32 } else { 20 };
            let fail = || rejection(RejectCause::Imports, 0);
            if rva == 0 || !(step..=step * 512).contains(&size) {
                return Err(fail());
            }
            for offset in (0..size - step + 1).step_by(step as usize) {
                let mut descriptor = vec![0; step as usize];
                read_rva(
                    file,
                    rva.checked_add(offset).ok_or_else(fail)?,
                    &mut descriptor,
                )
                .map_err(|_| fail())?;
                if descriptor.iter().all(|v| *v == 0) {
                    return Ok(());
                }
                // Delay import descriptors must be RVA-based, never an
                // uncontrolled VA/alternate pathname.
                if delay && u32_at(&descriptor, 0) != 1 {
                    return Err(fail());
                }
                let name = text(file, u32_at(&descriptor, if delay { 4 } else { 12 }))
                    .map_err(|_| fail())?;
                if !name
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
                    || !name.to_ascii_lowercase().ends_with(b".dll")
                    || name.windows(2).any(|w| w == b"..")
                {
                    return Err(fail());
                }
            }
            Err(fail())
        };
        imports(&mut f, u32_at(&opt, 120), u32_at(&opt, 124), false)?;
        if u32_at(&opt, 108) > 13 {
            if opt.len() < 224 {
                return Err(rejection(RejectCause::Imports, 0));
            }
            imports(&mut f, u32_at(&opt, 216), u32_at(&opt, 220), true)?;
        }
        Ok(())
    }
    fn hash_pe(file: &File) -> io::Result<(PeInfo, String)> {
        let mut file = file.try_clone()?;
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_DLL {
            return Err(denied());
        }
        let info = inspect_pe(&mut file)?;
        file.seek(SeekFrom::Start(0))?;
        let mut hasher = Sha256::new();
        let mut block = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let len = file.read(&mut block)?;
            if len == 0 {
                break;
            }
            total += len as u64;
            if total > before.len() {
                return Err(denied());
            }
            hasher.update(&block[..len]);
        }
        let after = file.metadata()?;
        if total != before.len()
            || before.len() != after.len()
            || before.modified()? != after.modified()?
        {
            return Err(denied());
        }
        Ok((info, format!("{:x}", hasher.finalize())))
    }

    // The path is the already guarded, non-reparse DLL and remains pinned
    // against writes/deletion while Windows reads its fixed version resource.
    fn file_version(asset: &Pinned) -> io::Result<[u16; 4]> {
        use windows::{
            Win32::Storage::FileSystem::{
                GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
            },
            core::w,
        };
        let name: Vec<u16> = asset
            .path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let len = unsafe { GetFileVersionInfoSizeW(PCWSTR(name.as_ptr()), None) };
        if !(1..=1024 * 1024).contains(&len) {
            return Err(denied());
        }
        // DWORD-aligned storage; query returns a pointer into this same buffer.
        let mut bytes = vec![0u32; (len as usize).div_ceil(4)];
        unsafe { GetFileVersionInfoW(PCWSTR(name.as_ptr()), None, len, bytes.as_mut_ptr().cast()) }
            .map_err(|_| denied())?;
        let mut data = std::ptr::null_mut();
        let mut size = 0;
        if !unsafe { VerQueryValueW(bytes.as_ptr().cast(), w!("\\"), &mut data, &mut size) }
            .as_bool()
            || data.is_null()
        {
            return Err(denied());
        }
        let at = (data as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .ok_or_else(denied)?;
        if (size as usize) < size_of::<VS_FIXEDFILEINFO>()
            || at
                .checked_add(size_of::<VS_FIXEDFILEINFO>())
                .is_none_or(|end| end > len as usize)
        {
            return Err(denied());
        }
        let info = unsafe { data.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
        if info.dwSignature != 0xfeef04bd || info.dwFileType != 2 {
            return Err(denied());
        }
        Ok([
            (info.dwFileVersionMS >> 16) as u16,
            info.dwFileVersionMS as u16,
            (info.dwFileVersionLS >> 16) as u16,
            info.dwFileVersionLS as u16,
        ])
    }
    /// Prepared guard owns exact file and directory handles. It is not a
    /// loaded module. Keep alive across worker revalidation and loading.
    /// Cached Authenticode success is NOT a fresh revocation guarantee.
    pub struct PreparedCandidate {
        ancestors: Vec<Pinned>,
        release: Pinned,
        asset: Pinned,
        reviewed: String,
        publisher: Option<String>,
        version: Option<[u16; 4]>,
        source: DiscoverySource,
    }
    impl PreparedCandidate {
        pub fn source(&self) -> DiscoverySource {
            self.source
        }
        pub fn identity_key(&self) -> [u8; 24] {
            let mut key = [0u8; 24];
            key[..8].copy_from_slice(&self.asset.id.volume.to_le_bytes());
            key[8..].copy_from_slice(&self.asset.id.id);
            key
        }
        pub fn verify_mapped_file(&self, path: &Path) -> io::Result<()> {
            let current = exclusive_read(path, false)?;
            if identity(&current)? != self.asset.id {
                return Err(denied());
            }
            self.revalidate()
        }
        pub fn path(&self) -> &Path {
            &self.asset.path
        }
        pub fn sha256(&self) -> &str {
            &self.reviewed
        }
        pub fn version(&self) -> Option<[u16; 4]> {
            self.version
        }
        pub fn runtime_version(&self) -> Option<u32> {
            self.version.and_then(version_code)
        }
        /// Check the same pinned identity, ACL, digest, and leaf signer again
        /// immediately before load; caller must retain this guard through load.
        pub fn revalidate(&self) -> io::Result<()> {
            for pin in self.ancestors.iter().chain([&self.release, &self.asset]) {
                pin.revalidate()?;
            }
            if let Some(version) = self.version
                && file_version(&self.asset)? != version
            {
                return Err(denied());
            }
            let (info, digest) = hash_pe(&self.asset.file)?;
            let signature = offline_signature(&self.asset.path, &self.asset.file);
            validate_signature(
                info,
                &digest,
                &signature,
                Some(&self.reviewed),
                self.publisher.as_deref(),
            )
        }
    }

    /// Search protected installed directories from the known folder or
    /// registry hints; accept a unique reviewed digest and leaf certificate.
    /// No caller path, dynamic cert acceptance, or trust override.
    #[cfg(test)]
    pub fn prepare_vendor_candidate(
        reviewed_sha256: &str,
        reviewed_signer_sha256: &str,
    ) -> io::Result<PreparedCandidate> {
        if !digest_valid(reviewed_sha256) {
            return Err(denied());
        }
        prepare(None, Some(reviewed_sha256), reviewed_signer_sha256)
    }

    /// Exactly one protected installed DLL matching the reviewed fixed file
    /// version and leaf certificate. Its actual digest is dynamically pinned
    /// and must remain unchanged through worker load.
    #[cfg(test)]
    pub fn prepare_vendor_profile(
        version: [u16; 4],
        reviewed_signer_sha256: &str,
    ) -> io::Result<PreparedCandidate> {
        prepare(Some(version), None, reviewed_signer_sha256)
    }

    #[cfg(test)]
    fn prepare(
        version: Option<[u16; 4]>,
        reviewed_sha256: Option<&str>,
        signer: &str,
    ) -> io::Result<PreparedCandidate> {
        if !digest_valid(signer) {
            return Err(denied());
        }
        select_install(version, reviewed_sha256, Some(signer), &mut Vec::new())
    }
    /// Windows runtime versions are not an allowlist: only actual signed
    /// installed candidates with every necessary API can be admitted.
    pub fn prepare_vendor_runtime() -> (io::Result<PreparedCandidate>, Vec<DiscoveryRejection>) {
        let mut reports = Vec::new();
        let result = select_install(None, None, None, &mut reports);
        (result, reports)
    }
    fn select_install(
        version: Option<[u16; 4]>,
        reviewed_sha256: Option<&str>,
        signer: Option<&str>,
        reports: &mut Vec<DiscoveryRejection>,
    ) -> io::Result<PreparedCandidate> {
        if !cfg!(target_arch = "x86_64") {
            return Err(rejection(RejectCause::Pe, 0));
        }
        let hints = registry_hints();
        fn select(
            paths: Vec<(PathBuf, DiscoverySource)>,
            version: Option<[u16; 4]>,
            digest: Option<&str>,
            signer: Option<&str>,
            reports: &mut Vec<DiscoveryRejection>,
        ) -> io::Result<Option<PreparedCandidate>> {
            let mut found: Option<PreparedCandidate> = None;
            let mut ambiguous = false;
            for (directory, source) in paths {
                match prepare_at_policy(&directory, source, version, digest, signer) {
                    Ok(candidate) => {
                        if let Some(old) = &found {
                            if old.asset.id == candidate.asset.id {
                                continue;
                            }
                            // Prefer the greatest verified actual version
                            // inside the same discovery tier. Never choose
                            // arbitrary different files for the same version.
                            if signer.is_none() && candidate.version() > old.version() {
                                found = Some(candidate);
                                ambiguous = false;
                            } else if signer.is_some() || candidate.version() == old.version() {
                                ambiguous = true;
                            }
                        } else {
                            found = Some(candidate);
                        }
                    }
                    Err(e) => record(reports, source, &e),
                }
            }
            if ambiguous {
                let e = rejection(RejectCause::Conflict, 0);
                if let Some(c) = found.as_ref() {
                    record(reports, c.source, &e);
                }
                return Err(e);
            }
            Ok(found)
        }
        if let Some(found) = select(
            hints
                .official
                .into_iter()
                .map(|p| (p, DiscoverySource::RegistryOfficial))
                .collect(),
            version,
            reviewed_sha256,
            signer,
            reports,
        )? {
            return Ok(found);
        }
        let mut machine = Vec::new();
        match installed_root().and_then(|root| {
            let pins = pin_root(&root).map_err(|e| classify_at(e, RejectCause::Path))?;
            let entries = fs::read_dir(&root)?;
            Ok((pins, entries))
        }) {
            Ok((_pins, entries)) => {
                let mut complete = true;
                for (index, entry) in entries.enumerate() {
                    if index >= 256 {
                        complete = false;
                        break;
                    }
                    let Ok(entry) = entry else {
                        complete = false;
                        break;
                    };
                    if entry.file_name().to_str().is_some_and(|name| {
                        plausible_version(name) || name.eq_ignore_ascii_case("JLink")
                    }) {
                        machine.push((entry.path(), DiscoverySource::Standard));
                    }
                }
                if !complete {
                    machine.clear();
                    record(
                        reports,
                        DiscoverySource::Standard,
                        &rejection(RejectCause::Io, 0),
                    );
                }
            }
            Err(e) => record(reports, DiscoverySource::Standard, &e),
        }
        machine.extend(
            hints
                .uninstall
                .into_iter()
                .map(|p| (p, DiscoverySource::RegistryUninstall)),
        );
        if let Some(found) = select(machine, version, reviewed_sha256, signer, reports)? {
            return Ok(found);
        }
        if let Some(found) = select(
            hints
                .user
                .into_iter()
                .map(|p| (p, DiscoverySource::RegistryUser))
                .collect(),
            version,
            reviewed_sha256,
            signer,
            reports,
        )? {
            return Ok(found);
        }
        let best = reports
            .iter()
            .max_by_key(|r| {
                (
                    r.rejection.cause != RejectCause::Missing,
                    match r.source {
                        DiscoverySource::RegistryOfficial => 3,
                        DiscoverySource::Standard | DiscoverySource::RegistryUninstall => 2,
                        DiscoverySource::RegistryUser => 1,
                    },
                    r.rejection.version,
                    r.rejection.cause,
                )
            })
            .map(|r| r.rejection)
            .unwrap_or(Rejection {
                cause: RejectCause::Missing,
                code: 0,
                version: 0,
            });
        Err(rejection(best.cause, best.code))
    }
    #[cfg(test)]
    fn prepare_at(
        dir: &Path,
        source: DiscoverySource,
        version: Option<[u16; 4]>,
        digest: Option<&str>,
        signer: &str,
    ) -> io::Result<PreparedCandidate> {
        prepare_at_policy(dir, source, version, digest, Some(signer))
    }
    fn validate_signature(
        info: PeInfo,
        digest: &str,
        sign: &SignatureObservation,
        reviewed: Option<&str>,
        signer: Option<&str>,
    ) -> io::Result<()> {
        if info.arch != Architecture::X64 {
            return Err(rejection(RejectCause::Pe, 0));
        }
        if !info.embedded_certificate {
            return Err(rejection(RejectCause::Unsigned, 0));
        }
        if !reviewed_match(digest, reviewed.unwrap_or(digest)) {
            return Err(rejection(RejectCause::Identity, 0));
        }
        if sign.policy_code != 0 {
            return Err(rejection(RejectCause::Trust, sign.policy_code as u32));
        }
        if sign.state_close_code != 0 {
            return Err(rejection(
                RejectCause::TrustClose,
                sign.state_close_code as u32,
            ));
        }
        let verified = if let Some(s) = signer {
            sign.signer_cert_sha256
                .as_deref()
                .is_some_and(|actual| reviewed_match(actual, s))
        } else {
            sign.publisher_verified
        };
        if !verified {
            return Err(rejection(RejectCause::Publisher, 0));
        }
        Ok(())
    }
    fn prepare_at_policy(
        dir: &Path,
        source: DiscoverySource,
        version: Option<[u16; 4]>,
        reviewed_sha256: Option<&str>,
        signer: Option<&str>,
    ) -> io::Result<PreparedCandidate> {
        let mut ancestors = pin_root(dir).map_err(|e| classify_at(e, RejectCause::Path))?;
        let release = ancestors
            .pop()
            .ok_or_else(|| rejection(RejectCause::Path, 0))?;
        if ancestors.is_empty() {
            return Err(rejection(RejectCause::Path, 0));
        }
        let asset = Pinned::open(release.path.join("JLink_x64.dll"), false)?;
        let (info, digest) = hash_pe(&asset.file).map_err(|e| classify_at(e, RejectCause::Pe))?;
        let actual_version = if version.is_some() || signer.is_none() {
            let actual = file_version(&asset).map_err(|e| classify_at(e, RejectCause::Version))?;
            if version.is_some_and(|v| actual != v) || version_code(actual).is_none() {
                return Err(rejection(
                    RejectCause::Version,
                    version_code(actual).unwrap_or(0),
                ));
            }
            Some(actual)
        } else {
            None
        };
        let signature = offline_signature(&asset.path, &asset.file);
        validate_signature(info, &digest, &signature, reviewed_sha256, signer)
            .map_err(|e| with_version(e, actual_version, RejectCause::Trust))?;
        if signer.is_none() {
            verify_exports(&asset.file)
                .map_err(|e| with_version(e, actual_version, RejectCause::Exports))?;
        }
        let prepared = PreparedCandidate {
            ancestors,
            release,
            asset,
            reviewed: digest,
            publisher: signer.map(str::to_owned),
            version: actual_version,
            source,
        };
        prepared
            .revalidate()
            .map_err(|e| classify_at(e, RejectCause::Identity))?;
        Ok(prepared)
    }
    // The actual common issuing CA in both independently valid installed
    // SEGGER signatures (7.94i and 9.80). Not a subject / issuer display-name
    // allowlist. WinVerifyTrust must verify the signed file and signer chain.
    const SEGGER_ISSUING_CA_SHA256: &str =
        "46011EDE1C147EB2BC731A539B7C047B7EE93E48B9D3C3BA710CE132BBDFAC6B";
    fn publisher_fields_match(fields: &[(&str, String)], ca: &str, code_sign: bool) -> bool {
        if !code_sign || !reviewed_match(ca, SEGGER_ISSUING_CA_SHA256) {
            return false;
        }
        [
            ("2.5.4.3", "SEGGER Microcontroller GmbH"),
            ("2.5.4.10", "SEGGER Microcontroller GmbH"),
            ("2.5.4.6", "DE"),
            ("2.5.4.7", "Monheim am Rhein"),
        ]
        .iter()
        .all(|(oid, expected)| {
            let mut values = fields.iter().filter(|(actual, _)| actual == oid);
            values.next().is_some_and(|(_, value)| value == expected) && values.next().is_none()
        })
    }
    fn publisher_chain(
        signer: *mut windows::Win32::Security::WinTrust::CRYPT_PROVIDER_SGNR,
    ) -> bool {
        use windows::Win32::Security::Cryptography::*;
        let Some((leaf, issuer)) = (|| unsafe {
            let leaf = WTHelperGetProvCertFromChain(signer, 0)
                .as_ref()?
                .pCert
                .as_ref()?;
            let issuer = WTHelperGetProvCertFromChain(signer, 1)
                .as_ref()?
                .pCert
                .as_ref()?;
            Some((leaf, issuer))
        })() else {
            return false;
        };
        if issuer.pbCertEncoded.is_null() || !(1..=1024 * 1024).contains(&issuer.cbCertEncoded) {
            return false;
        }
        let ca = format!(
            "{:x}",
            Sha256::digest(unsafe {
                std::slice::from_raw_parts(issuer.pbCertEncoded, issuer.cbCertEncoded as usize)
            })
        );
        if !reviewed_match(&ca, SEGGER_ISSUING_CA_SHA256) {
            return false;
        }
        let Some(info) = (unsafe { leaf.pCertInfo.as_ref() }) else {
            return false;
        };
        let subject = &info.Subject;
        if subject.pbData.is_null() || !(1..=64 * 1024).contains(&subject.cbData) {
            return false;
        }
        let der = unsafe { std::slice::from_raw_parts(subject.pbData, subject.cbData as usize) };
        let mut size = 0;
        let encoding = X509_ASN_ENCODING;
        if unsafe { CryptDecodeObjectEx(encoding, X509_NAME, der, 0, None, None, &mut size) }
            .is_err()
            || !(std::mem::size_of::<CERT_NAME_INFO>() as u32..=64 * 1024).contains(&size)
        {
            return false;
        }
        let mut buf = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        if unsafe {
            CryptDecodeObjectEx(
                encoding,
                X509_NAME,
                der,
                0,
                None,
                Some(buf.as_mut_ptr().cast()),
                &mut size,
            )
        }
        .is_err()
        {
            return false;
        }
        let name = unsafe { &*buf.as_ptr().cast::<CERT_NAME_INFO>() };
        if name.rgRDN.is_null() || !(1..=64).contains(&name.cRDN) {
            return false;
        }
        let mut fields = Vec::new();
        for rdn in unsafe { std::slice::from_raw_parts(name.rgRDN, name.cRDN as usize) } {
            if rdn.rgRDNAttr.is_null() || !(1..=64).contains(&rdn.cRDNAttr) {
                return false;
            }
            for attr in unsafe { std::slice::from_raw_parts(rdn.rgRDNAttr, rdn.cRDNAttr as usize) }
            {
                if attr.pszObjId.is_null() {
                    return false;
                }
                let oid = unsafe { std::ffi::CStr::from_ptr(attr.pszObjId.0.cast()) };
                let Some(key) = ["2.5.4.3", "2.5.4.10", "2.5.4.6", "2.5.4.7"]
                    .into_iter()
                    .find(|key| oid.to_bytes() == key.as_bytes())
                else {
                    continue;
                };
                let mut text = [0u16; 128];
                let n =
                    unsafe { CertRDNValueToStrW(attr.dwValueType, &attr.Value, Some(&mut text)) }
                        as usize;
                if n < 2 || n > text.len() || text[n - 1] != 0 {
                    return false;
                }
                let Ok(value) = String::from_utf16(&text[..n - 1]) else {
                    return false;
                };
                fields.push((key, value));
            }
        }
        let code_sign = |cert: &CERT_CONTEXT| {
            let mut len = 0;
            if unsafe {
                CertGetEnhancedKeyUsage(
                    cert,
                    CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG.0,
                    None,
                    &mut len,
                )
            }
            .is_err()
                || !(std::mem::size_of::<CTL_USAGE>() as u32..=64 * 1024).contains(&len)
            {
                return false;
            }
            let mut buf = vec![0usize; (len as usize).div_ceil(std::mem::size_of::<usize>())];
            if unsafe {
                CertGetEnhancedKeyUsage(
                    cert,
                    CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG.0,
                    Some(buf.as_mut_ptr().cast()),
                    &mut len,
                )
            }
            .is_err()
            {
                return false;
            }
            let usage = unsafe { &*buf.as_ptr().cast::<CTL_USAGE>() };
            if usage.rgpszUsageIdentifier.is_null() || !(1..=64).contains(&usage.cUsageIdentifier) {
                return false;
            }
            unsafe {
                std::slice::from_raw_parts(
                    usage.rgpszUsageIdentifier,
                    usage.cUsageIdentifier as usize,
                )
            }
            .iter()
            .any(|x| {
                !x.is_null()
                    && unsafe { std::ffi::CStr::from_ptr(x.0.cast()) }.to_bytes()
                        == b"1.3.6.1.5.5.7.3.3"
            })
        };
        publisher_fields_match(&fields, &ca, code_sign(leaf) && code_sign(issuer))
    }
    /// WinVerifyTrust with CACHE_ONLY_URL_RETRIEVAL; no UI, no network retrieval,
    /// revocation not refreshed. Signer is an observation, not an authorization.
    fn offline_signature(path: &Path, file: &File) -> SignatureObservation {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut subject = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(path.as_ptr()),
            hFile: HANDLE(file.as_raw_handle()),
            ..Default::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut subject,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
            ..Default::default()
        };
        let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let policy_code =
            unsafe { WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast()) };
        let mut signer_cert_sha256 = None;
        let mut publisher_verified = false;
        let observed_signer = if data.hWVTStateData.is_invalid() {
            None
        } else {
            unsafe {
                let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
                if provider.is_null() {
                    None
                } else {
                    let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
                    if signer.is_null() {
                        None
                    } else {
                        publisher_verified = policy_code == 0 && publisher_chain(signer);
                        let cert = WTHelperGetProvCertFromChain(signer, 0);
                        if cert.is_null() || (*cert).pCert.is_null() {
                            None
                        } else {
                            let context = &*(*cert).pCert;
                            if !context.pbCertEncoded.is_null()
                                && (1..=1024 * 1024).contains(&context.cbCertEncoded)
                            {
                                let bytes = std::slice::from_raw_parts(
                                    context.pbCertEncoded,
                                    context.cbCertEncoded as usize,
                                );
                                signer_cert_sha256 = Some(format!("{:x}", Sha256::digest(bytes)));
                            }
                            let mut text = [0u16; 256];
                            let n = CertGetNameStringW(
                                (*cert).pCert,
                                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                                0,
                                None,
                                Some(&mut text),
                            ) as usize;
                            if n > 1 && n <= text.len() {
                                String::from_utf16(&text[..n - 1])
                                    .ok()
                                    .filter(|s| !s.chars().any(char::is_control))
                            } else {
                                None
                            }
                        }
                    }
                }
            }
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let state_close_code =
            unsafe { WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast()) };
        SignatureObservation {
            policy_code,
            state_close_code,
            observed_signer,
            signer_cert_sha256,
            publisher_verified,
        }
    }
    #[cfg(test)]
    mod load_guard_tests {
        use super::*;
        #[test]
        fn ascii_case_variant_matches_only_same_dos_path() {
            let normalized = r"\\?\C:\Program Files\SEGGER\JLink_V980\JLink_x64.dll";
            let lowercase = normalized.to_ascii_lowercase();
            let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
            assert!(exact_normalized_path(&wide(normalized), &wide(&lowercase)));
            for other in [
                r"\\?\C:\PROGRA~1\SEGGER\JLink_V980\JLink_x64.dll",
                r"\\?\C:\Program Files\SEGGER\JLink_V981\JLink_x64.dll",
                r"\\?\UNC\server\SEGGER\JLink_V980\JLink_x64.dll",
                r"\\?\C:/Program Files/SEGGER/JLink_V980/JLink_x64.dll",
            ] {
                assert!(!exact_normalized_path(&wide(normalized), &wide(other)));
            }
        }
        #[test]
        fn capability_table_rejects_missing_forwarded_and_path_import() {
            let mut raw = vec![0u8; 0x1600];
            fn set16(b: &mut [u8], o: usize, n: u16) {
                b[o..o + 2].copy_from_slice(&n.to_le_bytes());
            }
            fn set32(b: &mut [u8], o: usize, n: u32) {
                b[o..o + 4].copy_from_slice(&n.to_le_bytes());
            }
            raw[..2].copy_from_slice(b"MZ");
            set32(&mut raw, 60, 128);
            raw[128..132].copy_from_slice(b"PE\0\0");
            set16(&mut raw, 132, 0x8664);
            set16(&mut raw, 134, 2);
            set16(&mut raw, 148, 240);
            set16(&mut raw, 152, 0x20b);
            set32(&mut raw, 152 + 108, 16);
            set32(&mut raw, 152 + 112, 0x1000);
            set32(&mut raw, 152 + 116, 0x500);
            set32(&mut raw, 152 + 120, 0x1500);
            set32(&mut raw, 152 + 124, 40);
            // .edata and executable .text, both fully file-backed
            for (offset, rva, raw_at, sz, flags) in [
                (392, 0x1000, 0x400, 0x1000, 0x4000_0000),
                (432, 0x3000, 0x1400, 0x200, 0x2000_0000),
            ] {
                set32(&mut raw, offset + 8, sz);
                set32(&mut raw, offset + 12, rva);
                set32(&mut raw, offset + 16, sz);
                set32(&mut raw, offset + 20, raw_at);
                set32(&mut raw, offset + 36, flags);
            }
            set32(&mut raw, 0x400 + 20, REQUIRED_EXPORTS.len() as u32);
            set32(&mut raw, 0x400 + 24, REQUIRED_EXPORTS.len() as u32);
            set32(&mut raw, 0x400 + 28, 0x1100);
            set32(&mut raw, 0x400 + 32, 0x1150);
            set32(&mut raw, 0x400 + 36, 0x11a0);
            let mut at = 0x600;
            for (i, export) in REQUIRED_EXPORTS.iter().enumerate() {
                set32(&mut raw, 0x500 + i * 4, 0x3000 + i as u32 * 4);
                set32(&mut raw, 0x550 + i * 4, (at + 0xc00) as u32);
                set16(&mut raw, 0x5a0 + i * 2, i as u16);
                raw[at..at + export.len()].copy_from_slice(export.as_bytes());
                at += export.len() + 1;
            }
            set32(&mut raw, 0x900 + 12, 0x1580);
            raw[0x980..0x980 + 12].copy_from_slice(b"KERNEL32.dll");
            let fixture_root = option_env!("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            fs::create_dir_all(&fixture_root).unwrap();
            let path = fixture_root.join(format!(
                "janus-pe-capability-{}-{}.bin",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            use std::io::Write;
            let mut check = |bytes: &[u8]| {
                file.seek(SeekFrom::Start(0)).unwrap();
                file.write_all(bytes).unwrap();
                file.set_len(bytes.len() as u64).unwrap();
                verify_exports(&file)
            };
            let good = check(&raw);
            let mut changed = raw.clone();
            set32(&mut changed, 0x500, 0x1200);
            let forwarded = check(&changed).unwrap_err();
            let mut changed = raw.clone();
            changed[0x600] = b'X';
            let missing = check(&changed).unwrap_err();
            let mut changed = raw.clone();
            changed[0x980] = b'/';
            let imported = check(&changed).unwrap_err();
            drop(file);
            fs::remove_file(path).unwrap();
            assert!(good.is_ok(), "{good:?}");
            assert_eq!(
                classify(&forwarded, RejectCause::Io).cause,
                RejectCause::Exports
            );
            assert_eq!(
                classify(&missing, RejectCause::Io).cause,
                RejectCause::Exports
            );
            assert_eq!(
                classify(&imported, RejectCause::Io).cause,
                RejectCause::Imports
            );
        }
        #[test]
        fn canonical_child_cannot_redirect_case_sensitive_parent() {
            let path = Path::new(r"C:\Root\Child");
            let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
            assert_eq!(
                case_variant_path(path, &wide(r"\\?\C:\Root\CHILD")),
                Some(PathBuf::from(r"C:\Root\CHILD"))
            );
            assert!(case_variant_path(path, &wide(r"\\?\c:\root\CHILD")).is_none());
        }
        #[test]
        fn publisher_must_be_exact_approved_issuer_corporate_identity_and_code_sign() {
            let mut fields = vec![
                ("2.5.4.3", "SEGGER Microcontroller GmbH".to_owned()),
                ("2.5.4.10", "SEGGER Microcontroller GmbH".to_owned()),
                ("2.5.4.6", "DE".to_owned()),
                ("2.5.4.7", "Monheim am Rhein".to_owned()),
            ];
            assert!(publisher_fields_match(
                &fields,
                SEGGER_ISSUING_CA_SHA256,
                true
            ));
            assert!(!publisher_fields_match(&fields, &"1".repeat(64), true));
            assert!(!publisher_fields_match(
                &fields,
                SEGGER_ISSUING_CA_SHA256,
                false
            ));
            fields.push(("2.5.4.10", "SEGGER Microcontroller GmbH".to_owned()));
            assert!(!publisher_fields_match(
                &fields,
                SEGGER_ISSUING_CA_SHA256,
                true
            ));
            fields.pop();
            fields[1].1 = "SEGGER Microcontroller GmbH Attack".into();
            assert!(!publisher_fields_match(
                &fields,
                SEGGER_ISSUING_CA_SHA256,
                true
            ));
            assert_eq!(version_code([7, 94, 9, 0]), Some(79409));
            assert_eq!(version_code([8, 28, 0, 0]), Some(82800));
            assert_eq!(version_code([9, 80, 0, 0]), Some(98000));
            assert!(version_code([9, 100, 0, 0]).is_none());
        }
        #[test]
        fn rejection_aggregation_preserves_distinct_source_category_without_paths() {
            let mut reports = Vec::new();
            record(
                &mut reports,
                DiscoverySource::Standard,
                &rejection(RejectCause::Version, 79409),
            );
            record(
                &mut reports,
                DiscoverySource::RegistryOfficial,
                &rejection(RejectCause::Trust, 0x800b0109),
            );
            record(
                &mut reports,
                DiscoverySource::RegistryOfficial,
                &rejection(RejectCause::Publisher, 0),
            );
            record(
                &mut reports,
                DiscoverySource::RegistryOfficial,
                &rejection(RejectCause::Publisher, 11),
            );
            assert_eq!(reports.len(), 3);
            assert_eq!(reports[1].rejection.code, 0x800b0109);
            assert_eq!(reports[2].source, DiscoverySource::RegistryOfficial);
        }
        #[test]
        #[ignore = "Explicit read-only installed signed DLL verification and isolated version query, never select/open/attach probe"]
        fn installed_official_dynamic_versions_without_probe() {
            use libloading::os::windows::Library;
            use windows::{
                Win32::{
                    Foundation::HMODULE,
                    System::LibraryLoader::{
                        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
                        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
                    },
                },
                core::PCWSTR,
            };
            let root = installed_root().unwrap();
            // Test executable dedicated to this exact test; never modify the
            // main UI or another process's loader search policy.
            unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.unwrap();
            // Independently resolve the machine's official installation records,
            // then assert that production discovery actually selects their
            // highest trusted version and the identical pinned file (not a
            // hard-coded fixture directory, serial, or registry string).
            let official = registry_hints()
                .official
                .into_iter()
                .filter_map(|dir| {
                    prepare_at_policy(&dir, DiscoverySource::RegistryOfficial, None, None, None)
                        .ok()
                })
                .collect::<Vec<_>>();
            let highest = official
                .iter()
                .filter_map(PreparedCandidate::version)
                .max()
                .expect("no verified official machine registry installation");
            let (selected, _) = prepare_vendor_runtime();
            let selected = selected.unwrap();
            assert_eq!(selected.source(), DiscoverySource::RegistryOfficial);
            assert_eq!(selected.version(), Some(highest));
            assert!(selected.runtime_version().is_some());
            assert!(official.iter().any(|candidate| {
                candidate.version() == Some(highest)
                    && candidate.identity_key() == selected.identity_key()
                    && candidate.sha256() == selected.sha256()
            }));
            selected.revalidate().unwrap();
            println!(
                "production registry-selected source={:?} runtime_version={}",
                selected.source(),
                selected.runtime_version().unwrap()
            );
            drop(selected);
            drop(official);
            let mut verified = 0;
            for name in ["JLink_V794i", "JLink_V980"] {
                let dir = root.join(name);
                if !dir.is_dir() {
                    continue;
                }
                let guard =
                    prepare_at_policy(&dir, DiscoverySource::Standard, None, None, None).unwrap();
                let expected = guard.runtime_version().unwrap();
                let case_variant = PathBuf::from(dir.to_string_lossy().to_ascii_lowercase());
                let other =
                    prepare_at_policy(&case_variant, DiscoverySource::Standard, None, None, None)
                        .unwrap();
                assert_eq!(guard.identity_key(), other.identity_key());
                assert_eq!(guard.sha256(), other.sha256());
                drop(other);
                guard.revalidate().unwrap();
                let library = unsafe { Library::load_with_flags(guard.path(), 0x800) }.unwrap();
                let raw = library.into_raw();
                let library = unsafe { Library::from_raw(raw) };
                let module = HMODULE(raw as *mut core::ffi::c_void);
                let mut mapped_name = [0u16; 32768];
                let n = unsafe {
                    windows::Win32::System::LibraryLoader::GetModuleFileNameW(
                        Some(module),
                        &mut mapped_name,
                    )
                } as usize;
                assert!(n > 0 && n < mapped_name.len());
                guard
                    .verify_mapped_file(&PathBuf::from(std::ffi::OsString::from_wide(
                        &mapped_name[..n],
                    )))
                    .unwrap();
                for symbol in REQUIRED_EXPORTS {
                    let addr =
                        *unsafe { library.get::<*const core::ffi::c_void>(symbol.as_bytes()) }
                            .unwrap();
                    let mut actual = HMODULE::default();
                    unsafe {
                        GetModuleHandleExW(
                            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            PCWSTR(addr.cast()),
                            &mut actual,
                        )
                    }
                    .unwrap();
                    assert_eq!(actual, module);
                }
                let version = *unsafe {
                    library.get::<unsafe extern "system" fn() -> i32>(b"JLINKARM_GetDLLVersion\0")
                }
                .unwrap();
                assert_eq!(unsafe { version() }, expected as i32);
                // These are the same configuration-only pre-open commands
                // used in OPEN_ORDER, with no selected/open probe or target.
                let command = *unsafe {
                    library.get::<unsafe extern "system" fn(
                        *const core::ffi::c_char,
                        *mut core::ffi::c_char,
                        i32,
                    ) -> i32>(b"JLINKARM_ExecCommand\0")
                }
                .unwrap();
                let mut pre_open_safe = true;
                for (stage, safe) in [
                    ("disable_fw_update", b"DisableAutoUpdateFW\0".as_slice()),
                    ("force_attach", b"ForceAttachTarget=1\0"),
                    ("inhibit_retries", b"InhibitConnectRetries=1\0"),
                    ("disable_stop_mode", b"SetAllowStopMode=0\0"),
                    ("preserve_run_state", b"SetRestartOnClose=0\0"),
                ] {
                    let mut error = [0 as core::ffi::c_char; 1024];
                    let rc = unsafe {
                        command(safe.as_ptr().cast(), error.as_mut_ptr(), error.len() as i32)
                    };
                    if rc < 0 || error[0] != 0 {
                        pre_open_safe = false;
                        println!(
                            "version={expected} pre-open rejected stage={stage} code={rc} error_present={}",
                            error[0] != 0
                        );
                        // Exactly as production OPEN_ORDER, stop immediately;
                        // the old library being safely rejected is not a false
                        // success or a reason to weaken a mandatory command.
                        break;
                    }
                }
                println!(
                    "trusted installed DLL actual runtime version {expected}; 18 exports same module; pre_open_safety_accepted={pre_open_safe}; no probe selected or opened"
                );
                // V9.80 is the previously actually evaluated running-target
                // version. A different official DLL may correctly fail its
                // safety handshake and never enter a probe session.
                if name == "JLink_V980" {
                    assert!(pre_open_safe);
                }
                drop(library);
                verified += 1;
            }
            assert!(verified > 0, "no local reviewed test installation");
        }
        #[test]
        fn registry_hints_are_strict_local_paths_and_exact_product_names() {
            assert_eq!(
                registry_directory(r"D:\Vendor Tools\J-Link\").unwrap(),
                PathBuf::from(r"D:\Vendor Tools\J-Link")
            );
            for bad in [
                r"\\server\share\J-Link",
                r"\\?\C:\SEGGER",
                r"D:SEGGER",
                r"D:\SEGGER\..\Other",
                r"D:\SEGGER\.",
                r"D:\",
                r"D:\SEGGER:stream",
                r"D:\SEGGER ",
                r"D:\SEGGER\A.",
                r"%ProgramFiles%\SEGGER",
                r"D:\SEGGER\NUL.txt",
                r"D:\SEGGER\COM1",
            ] {
                assert!(registry_directory(bad).is_none(), "{bad}");
            }
            assert!(segger_uninstall("SEGGER", "J-Link V980 (64bit Windows)"));
            assert!(segger_uninstall("SEGGER", "J-Link V794i (64bit Windows)"));
            assert!(!segger_uninstall("Other", "J-Link V980 (64bit Windows)"));
            assert!(!segger_uninstall("SEGGER", "J-Link Education Course"));
        }
        #[test]
        fn duplicate_identity_is_not_ambiguous_but_distinct_ids_are() {
            let a = Identity {
                volume: 1,
                id: [1; 16],
            };
            let b = Identity {
                volume: 1,
                id: [2; 16],
            };
            let mut found = None;
            accept_unique(&mut found, a, "first").unwrap();
            accept_unique(&mut found, a, "alias").unwrap();
            assert_eq!(found, Some((a, "first")));
            assert!(accept_unique(&mut found, b, "different").is_err());
        }
        #[test]
        fn registry_candidate_must_be_protected_before_asset_access() {
            let invalid = PathBuf::from(r"\\remote\share\J-Link");
            assert!(
                prepare_at(
                    &invalid,
                    DiscoverySource::RegistryUser,
                    Some([9, 80, 0, 0]),
                    None,
                    &"b".repeat(64)
                )
                .is_err()
            );
            // A real ordinary user fixture is not an approved candidate regardless
            // of its pathname: no DLL is loaded and no system registry is changed.
            let dir = std::env::temp_dir().join(format!(
                "janus-untrusted-vendor-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&dir).unwrap();
            let path = dir.join("JLink_x64.dll");
            fs::write(&path, b"unsigned fixture").unwrap();
            assert!(
                prepare_at(
                    &dir,
                    DiscoverySource::RegistryUninstall,
                    Some([9, 80, 0, 0]),
                    None,
                    &"b".repeat(64)
                )
                .is_err()
            );
            fs::remove_file(&path).unwrap();
            fs::remove_dir(&dir).unwrap();
        }
        #[test]
        fn immutable_review_requires_both_exact_hashes_and_cached_signature_success() {
            let digest = "a".repeat(64);
            let cert = "b".repeat(64);
            let info = PeInfo {
                arch: Architecture::X64,
                embedded_certificate: true,
            };
            let mut signature = SignatureObservation {
                policy_code: 0,
                state_close_code: 0,
                observed_signer: Some("untrusted display label".into()),
                signer_cert_sha256: Some(cert.clone()),
                publisher_verified: false,
            };
            assert!(eligible(info, &digest, &signature, &digest, &cert));
            assert!(!eligible(info, &digest, &signature, &"c".repeat(64), &cert));
            assert!(!eligible(
                info,
                &digest,
                &signature,
                &digest,
                &"c".repeat(64)
            ));
            assert!(!eligible(
                PeInfo {
                    embedded_certificate: false,
                    ..info
                },
                &digest,
                &signature,
                &digest,
                &cert
            ));
            assert!(!eligible(
                PeInfo {
                    arch: Architecture::Arm64,
                    ..info
                },
                &digest,
                &signature,
                &digest,
                &cert
            ));
            signature.policy_code = -1;
            assert!(!eligible(info, &digest, &signature, &digest, &cert));
            signature.policy_code = 0;
            signature.state_close_code = -1;
            assert!(!eligible(info, &digest, &signature, &digest, &cert));
            signature.state_close_code = 0;
            signature.signer_cert_sha256 = None;
            signature.observed_signer = Some("SEGGER".into());
            assert!(!eligible(info, &digest, &signature, &digest, &cert));
        }
        #[test]
        fn pinned_asset_denies_mutation_and_reopen_identity_is_exact() {
            // Ordinary user temporary fixture; this is only a sharing/identity
            // check, not an eligible system-owned installation.
            let root = option_env!("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            std::fs::create_dir_all(&root).unwrap();
            let path = root.join(format!(
                "janus-vendor-share-{}-{}.bin",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let mut created = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .unwrap();
            use std::io::Write;
            created.write_all(b"non-executable fixture").unwrap();
            drop(created);
            let pin = exclusive_read(&path, false).unwrap();
            let reopened = exclusive_read(&path, false).unwrap();
            assert_eq!(identity(&pin).unwrap(), identity(&reopened).unwrap());
            assert!(OpenOptions::new().write(true).open(&path).is_err());
            assert!(fs::remove_file(&path).is_err());
            drop(reopened);
            drop(pin);
            fs::remove_file(&path).unwrap();
        }
        #[test]
        fn acl_mask_rejects_modify_delete_owner_special_and_generic_write() {
            for mask in [
                2, 4, 16, 64, 256, 0x10000, 0x40000, 0x80000, 0x02000000, 0x10000000, 0x40000000,
            ] {
                assert!(dangerous(mask), "{mask:#x}");
            }
            for mask in [1, 8, 32, 128, 0x20000, 0x100000, 0x20000000, 0x80000000] {
                assert!(!dangerous(mask), "{mask:#x}");
            }
        }
    }
}
