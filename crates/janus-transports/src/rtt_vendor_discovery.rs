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
            ffi::OsStrExt,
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
        let Some(suffix) = name.strip_prefix("JLink_V") else {
            return false;
        };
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
    fn digest_valid(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
    }
    fn reviewed_match(actual: &str, reviewed: &str) -> bool {
        digest_valid(actual) && digest_valid(reviewed) && actual.eq_ignore_ascii_case(reviewed)
    }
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
        if status != ERROR_SUCCESS
            || dacl.is_null()
            || owner.0.is_null()
            || !unsafe { IsValidAcl(dacl) }.as_bool()
        {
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
            let file = exclusive_read(&path, directory)?;
            let meta = file.metadata()?;
            if meta.file_attributes() & 0x400 != 0
                || directory != meta.is_dir()
                || !directory && !meta.is_file()
            {
                return Err(denied());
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
                return Err(denied());
            }
            let mut expected = vec![b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
            expected.extend(path.as_os_str().encode_wide());
            if final_name[..n] != expected {
                return Err(denied());
            }
            let volume_root = directory && path.components().count() == 2;
            trusted_acl(&file, volume_root)?;
            let id = identity(&file)?;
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
                return Err(denied());
            };
            path.push(name);
            pinned.push(Pinned::open(path.clone(), true)?);
        }
        if path != root {
            return Err(denied());
        }
        Ok(pinned)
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
        publisher: String,
        version: Option<[u16; 4]>,
    }
    impl PreparedCandidate {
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
            if !eligible(info, &digest, &signature, &self.reviewed, &self.publisher) {
                return Err(denied());
            }
            Ok(())
        }
    }

    /// Search only the system-known Program Files x64 / SEGGER root and accept
    /// exactly one matching reviewed DLL digest and leaf certificate SHA256.
    /// No caller path, dynamic cert acceptance, or trust override.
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
    pub fn prepare_vendor_profile(
        version: [u16; 4],
        reviewed_signer_sha256: &str,
    ) -> io::Result<PreparedCandidate> {
        prepare(Some(version), None, reviewed_signer_sha256)
    }

    fn prepare(
        version: Option<[u16; 4]>,
        reviewed_sha256: Option<&str>,
        reviewed_signer_sha256: &str,
    ) -> io::Result<PreparedCandidate> {
        if !cfg!(target_arch = "x86_64") || !digest_valid(reviewed_signer_sha256) {
            return Err(denied());
        }
        let root = installed_root()?;
        let ancestors = pin_root(&root)?;
        let mut found = None;
        for (index, entry) in fs::read_dir(&root)?.enumerate() {
            if index >= 256 {
                return Err(denied());
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !plausible_version(name) {
                continue;
            }
            // Keep the directory locked before opening the asset; an
            // unexpected reparse/ACL/identity state fails this preparation.
            let release = Pinned::open(entry.path(), true)?;
            let asset = match Pinned::open(release.path.join("JLink_x64.dll"), false) {
                Ok(asset) => asset,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let (info, digest) = hash_pe(&asset.file)?;
            if reviewed_sha256.is_some_and(|reviewed| !reviewed_match(&digest, reviewed)) {
                continue;
            }
            if let Some(expected) = version
                && file_version(&asset)? != expected
            {
                continue;
            }
            let signature = offline_signature(&asset.path, &asset.file);
            if !eligible(
                info,
                &digest,
                &signature,
                reviewed_sha256.unwrap_or(&digest),
                reviewed_signer_sha256,
            ) || found.is_some()
            {
                return Err(denied());
            }
            found = Some((release, asset, digest));
        }
        let (release, asset, digest) = found.ok_or_else(denied)?;
        let prepared = PreparedCandidate {
            ancestors,
            release,
            asset,
            reviewed: digest,
            publisher: reviewed_signer_sha256.into(),
            version,
        };
        prepared.revalidate()?;
        Ok(prepared)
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
        }
    }
    #[cfg(test)]
    mod load_guard_tests {
        use super::*;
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
