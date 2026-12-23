#![cfg(windows)]
//! The running application downloads only authenticated packages. A copied
//! instance of this executable verifies again, waits for explicit approval
//! and the exact old process, and updates just the packaged program files.
use crate::{
    pages::settings::release_feed::{self, Channel, Kind, VerifiedPackage},
    windows_delivery::{self, Delivery},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
};
use tempfile::{Builder, TempDir};
use windows::{
    Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    },
    core::{PWSTR, w},
};

const MARKER: &str = "janus-delivery-kind";
const HELPER: &str = "janus-update-helper.exe";
const JOB: &str = "job.json";
const DIAGNOSTIC_RECEIPT: &str = "diagnostic-v1.receipt";
const DIAGNOSTIC_CLAIM: &str = "diagnostic-v1.imported";
const PREFIX: &str = "janus-update-";
const REQUIRED: [&str; 5] = [
    "janus-ui.exe",
    "LICENSE",
    "Tabler-LICENSE",
    "Lucide-LICENSE",
    "Minisign-Verify-LICENSE",
];
const OPTIONAL: [&str; 3] = ["janus-automation-lua.exe", "Lua-LICENSE", MARKER];
const SAMPLES: [&str; 7] = [
    "preview-ping.lua",
    "preview-parameters.lua",
    "preview-binary.lua",
    "preview-encoding.lua",
    "device-wait-any.lua",
    "device-protocol-frame.lua",
    "device-tcp-accept.lua",
];

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsupported or invalid Janus update",
    )
}

fn ordinary(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & 0x400 == 0 // FILE_ATTRIBUTE_REPARSE_POINT
}

fn file_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && ordinary(&meta) => Ok(true),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn dir_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && ordinary(&meta) => Ok(true),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a)
        .ok()
        .zip(fs::canonicalize(b).ok())
        .is_some_and(|(a, b)| {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        })
}

fn detect_at(exe: &Path, local: &Path) -> io::Result<Kind> {
    if exe.file_name().and_then(|v| v.to_str()) != Some("janus-ui.exe") || !file_exists(exe)? {
        return Err(invalid());
    }
    let root = exe.parent().ok_or_else(invalid)?;
    if !dir_exists(root)?
        || !REQUIRED
            .iter()
            .all(|name| file_exists(&root.join(name)).unwrap_or(false))
    {
        return Err(invalid());
    }
    // Inspect authoritative per-user installation locations, not another
    // unrelated Janus instance registered in the same account.
    let setup = same_path(root, &local.join("Programs/Janus"));
    let uninstaller = file_exists(&root.join("Uninstall.exe"))?;
    let msi = same_path(root, &local.join("Janus MSI"));
    let marker = root.join(MARKER);
    let declared = if file_exists(&marker)? {
        let mut value = String::new();
        File::open(&marker)?.take(32).read_to_string(&mut value)?;
        Some(match value.trim() {
            "portable" => Kind::Portable,
            "setup" => Kind::Setup,
            "msi" => Kind::Msi,
            _ => return Err(invalid()),
        })
    } else {
        None
    };
    // A declared installer may use any registered custom directory, even the
    // other delivery's former default. An unmarked legacy installation may not.
    match declared {
        Some(Kind::Setup) if uninstaller => Ok(Kind::Setup),
        Some(Kind::Msi) if !uninstaller => Ok(Kind::Msi),
        Some(Kind::Portable) if !setup && !msi && !uninstaller => Ok(Kind::Portable),
        None if setup && uninstaller => Ok(Kind::Setup),
        None if msi && !uninstaller => Ok(Kind::Msi),
        None if !setup && !msi && !uninstaller => Ok(Kind::Portable),
        _ => Err(invalid()),
    }
}

fn registered(
    kind: Kind,
    exe: &Path,
    setup_path: impl FnOnce() -> Option<PathBuf>,
    msi_owned: impl FnOnce() -> bool,
) -> bool {
    match kind {
        Kind::Portable => true,
        Kind::Setup => setup_path().is_some_and(|path| same_path(exe, &path)),
        Kind::Msi => msi_owned(),
    }
}

fn detect_registered(exe: &Path, local: &Path) -> io::Result<Kind> {
    let kind = detect_at(exe, local)?;
    if !registered(kind, exe, setup_registration, || {
        msi_registration(exe, local)
    }) {
        // Failed ownership detection does not turn it into another channel.
        return Err(invalid());
    }
    Ok(kind)
}

fn setup_registration() -> Option<PathBuf> {
    use windows::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
            RegGetValueW,
        },
    };
    // Only the exact NSIS current-user uninstall record can identify its EXE.
    let mut matches: Vec<PathBuf> = Vec::new();
    for view in [RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY] {
        let mut buf = vec![0u16; 32768];
        let mut bytes = (buf.len() * 2) as u32;
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\XiaoPb.Janus"),
                w!("DisplayIcon"),
                RRF_RT_REG_SZ | view,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if code != ERROR_SUCCESS {
            continue;
        }
        if bytes < 2 || !bytes.is_multiple_of(2) {
            return None;
        }
        let chars = buf.get(..(bytes / 2) as usize)?;
        if chars.last() != Some(&0) || chars[..chars.len() - 1].contains(&0) {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&chars[..chars.len() - 1]));
        if !path.is_absolute() {
            return None;
        }
        if matches.first().is_some_and(|old| !same_path(old, &path)) {
            return None;
        }
        matches.push(path);
    }
    matches.pop()
}

fn msi_path_matches(exe: &Path, local: &Path, registered: Option<&Path>) -> bool {
    match registered {
        Some(root) => root.is_absolute() && same_path(exe, &root.join("janus-ui.exe")),
        None => same_path(exe, &local.join("Janus MSI/janus-ui.exe")),
    }
}

fn msi_registration(exe: &Path, local: &Path) -> bool {
    use windows::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
        },
    };
    let key = w!(r"Software\XiaoPb\JanusMsi\Components");
    let mut value = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Shortcut"),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut bytes),
        )
    };
    if code != ERROR_SUCCESS || bytes != 4 || value != 1 {
        return false;
    }
    let mut buf = vec![0u16; 32768];
    let mut bytes = (buf.len() * 2) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("InstallLocation"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    // Old products never registered a path and could only install to this default.
    if code == ERROR_FILE_NOT_FOUND {
        return msi_path_matches(exe, local, None);
    }
    if code != ERROR_SUCCESS || bytes < 2 || !bytes.is_multiple_of(2) {
        return false;
    }
    let Some(chars) = buf.get(..(bytes / 2) as usize) else {
        return false;
    };
    if chars.last() != Some(&0) || chars[..chars.len() - 1].contains(&0) {
        return false;
    }
    let root = PathBuf::from(OsString::from_wide(&chars[..chars.len() - 1]));
    msi_path_matches(exe, local, Some(&root))
}

pub(crate) fn current_kind() -> Option<Kind> {
    if windows_delivery::current() != Delivery::Direct || !cfg!(target_arch = "x86_64") {
        return None;
    }
    detect_registered(&std::env::current_exe().ok()?, &local_app_data().ok()?).ok()
}

pub(crate) fn visible_kind() -> Option<Kind> {
    static KIND: std::sync::OnceLock<Option<Kind>> = std::sync::OnceLock::new();
    *KIND.get_or_init(current_kind)
}

fn local_app_data() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(invalid)
}

#[derive(Serialize, Deserialize)]
struct Job {
    exe: PathBuf,
    package: VerifiedPackage,
}

pub(crate) struct Ready {
    directory: TempDir,
    job: Job,
}

pub(crate) fn download(
    channel: Channel,
    tag: &str,
    kind: Kind,
    route: &release_feed::DownloadRoute,
    cancel: &release_feed::DownloadCancel,
    report: impl Fn(u64, u64),
) -> io::Result<Ready> {
    if current_kind() != Some(kind) {
        return Err(invalid());
    }
    let directory = Builder::new().prefix(PREFIX).tempdir()?;
    let package =
        release_feed::download(channel, tag, kind, route, cancel, directory.path(), report)
            .map_err(io::Error::other)?;
    let exe = std::env::current_exe()?;
    Ok(Ready {
        directory,
        job: Job { exe, package },
    })
}

pub(crate) struct Launch {
    stdin: Option<ChildStdin>,
    // Retain both until the UI has rechecked safety and authorized the quit.
    ready: Option<Ready>,
    child: Option<Child>,
}

impl Ready {
    pub(crate) fn prepare(self) -> io::Result<Launch> {
        if current_kind() != Some(self.job.package.kind()) {
            return Err(invalid());
        }
        self.job
            .package
            .open_checked(self.directory.path())
            .map_err(io::Error::other)?;
        let dir = self.directory.path();
        let job = serde_json::to_vec(&self.job)?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(JOB))?;
        f.write_all(&job)?;
        f.sync_all()?;
        drop(f);
        let helper = dir.join(HELPER);
        fs::copy(&self.job.exe, &helper)?;
        let mut child = Command::new(helper)
            .args(["--janus-apply-update", &std::process::id().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .current_dir(dir)
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(invalid)?;
        let mut output = child.stdout.take().ok_or_else(invalid)?;
        let mut answer = [0u8; 1];
        if output.read_exact(&mut answer).is_err() || answer != *b"R" {
            drop(stdin);
            let _ = child.wait();
            return Err(invalid());
        }
        Ok(Launch {
            stdin: Some(stdin),
            ready: Some(self),
            child: Some(child),
        })
    }
}

impl Launch {
    /// Only after the UI re-checks live work. EOF without GO cancels the helper.
    pub(crate) fn commit(mut self) -> io::Result<()> {
        let mut stdin = self.stdin.take().ok_or_else(invalid)?;
        stdin.write_all(b"G")?;
        stdin.flush()?;
        // The independent helper now owns the directory and package.
        let _ = self.ready.take().ok_or_else(invalid)?.directory.keep();
        self.child.take();
        Ok(())
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        // Closing the pipe without GO aborts the helper. Wait on a background
        // thread before the TempDir tries deleting its running executable.
        self.stdin.take();
        if let (Some(mut child), Some(ready)) = (self.child.take(), self.ready.take()) {
            std::thread::spawn(move || {
                let _ = child.wait();
                drop(ready);
            });
        }
    }
}

fn process(pid: u32) -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    if pid == 0 || pid == std::process::id() {
        return Err(invalid());
    }
    unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
        .map(|h| std::os::windows::io::OwnedHandle::from_raw_handle(h.0))
    }
    .map_err(io::Error::other)
}

fn raw(handle: &std::os::windows::io::OwnedHandle) -> windows::Win32::Foundation::HANDLE {
    use std::os::windows::io::AsRawHandle;
    windows::Win32::Foundation::HANDLE(handle.as_raw_handle())
}

fn process_image(handle: windows::Win32::Foundation::HANDLE) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(io::Error::other)?;
    Ok(PathBuf::from(OsString::from_wide(
        buf.get(..len as usize).ok_or_else(invalid)?,
    )))
}

fn temp_job_dir(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(PREFIX))
        && dir
            .parent()
            .is_some_and(|p| same_path(p, &std::env::temp_dir()))
        && dir_exists(dir).unwrap_or(false)
}

fn read_job(dir: &Path, apply: bool) -> io::Result<Job> {
    if !temp_job_dir(dir) || !file_exists(&dir.join(JOB))? {
        return Err(invalid());
    }
    let mut data = Vec::new();
    File::open(dir.join(JOB))?
        .take(32 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 32 * 1024 {
        return Err(invalid());
    }
    let job: Job = serde_json::from_slice(&data)?;
    if apply {
        job.package.validate()
    } else {
        job.package.validate_cleanup()
    }
    .map_err(io::Error::other)?;
    Ok(job)
}

// Only the established, verified update-cleanup handoff can import this fixed-size
// receipt. It contains no paths, messages, package contents, or authorization.
use janus_core::diagnostic::{DiagnosticId, Domain, Incident, Operation, Reason, Severity};
const RECEIPT_MAGIC: &[u8; 8] = b"JANUSDR1";
fn encode_receipt(incident: Incident) -> Option<[u8; 21]> {
    let code = match incident.reason {
        Reason::Failed => 1,
        Reason::NeedsRestart => 2,
        Reason::RecoveryRequired => 3,
        _ => return None,
    };
    let (pid, seq) = incident.id.parts();
    let mut data = [0; 21];
    data[..8].copy_from_slice(RECEIPT_MAGIC);
    data[8..12].copy_from_slice(&pid.to_le_bytes());
    data[12..20].copy_from_slice(&seq.to_le_bytes());
    data[20] = code;
    Some(data)
}
fn decode_receipt(data: &[u8], helper_pid: u32) -> Option<Incident> {
    if data.len() != 21 || data.get(..8)? != RECEIPT_MAGIC {
        return None;
    }
    let pid = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?);
    if pid != helper_pid {
        return None;
    }
    let seq = u64::from_le_bytes(data.get(12..20)?.try_into().ok()?);
    let reason = match data[20] {
        1 => Reason::Failed,
        2 => Reason::NeedsRestart,
        3 => Reason::RecoveryRequired,
        _ => return None,
    };
    let mut incident = Incident::new(Domain::Install, Operation::Upgrade, reason, Severity::Error);
    incident.id = DiagnosticId::from_parts(pid, seq)?;
    Some(incident)
}
fn write_receipt(dir: &Path, incident: Incident) -> io::Result<()> {
    let _guard = janus_services::guard_existing_diagnostic_directory(dir)?;
    let data = encode_receipt(incident).ok_or_else(invalid)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(dir.join(DIAGNOSTIC_RECEIPT))?;
    file.write_all(&data)?;
    file.sync_all()
}
fn read_receipt(dir: &Path, helper_pid: u32) -> Option<Incident> {
    let _guard = janus_services::guard_existing_diagnostic_directory(dir).ok()?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(dir.join(DIAGNOSTIC_RECEIPT))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !ordinary(&meta) || !meta.is_file() || meta.len() != 21 {
        return None;
    }
    let mut data = Vec::new();
    file.take(22).read_to_end(&mut data).ok()?;
    let incident = decode_receipt(&data, helper_pid)?;
    // Claim atomically under the validated existing directory. An existing or
    // uncreatable marker prevents repeated import; do not remove foreign files.
    let mut claim = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(dir.join(DIAGNOSTIC_CLAIM))
        .ok()?;
    claim.write_all(b"JANUSDR1").ok()?;
    claim.sync_all().ok()?;
    Some(incident)
}
// One authenticated handoff per process. If cleanup finishes while the logger
// is starting, the same lock transfers the incident exactly once.
static IMPORT: std::sync::Mutex<(bool, Option<Incident>)> = std::sync::Mutex::new((false, None));
fn import_receipt(incident: Incident) {
    if let Ok(mut state) = IMPORT.lock() {
        if state.0 {
            janus_core::diagnostic::report(incident);
        } else {
            state.1 = Some(incident);
        }
    }
}
pub(crate) fn diagnostic_log_ready() {
    if let Ok(mut state) = IMPORT.lock() {
        state.0 = true;
        if let Some(incident) = state.1.take() {
            janus_core::diagnostic::report(incident);
        }
    }
}

/// Returns true only for the private helper invocation, before GPUI starts.
/// Normal startup may also collect the exact completed download's temp files.
pub(crate) fn entry() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--janus-apply-update") {
        let result = (|| {
            if args.len() != 2 {
                return Err(invalid());
            }
            let pid = args[1]
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(invalid)?;
            apply(pid)
        })();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    if args.len() == 3
        && args[0] == "--janus-clean-update"
        && let Some(pid) = args[2].to_str().and_then(|s| s.parse().ok())
    {
        let dir = PathBuf::from(&args[1]);
        // Acquire the handle synchronously while the helper still exists.
        if let Ok(handle) = process(pid)
            && temp_job_dir(&dir)
            && process_image(raw(&handle)).is_ok_and(|p| same_path(&p, &dir.join(HELPER)))
            && let Ok(job) = read_job(&dir, false)
            && std::env::current_exe().is_ok_and(|p| same_path(&p, &job.exe))
        {
            // The helper created any terminal receipt before restarting us. Read
            // only after validating the exact live helper/job/executable handoff;
            // an error MessageBox may delay its exit indefinitely.
            if let Some(incident) = read_receipt(&dir, pid) {
                import_receipt(incident);
            }
            std::thread::spawn(move || {
                if unsafe { WaitForSingleObject(raw(&handle), 60_000) } == WAIT_OBJECT_0 {
                    // Existing cleanup stays limited to validated known job files.
                    // Leave a diagnostic receipt under its exact temp job path;
                    // never remove an unverified replacement or scan other jobs.
                    for name in [job.package.name(), JOB, HELPER] {
                        let _ = fs::remove_file(dir.join(name));
                    }
                    let _ = fs::remove_dir(dir);
                }
            });
        }
    }
    false
}

fn apply(pid: u32) -> io::Result<()> {
    let helper = std::env::current_exe()?;
    if helper.file_name().and_then(|name| name.to_str()) != Some(HELPER) {
        return Err(invalid());
    }
    let dir = helper.parent().ok_or_else(invalid)?;
    let job = read_job(dir, true)?;
    let old = process(pid)?;
    if unsafe { WaitForSingleObject(raw(&old), 0) } != WAIT_TIMEOUT
        || !same_path(&process_image(raw(&old))?, &job.exe)
        || detect_registered(&job.exe, &local_app_data()?)? != job.package.kind()
    {
        return Err(invalid());
    }
    let mut package = job.package.open_checked(dir).map_err(io::Error::other)?;
    // A process handle is retained, not a PID polled after exit/reuse.
    std::io::stdout().write_all(b"R")?;
    std::io::stdout().flush()?;
    let mut go = [0u8; 1];
    std::io::stdin().read_exact(&mut go)?;
    if go != *b"G" || unsafe { WaitForSingleObject(raw(&old), 60_000) } != WAIT_OBJECT_0 {
        return Err(invalid());
    }
    if detect_registered(&job.exe, &local_app_data()?)? != job.package.kind() {
        return Err(invalid());
    }
    let root = job.exe.parent().ok_or_else(invalid)?;
    // Check for a second instance still mapping this binary; do not attempt
    // a forced process kill or an update when the program is in use.
    let result = (|| {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&job.exe)
            .map_err(|_| io::Error::other(DoNotRestart))?;
        drop(lock);
        match job.package.kind() {
            Kind::Portable => update_portable(root, &mut package, || restart(&job.exe, dir)),
            kind @ (Kind::Setup | Kind::Msi) => {
                safe_script_dirs(root)?;
                let mut backup = Backup::capture(root)?;
                match run_installer(kind, &dir.join(job.package.name()), root) {
                    Ok(InstallerOutcome::Applied) => {
                        // Native metadata now belongs to the new version.
                        // Don't restore old executables over a successful installation.
                        if detect_registered(&job.exe, &local_app_data()?).ok() != Some(kind) {
                            backup.preserve();
                            return Err(io::Error::other(DoNotRestart));
                        }
                        restart(&job.exe, dir).map_err(|_| {
                            backup.preserve();
                            io::Error::other(DoNotRestart)
                        })
                    }
                    Ok(InstallerOutcome::NeedsRestart) => {
                        backup.preserve();
                        Err(io::Error::other(NeedsRestart))
                    }
                    Err(error) => {
                        if kind == Kind::Setup {
                            backup.restore()?;
                        } else {
                            // Windows Installer owns rollback of its product and
                            // registration. Do not manually replace a committed MSI.
                            if !backup.originals_match().unwrap_or(false) {
                                backup.preserve();
                                return Err(io::Error::other(DoNotRestart));
                            }
                        }
                        Err(error)
                    }
                }
            }
        }
    })();
    drop(package);
    if let Err(error) = &result {
        let unrecovered = error.get_ref().is_some_and(|e| e.is::<DoNotRestart>());
        let needs_restart = error.get_ref().is_some_and(|e| e.is::<NeedsRestart>());
        let reason = if needs_restart {
            Reason::NeedsRestart
        } else if unrecovered {
            Reason::RecoveryRequired
        } else {
            Reason::Failed
        };
        let incident = Incident::new(Domain::Install, Operation::Upgrade, reason, Severity::Error);
        // The job, executable/process, signed package and GO handshake have
        // been validated above. A receipt cannot redirect any filesystem write.
        let _ = write_receipt(dir, incident);
        if !unrecovered && !needs_restart {
            let _ = restart(&job.exe, dir);
        }
        let title = format!("Janus update [{}]", incident.id);
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(
                None,
                if needs_restart {
                    w!(
                        "Windows 需要重启电脑以完成安装，Janus 未重启。\nWindows requires a system restart to finish installation. Janus did not restart."
                    )
                } else if unrecovered {
                    w!(
                        "Janus 更新后未能重启，已保留恢复文件（如需）。\nJanus did not restart. A recovery copy was retained if needed."
                    )
                } else {
                    w!(
                        "Janus 更新失败，原有文件已保留。\nJanus could not complete the update. The previous files were retained."
                    )
                },
                windows::core::PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    // Give the restarted process a chance to acquire the cleanup identity.
    std::thread::sleep(std::time::Duration::from_secs(2));
    result
}

fn restart(exe: &Path, dir: &Path) -> io::Result<()> {
    if !file_exists(exe)? {
        return Err(invalid());
    }
    let mut child = Command::new(exe)
        .arg("--janus-clean-update")
        .arg(dir)
        .arg(std::process::id().to_string())
        .current_dir(exe.parent().ok_or_else(invalid)?)
        .spawn()?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    if child.try_wait()?.is_some_and(|status| !status.success()) {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Debug)]
struct DoNotRestart;
impl std::fmt::Display for DoNotRestart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Update recovery requires attention")
    }
}
impl std::error::Error for DoNotRestart {}

#[derive(Debug)]
struct NeedsRestart;
impl std::fmt::Display for NeedsRestart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("System restart required")
    }
}
impl std::error::Error for NeedsRestart {}

enum InstallerOutcome {
    Applied,
    NeedsRestart,
}

fn setup_directory_arg(root: &Path) -> io::Result<OsString> {
    use std::os::windows::ffi::OsStrExt;
    // NSIS /D= must be the final argument, without quotes even for spaces.
    if !root.is_absolute()
        || root.parent().is_none()
        || root.as_os_str().encode_wide().any(|c| c < 32 || c == 34)
    {
        return Err(invalid());
    }
    let mut arg = OsString::from("/D=");
    arg.push(root.as_os_str());
    Ok(arg)
}
fn msi_directory_arg(root: &Path) -> io::Result<OsString> {
    setup_directory_arg(root)?;
    // Windows Installer parses public property assignments itself. Quoting the
    // entire KEY=value argument (as Command::arg does for spaces) opens its
    // usage UI instead of installing. Quote only the value, preserving UTF-16.
    let root: PathBuf = root.components().collect();
    let mut arg = OsString::from("JANUSFOLDER=\"");
    arg.push(root.as_os_str());
    arg.push("\"");
    Ok(arg)
}
fn run_installer(kind: Kind, path: &Path, root: &Path) -> io::Result<InstallerOutcome> {
    let status = match kind {
        Kind::Setup => Command::new(path)
            .arg("/S")
            .raw_arg(setup_directory_arg(root)?)
            .status()?,
        Kind::Msi => {
            // Use the known system executable rather than PATH search.
            let msiexec = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or_else(invalid)?
                .join("System32/msiexec.exe");
            Command::new(msiexec)
                .arg("/i")
                .arg(path)
                .args(["/quiet", "/norestart"])
                .raw_arg(msi_directory_arg(root)?)
                .status()?
        }
        _ => return Err(invalid()),
    };
    if status.success() {
        Ok(InstallerOutcome::Applied)
    } else if kind == Kind::Msi && matches!(status.code(), Some(3010 | 1641)) {
        Ok(InstallerOutcome::NeedsRestart)
    } else {
        Err(io::Error::other("Installer did not finish successfully"))
    }
}

fn managed() -> impl Iterator<Item = &'static str> {
    REQUIRED
        .into_iter()
        .chain(OPTIONAL)
        .chain(["Uninstall.exe"])
}

/// A backup is on the same volume and contains only known application files.
/// It never backs up or removes the user's scripts, logs or preferences.
struct Backup<'a> {
    root: &'a Path,
    temp: Option<TempDir>,
    existing: Vec<&'static str>,
}

impl<'a> Backup<'a> {
    fn capture(root: &'a Path) -> io::Result<Self> {
        let temp = Builder::new().prefix(".janus-recovery-").tempdir_in(root)?;
        let mut existing = Vec::new();
        for name in managed() {
            let src = root.join(name);
            if file_exists(&src)? {
                let saved = temp.path().join(name);
                fs::copy(&src, &saved)?;
                OpenOptions::new().write(true).open(saved)?.sync_all()?;
                existing.push(name);
            }
        }
        if !existing.contains(&"janus-ui.exe") {
            return Err(invalid());
        }
        Ok(Self {
            root,
            temp: Some(temp),
            existing,
        })
    }

    fn preserve(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = temp.keep();
        }
    }

    fn originals_match(&self) -> io::Result<bool> {
        let Some(temp) = &self.temp else {
            return Err(invalid());
        };
        use sha2::{Digest, Sha256};
        fn sum(path: &Path) -> io::Result<sha2::digest::Output<Sha256>> {
            let mut file = File::open(path)?;
            let mut hash = Sha256::new();
            let mut buf = [0; 64 * 1024];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            Ok(hash.finalize())
        }
        for name in managed() {
            let current = self.root.join(name);
            if file_exists(&current)? != self.existing.contains(&name) {
                return Ok(false);
            }
            if self.existing.contains(&name) && sum(&temp.path().join(name))? != sum(&current)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn restore(&mut self) -> io::Result<()> {
        let temp = self.temp.take().ok_or_else(invalid)?;
        let result = (|| {
            for name in managed() {
                let dst = self.root.join(name);
                if self.existing.contains(&name) {
                    // Keep the backup intact until all copies have succeeded.
                    let _ = file_exists(&dst)?;
                    fs::copy(temp.path().join(name), dst)?;
                } else if file_exists(&dst)? {
                    fs::remove_file(dst)?;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = temp.keep();
            return Err(io::Error::other(DoNotRestart));
        }
        result
    }
}

fn safe_script_dirs(root: &Path) -> io::Result<PathBuf> {
    let scripts = root.join("scripts");
    if !dir_exists(&scripts)? {
        fs::create_dir(&scripts)?;
    }
    let lua = scripts.join("lua");
    if !dir_exists(&lua)? {
        fs::create_dir(&lua)?;
    }
    Ok(lua)
}

fn extract_portable(reader: &mut File, staging: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(reader)?;
    if archive.len() > 32 {
        return Err(invalid());
    }
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name().to_owned();
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(invalid());
        }
        if entry.is_dir() {
            if !matches!(
                name.as_str(),
                "Janus/" | "Janus/scripts/" | "Janus/scripts/lua/"
            ) {
                return Err(invalid());
            }
            continue;
        }
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(invalid());
        }
        let relative = name.strip_prefix("Janus/").ok_or_else(invalid)?;
        if !REQUIRED.contains(&relative)
            && !OPTIONAL.contains(&relative)
            && !relative
                .strip_prefix("scripts/lua/")
                .is_some_and(|s| SAMPLES.contains(&s))
        {
            return Err(invalid());
        }
        total = total
            .checked_add(entry.size())
            .filter(|n| *n <= 2 * 1024 * 1024 * 1024)
            .ok_or_else(invalid)?;
        if entry.size() == 0 {
            return Err(invalid());
        }
        let dest = staging.join(relative);
        fs::create_dir_all(dest.parent().ok_or_else(invalid)?)?;
        let mut out = OpenOptions::new().create_new(true).write(true).open(dest)?;
        let declared = entry.size();
        if io::copy(&mut entry.take(declared + 1), &mut out)? != declared {
            return Err(invalid());
        }
        out.sync_all()?;
    }
    for file in REQUIRED {
        if !file_exists(&staging.join(file))? {
            return Err(invalid());
        }
    }
    if file_exists(&staging.join(OPTIONAL[0]))? != file_exists(&staging.join(OPTIONAL[1]))? {
        return Err(invalid());
    }
    if file_exists(&staging.join(MARKER))? && fs::read(staging.join(MARKER))? != b"portable\n" {
        return Err(invalid());
    }
    Ok(())
}

fn update_portable(
    root: &Path,
    reader: &mut File,
    launch: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let stage = Builder::new().prefix(".janus-stage-").tempdir_in(root)?;
    extract_portable(reader, stage.path())?;
    let lua = safe_script_dirs(root)?;
    let mut backup = Backup::capture(root)?;
    let mut created_samples = Vec::new();
    let result = (|| {
        // First write the whole verified staging tree, then replace only
        // allowlisted program files. Existing user scripts are not overwritten.
        // The old main executable remains in place until all other
        // managed files have been staged. Same-volume rename replaces a file
        // without leaving a delete/copy gap.
        for name in REQUIRED
            .into_iter()
            .skip(1)
            .chain(OPTIONAL)
            .chain(["janus-ui.exe"])
        {
            let old = root.join(name);
            let new = stage.path().join(name);
            let existed = file_exists(&old)?;
            if file_exists(&new)? {
                fs::rename(new, old)?;
            } else if existed {
                fs::remove_file(old)?;
            }
        }
        for name in SAMPLES {
            let src = stage.path().join("scripts/lua").join(name);
            let dst = lua.join(name);
            if file_exists(&src)? && !file_exists(&dst)? {
                let mut out = OpenOptions::new().create_new(true).write(true).open(&dst)?;
                created_samples.push(dst);
                io::copy(&mut File::open(src)?, &mut out)?;
            }
        }
        launch()
    })();
    if result.is_err() {
        for dst in created_samples {
            let _ = fs::remove_file(dst);
        }
        backup.restore()?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_only_matching_packaging_kind() {
        let sandbox = tempfile::tempdir().unwrap();
        let local = sandbox.path().join("Local");
        for (relative, kind, marker) in [
            ("Programs/Janus", Kind::Setup, "setup"),
            ("Janus MSI", Kind::Msi, "msi"),
            ("Port", Kind::Portable, "portable"),
        ] {
            let dir = local.join(relative);
            fs::create_dir_all(&dir).unwrap();
            for f in REQUIRED {
                fs::write(dir.join(f), b"legacy").unwrap();
            }
            fs::write(dir.join(MARKER), marker).unwrap();
            if kind == Kind::Setup {
                fs::write(dir.join("Uninstall.exe"), b"fixture").unwrap();
            }
            assert_eq!(detect_at(&dir.join("janus-ui.exe"), &local).unwrap(), kind);
            fs::write(dir.join(MARKER), "unknown").unwrap();
            assert!(detect_at(&dir.join("janus-ui.exe"), &local).is_err());
        }
    }
    #[test]
    fn custom_installations_require_matching_registration() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("Local");
        let installation = tmp.path().join("custom path 中文");
        fs::create_dir_all(&installation).unwrap();
        for name in REQUIRED {
            fs::write(installation.join(name), b"test").unwrap();
        }
        let exe = installation.join("janus-ui.exe");
        fs::write(installation.join(MARKER), "msi").unwrap();
        assert_eq!(detect_at(&exe, &local).unwrap(), Kind::Msi);
        fs::write(installation.join(MARKER), "setup").unwrap();
        assert!(detect_at(&exe, &local).is_err());
        fs::write(installation.join("Uninstall.exe"), "test").unwrap();
        assert_eq!(detect_at(&exe, &local).unwrap(), Kind::Setup);
    }
    #[test]
    fn msi_registration_must_belong_to_exact_installation() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("Local");
        let default = local.join("Janus MSI");
        let custom = tmp.path().join("custom path");
        for root in [&default, &custom] {
            fs::create_dir_all(root).unwrap();
            fs::write(root.join("janus-ui.exe"), b"fixture").unwrap();
        }
        let old_exe = default.join("janus-ui.exe");
        let new_exe = custom.join("janus-ui.exe");
        assert!(msi_path_matches(&old_exe, &local, None));
        assert!(!msi_path_matches(&new_exe, &local, None));
        assert!(msi_path_matches(&new_exe, &local, Some(&custom)));
        assert!(!msi_path_matches(&old_exe, &local, Some(&custom)));
    }
    #[test]
    fn nsis_directory_argument_is_unquoted_final_value() {
        let path = Path::new(r"D:\Custom dir 中文\Janus");
        assert_eq!(
            setup_directory_arg(path).unwrap(),
            OsString::from(r"/D=D:\Custom dir 中文\Janus")
        );
        assert!(setup_directory_arg(Path::new(r"relative\folder")).is_err());
        assert!(setup_directory_arg(Path::new(r"D:\")).is_err());
        assert!(setup_directory_arg(Path::new("D:\\bad\"path")).is_err());
    }
    #[test]
    fn msi_directory_argument_quotes_only_property_value() {
        let path = Path::new(r"D:\Custom dir 中文\Janus");
        assert_eq!(
            msi_directory_arg(path).unwrap(),
            OsString::from(r#"JANUSFOLDER="D:\Custom dir 中文\Janus""#)
        );
        assert!(msi_directory_arg(Path::new(r"relative\folder")).is_err());
        assert!(msi_directory_arg(Path::new("D:\\bad\"path")).is_err());
    }
    #[test]
    fn installer_ownership_cannot_fallback_to_another_channel() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("janus-ui.exe");
        let alien = dir.path().join("other.exe");
        fs::write(&exe, b"fixture").unwrap();
        fs::write(&alien, b"another fixture").unwrap();
        assert!(registered(
            Kind::Portable,
            &exe,
            || panic!("portable must not read registry"),
            || panic!("portable must not read registry")
        ));
        assert!(registered(
            Kind::Setup,
            &exe,
            || Some(exe.clone()),
            || false
        ));
        assert!(!registered(
            Kind::Setup,
            &exe,
            || Some(alien.clone()),
            || true
        ));
        assert!(!registered(Kind::Setup, &exe, || None, || true));
        assert!(registered(Kind::Msi, &exe, || None, || true));
        assert!(!registered(Kind::Msi, &exe, || Some(exe.clone()), || false));
        let local = dir.path().join("Local");
        let misplaced = local.join("Programs/Janus");
        fs::create_dir_all(&misplaced).unwrap();
        for file in REQUIRED {
            fs::write(misplaced.join(file), b"legacy").unwrap();
        }
        assert!(detect_at(&misplaced.join("janus-ui.exe"), &local).is_err());
    }
    fn zip_file(dir: &Path, extra: Option<&str>) -> File {
        let path = dir.join("fixture.zip");
        {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            for name in REQUIRED.into_iter().chain([
                "janus-automation-lua.exe",
                "Lua-LICENSE",
                "scripts/lua/preview-ping.lua",
            ]) {
                writer
                    .start_file(
                        format!("Janus/{name}"),
                        zip::write::SimpleFileOptions::default(),
                    )
                    .unwrap();
                writer.write_all(b"new").unwrap();
            }
            if let Some(extra) = extra {
                writer
                    .start_file(extra, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(b"not allowed").unwrap();
            }
            writer.finish().unwrap();
        }
        File::open(path).unwrap()
    }
    #[test]
    fn portable_replaces_only_managed_files_and_rolls_back_failed_launch() {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("Janus");
        fs::create_dir(&root).unwrap();
        for name in REQUIRED {
            fs::write(root.join(name), b"old").unwrap();
        }
        let lua = safe_script_dirs(&root).unwrap();
        fs::write(lua.join("preview-ping.lua"), b"user edited").unwrap();
        fs::write(root.join("settings.json"), b"user config").unwrap();
        let mut malicious = zip_file(sandbox.path(), Some("Janus/../escape"));
        assert!(update_portable(&root, &mut malicious, || Ok(())).is_err());
        drop(malicious);
        let mut failed = zip_file(sandbox.path(), None);
        assert!(update_portable(&root, &mut failed, || Err(invalid())).is_err());
        assert_eq!(fs::read(root.join("janus-ui.exe")).unwrap(), b"old");
        assert!(!root.join("janus-automation-lua.exe").exists());
        drop(failed);
        let mut valid = zip_file(sandbox.path(), None);
        update_portable(&root, &mut valid, || Ok(())).unwrap();
        assert_eq!(fs::read(root.join("janus-ui.exe")).unwrap(), b"new");
        assert_eq!(
            fs::read(root.join("janus-automation-lua.exe")).unwrap(),
            b"new"
        );
        assert_eq!(
            fs::read(lua.join("preview-ping.lua")).unwrap(),
            b"user edited"
        );
        assert_eq!(
            fs::read(root.join("settings.json")).unwrap(),
            b"user config"
        );
    }
}

#[cfg(test)]
mod diagnostic_receipt_tests {
    use super::*;
    #[test]
    fn verified_directory_receipt_import_is_once_and_preserves_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let incident = Incident::new(
            Domain::Install,
            Operation::Upgrade,
            Reason::Failed,
            Severity::Error,
        );
        let (pid, _) = incident.id.parts();
        write_receipt(dir.path(), incident).unwrap();
        assert_eq!(read_receipt(dir.path(), pid).unwrap().id, incident.id);
        assert!(read_receipt(dir.path(), pid).is_none());
        assert_eq!(
            fs::read(dir.path().join(DIAGNOSTIC_RECEIPT)).unwrap(),
            encode_receipt(incident).unwrap()
        );
    }
    #[test]
    fn strict_receipt_is_typed_bounded_and_pid_bound() {
        let incident = Incident::new(
            Domain::Install,
            Operation::Upgrade,
            Reason::RecoveryRequired,
            Severity::Error,
        );
        let (pid, _) = incident.id.parts();
        let bytes = encode_receipt(incident).unwrap();
        assert_eq!(decode_receipt(&bytes, pid).unwrap().id, incident.id);
        assert!(decode_receipt(&bytes, pid.wrapping_add(1)).is_none());
        assert!(decode_receipt(&bytes[..20], pid).is_none());
        let mut bad = bytes;
        bad[20] = 99;
        assert!(decode_receipt(&bad, pid).is_none());
        assert!(decode_receipt(b"C:\\private\\token", pid).is_none());
    }
}
