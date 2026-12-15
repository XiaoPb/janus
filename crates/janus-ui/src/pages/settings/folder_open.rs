//! Hand an absolute directory to the desktop shell. Never send the path to diagnostics.
use std::{io, path::Path};

#[derive(Debug)]
struct Failure {
    stage: &'static str,
    kind: io::ErrorKind,
    code: Option<i32>,
}

impl Failure {
    fn from_io(stage: &'static str, error: io::Error) -> Self {
        Self {
            stage,
            kind: error.kind(),
            code: error.raw_os_error(),
        }
    }

    fn new(stage: &'static str, kind: io::ErrorKind, code: Option<i32>) -> Self {
        Self { stage, kind, code }
    }

    fn report(&self) {
        crate::runtime_log::folder_open_failed(
            self.stage,
            std::env::consts::OS,
            self.kind,
            self.code,
        );
    }
}

pub(super) fn owner_window(window: &gpui_kit::Window) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

pub(super) fn open(path: &Path, owner: Option<isize>) -> io::Result<()> {
    open_with(path, |path| platform_open(path, owner)).map_err(|failure| {
        failure.report();
        io::Error::from(failure.kind)
    })
}

fn open_with(path: &Path, open: impl FnOnce(&Path) -> Result<(), Failure>) -> Result<(), Failure> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(Failure::new("validate", io::ErrorKind::InvalidInput, None));
    }
    // Do not treat DOS device names or GLOBALROOT namespaces as file-manager targets.
    #[cfg(windows)]
    if matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::DeviceNS(_) | std::path::Prefix::Verbatim(_))
    ) {
        return Err(Failure::new("validate", io::ErrorKind::InvalidInput, None));
    }
    std::fs::create_dir_all(path).map_err(|error| Failure::from_io("create_directory", error))?;
    open(path)
}

#[cfg(windows)]
fn platform_open(path: &Path, owner: Option<isize>) -> Result<(), Failure> {
    let path = path.to_owned();
    // GPUI's background executor doesn't guarantee a COM apartment model.
    std::thread::Builder::new()
        .name("janus-open-folder".into())
        .spawn(move || open_in_sta(&path, owner))
        .map_err(|err| Failure::from_io("launch", err))?
        .join()
        .map_err(|_| Failure::new("launch", io::ErrorKind::Other, None))?
}

#[cfg(windows)]
fn open_in_sta(path: &Path, owner: Option<isize>) -> Result<(), Failure> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::HWND,
            System::{
                Com::{
                    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
                    CoTaskMemFree, CoUninitialize, IBindCtx,
                },
                Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegOpenKeyExW},
            },
            UI::{
                Shell::{
                    Common::ITEMIDLIST, SEE_MASK_CLASSKEY, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST,
                    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
                    SHParseDisplayName, ShellExecuteExW,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{Owned, PCWSTR, w},
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Only constructed after successful initialization on this thread.
            unsafe { CoUninitialize() }
        }
    }
    struct Pidl(*mut ITEMIDLIST);
    impl Drop for Pidl {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SHParseDisplayName allocates the returned list with the COM allocator.
                unsafe { CoTaskMemFree(Some(self.0.cast())) }
            }
        }
    }
    fn hresult(stage: &'static str, error: windows::core::Error) -> Failure {
        let code = error.code().0;
        let kind = if (code as u32 & 0xffff_0000) == 0x8007_0000 {
            io::Error::from_raw_os_error(code & 0xffff).kind()
        } else {
            io::ErrorKind::Other
        };
        Failure::new(stage, kind, Some(code))
    }

    // File-system and Shell path syntaxes differ. Ordinary paths from settings
    // may contain forward slashes, but never rewrite the verbatim Windows namespace.
    let shell_path = if path.components().next().is_some_and(|component| {
        matches!(component, std::path::Component::Prefix(prefix) if prefix.kind().is_verbatim())
    }) {
        path.to_owned()
    } else {
        path.components().collect()
    };
    let wide: Vec<u16> = shell_path.as_os_str().encode_wide().chain([0]).collect();
    let name = PCWSTR(wide.as_ptr());
    let hwnd = owner.map_or(HWND::default(), |owner| HWND(owner as *mut _));
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|error| hresult("initialize_com", error))?;
        let _apartment = Apartment;
        let mut pidl = Pidl(std::ptr::null_mut());
        // Use the folder PIDL and the 'open' verb: selecting that PIDL with
        // SHOpenFolderAndSelectItems(cidl=0) would open its *parent* instead.
        let first = SHParseDisplayName(name, None::<&IBindCtx>, &mut pidl.0, 0, None)
            .map_err(|error| hresult("parse_pidl", error))
            .and_then(|()| {
                if pidl.0.is_null() {
                    return Err(Failure::new("parse_pidl", io::ErrorKind::InvalidData, None));
                }
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC | SEE_MASK_IDLIST,
                    lpVerb: w!("open"),
                    hwnd,
                    lpIDList: pidl.0.cast(),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                ShellExecuteExW(&mut info).map_err(|error| hresult("open_pidl", error))
            });
        if let Err(first_failure) = first {
            // The folder-specific explore verb by path can still work if the
            // default open handler declines the parsed item ID.
            let mut info = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
                lpVerb: w!("explore"),
                hwnd,
                lpFile: name,
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            match ShellExecuteExW(&mut info) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let second_failure = hresult("shell_execute", error);
                    match open_registered_manager(&shell_path) {
                        Ok(route) => {
                            crate::runtime_log::folder_opened_via(route);
                            return Ok(());
                        }
                        // The API may have queued the tab before timing out. Don't open
                        // a second window when its result is unknown.
                        Err(failure) if failure.stage == "arke_tab_timeout" => {
                            return Err(failure);
                        }
                        Err(failure) => failure.report(),
                    }
                    if !pidl.0.is_null() {
                        // Deliberately use the system Folder class, not HKCR's merged
                        // per-user override. This does not change any association.
                        let stock = (|| {
                            let mut key = HKEY::default();
                            RegOpenKeyExW(
                                HKEY_LOCAL_MACHINE,
                                w!(r"Software\Classes\Folder"),
                                None,
                                KEY_READ,
                                &mut key,
                            )
                            .ok()
                            .map_err(|error| hresult("system_folder_class", error))?;
                            let key = Owned::new(key);
                            let mut info = SHELLEXECUTEINFOW {
                                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                                fMask: SEE_MASK_IDLIST
                                    | SEE_MASK_CLASSKEY
                                    | SEE_MASK_NOASYNC
                                    | SEE_MASK_FLAG_NO_UI,
                                hwnd,
                                lpVerb: w!("open"),
                                lpIDList: pidl.0.cast(),
                                hkeyClass: *key,
                                nShow: SW_SHOWNORMAL.0,
                                ..Default::default()
                            };
                            ShellExecuteExW(&mut info)
                                .map_err(|error| hresult("system_folder_open", error))
                        })();
                        match stock {
                            Ok(()) => {
                                crate::runtime_log::folder_opened_via("system_folder");
                                return Ok(());
                            }
                            Err(failure) => failure.report(),
                        }
                    }
                    // Machine-level Folder verbs may both invoke the same
                    // registered third-party handler. Use Shell's explicit
                    // reveal API as the final route, without changing associations.
                    let reveal = (|| {
                        let child = reveal_child(&shell_path);
                        let mut selected = Pidl(std::ptr::null_mut());
                        let mut selected_name = Vec::new();
                        if let Some(child) = child {
                            selected_name.extend(child.as_os_str().encode_wide().chain([0]));
                            SHParseDisplayName(
                                PCWSTR(selected_name.as_ptr()),
                                None::<&IBindCtx>,
                                &mut selected.0,
                                0,
                                None,
                            )
                            .map_err(|err| hresult("reveal_pidl", err))?;
                        } else if pidl.0.is_null() {
                            SHParseDisplayName(name, None::<&IBindCtx>, &mut selected.0, 0, None)
                                .map_err(|err| hresult("reveal_pidl", err))?;
                        }
                        let target = if selected.0.is_null() {
                            pidl.0
                        } else {
                            selected.0
                        };
                        if target.is_null() {
                            return Err(Failure::new(
                                "reveal_pidl",
                                io::ErrorKind::InvalidData,
                                None,
                            ));
                        }
                        // With no relative items, Shell opens the item's parent.
                        // A safe child reveals the exact requested directory; if empty,
                        // reveal the directory itself under its parent.
                        SHOpenFolderAndSelectItems(target, None, 0)
                            .map_err(|err| hresult("reveal_pidl", err))
                    })();
                    reveal.inspect_err(|_| {
                        first_failure.report();
                        second_failure.report();
                    })
                }
            }
        } else {
            Ok(())
        }
    }
}

#[cfg(windows)]
fn open_registered_manager(path: &Path) -> Result<&'static str, Failure> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStringExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use windows::{
        Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW},
        core::{PWSTR, w},
    };

    let mut length = 0u32;
    // Query the executable only, never parse or execute the registry's command line.
    let first = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            w!("Folder"),
            w!("open"),
            None,
            &mut length,
        )
    };
    if !(2..=32_768).contains(&length) {
        return Err(Failure::new(
            "registered_handler",
            io::ErrorKind::NotFound,
            Some(first.0),
        ));
    }
    let mut wide = vec![0u16; length as usize];
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            w!("Folder"),
            w!("open"),
            Some(PWSTR(wide.as_mut_ptr())),
            &mut length,
        )
    };
    result.ok().map_err(|err| {
        Failure::new(
            "registered_handler",
            io::ErrorKind::Other,
            Some(err.code().0),
        )
    })?;
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    let manager = std::path::PathBuf::from(OsString::from_wide(&wide[..end]));
    let executable = manager
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    let unsupported = manager.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("explorer.exe") || name.eq_ignore_ascii_case("janus-ui.exe")
    });
    if !manager.is_absolute() || !executable || unsupported || !manager.is_file() {
        return Err(Failure::new(
            "registered_handler",
            io::ErrorKind::Unsupported,
            None,
        ));
    }
    // The Arke v1 Integration API can reuse a window even when a plain path
    // argument follows Arke's multi-window preference. Only opt in for the
    // currently registered executable; no install paths or registry edits.
    if manager
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("arke.exe"))
        && let Some(request) = arke_tab_request(path)
    {
        match open_arke_tab(&manager, &request) {
            Ok(()) => return Ok("registered_manager_tab"),
            Err(failure) if failure.stage == "arke_tab_timeout" => {
                return Err(failure);
            }
            Err(failure) => failure.report(),
        }
    }
    // The registered GUI executable receives one literal folder argument.
    // This doesn't invoke a shell interpreter or ask for elevation.
    let mut child = Command::new(manager)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Failure::from_io("registered_launch", error))?;
    let until = Instant::now() + Duration::from_millis(200);
    loop {
        match child
            .try_wait()
            .map_err(|error| Failure::from_io("registered_exit", error))?
        {
            Some(status) if status.success() => return Ok("registered_manager"),
            Some(status) => {
                return Err(Failure::new(
                    "registered_exit",
                    io::ErrorKind::Other,
                    status.code(),
                ));
            }
            None if Instant::now() >= until => return Ok("registered_manager"),
            None => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

#[cfg(windows)]
fn arke_tab_request(path: &Path) -> Option<String> {
    Some(
        serde_json::json!({
            "v": 1, "cmd": "open", "new_tab": true, "path": path.to_str()?,
        })
        .to_string(),
    )
}

#[cfg(windows)]
fn open_arke_tab(manager: &Path, request: &str) -> Result<(), Failure> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt};
    use windows::{
        Win32::{
            Foundation::{
                ERROR_SUCCESS, ERROR_TIMEOUT, GetLastError, LPARAM, SetLastError, WPARAM,
            },
            System::{
                DataExchange::COPYDATASTRUCT,
                Threading::{
                    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                    QueryFullProcessImageNameW,
                },
            },
            UI::WindowsAndMessaging::{
                FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
                WM_COPYDATA,
            },
        },
        core::{Owned, PCWSTR, PWSTR, w},
    };
    let unavailable = || Failure::new("arke_tab_target", io::ErrorKind::NotFound, None);
    // Arke documents ArkeWindow as the class of its main windows in Z-order.
    // Verify the window belongs to the executable Windows actually registered.
    let window =
        unsafe { FindWindowW(w!("ArkeWindow"), PCWSTR::null()) }.map_err(|_| unavailable())?;
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0 {
        return Err(unavailable());
    }
    let handle = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map(|handle| Owned::new(handle))
    }
    .map_err(|_| unavailable())?;
    let mut image = vec![0u16; 32768];
    let mut len = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            *handle,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(|_| unavailable())?;
    let actual = String::from_utf16_lossy(&image[..len as usize]);
    let expected = OsStr::new(manager).encode_wide().collect::<Vec<_>>();
    if !actual.eq_ignore_ascii_case(&String::from_utf16_lossy(&expected)) {
        return Err(unavailable());
    }

    let payload = COPYDATASTRUCT {
        dwData: 0x454B5241, // Arke Integration API discriminator.
        cbData: u32::try_from(request.len()).map_err(|_| unavailable())?,
        lpData: request.as_ptr().cast_mut().cast(),
    };
    let mut handled = 0;
    // Fire-and-forget JSON reply; the receiver returns TRUE for a handled
    // request. The native test verifies that it actually displayed the tab.
    let sent = unsafe {
        // The API may return zero without setting the thread's last error.
        SetLastError(ERROR_SUCCESS);
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&raw const payload) as isize),
            SMTO_ABORTIFHUNG,
            1500,
            Some(&mut handled),
        )
    };
    if sent.0 != 0 {
        return if handled == 0 {
            Err(unavailable())
        } else {
            Ok(())
        };
    }
    let code = unsafe { GetLastError() }.0 as i32;
    if code == ERROR_SUCCESS.0 as i32 || code == ERROR_TIMEOUT.0 as i32 {
        return Err(Failure::new(
            "arke_tab_timeout",
            io::ErrorKind::TimedOut,
            Some(code),
        ));
    }
    Err(Failure::from_io(
        "arke_tab_target",
        io::Error::from_raw_os_error(code),
    ))
}

#[cfg(windows)]
pub(super) fn pick_root(
    initial: Option<std::path::PathBuf>,
    owner: Option<isize>,
    title: &'static str,
) -> futures_channel::oneshot::Receiver<io::Result<Option<Vec<std::path::PathBuf>>>> {
    let (tx, rx) = futures_channel::oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("janus-pick-root".into())
        .spawn(move || {
            let initial = initial.as_deref().filter(|path| path.is_dir());
            let result = pick_root_in_sta(initial, owner, title)
                .map(|path| path.map(|path| vec![path]))
                .map_err(|failure| {
                    failure.report();
                    io::Error::from(failure.kind)
                });
            let _ = tx.send(result);
        });
    rx
}

#[cfg(windows)]
fn pick_root_in_sta(
    path: Option<&Path>,
    owner: Option<isize>,
    title: &str,
) -> Result<Option<std::path::PathBuf>, Failure> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IBindCtx,
            },
            UI::Shell::{
                FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                SIGDN_FILESYSPATH,
            },
        },
        core::PCWSTR,
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Created only after successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }

    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let result = unsafe {
        (|| -> windows::core::Result<Option<std::path::PathBuf>> {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let _apartment = Apartment;
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_FORCEFILESYSTEM
                    | FOS_NOCHANGEDIR
                    | FOS_PATHMUSTEXIST
                    | FOS_PICKFOLDERS,
            )?;
            if let Some(path) = path {
                let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
                // If the old location has become inaccessible, let the picker use
                // its normal starting directory instead of preventing selection.
                if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                    PCWSTR(path.as_ptr()),
                    None::<&IBindCtx>,
                ) {
                    let _ = dialog.SetFolder(&folder);
                }
            }
            dialog.SetTitle(PCWSTR(title.as_ptr()))?;
            if let Err(error) = dialog.Show(owner.map(|owner| HWND(owner as *mut _))) {
                return if error.code() == ERROR_CANCELLED.to_hresult() {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let owned = std::ffi::OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.0.cast()));
            Ok(Some(owned.into()))
        })()
    };

    result.map_err(|error| {
        let code = error.code().0;
        let kind = if (code as u32 & 0xffff_0000) == 0x8007_0000 {
            io::Error::from_raw_os_error(code & 0xffff).kind()
        } else {
            io::ErrorKind::Other
        };
        Failure::new("pick_folder", kind, Some(code))
    })
}

#[cfg(windows)]
fn reveal_child(directory: &Path) -> Option<std::path::PathBuf> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::read_dir(directory)
        .ok()?
        .take(4096)
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || !(metadata.is_file() || metadata.is_dir())
            {
                return None;
            }
            let name = entry.file_name();
            let is_log = metadata.is_file()
                && Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("log"));
            Some((entry.path(), (is_log, metadata.modified().ok(), name)))
        })
        .max_by(|(_, lhs), (_, rhs)| lhs.cmp(rhs))
        .map(|(path, _)| path)
}

#[cfg(not(windows))]
fn platform_open(path: &Path, _: Option<isize>) -> Result<(), Failure> {
    fn run(program: &str, args: &[&str], path: &Path) -> Result<(), Failure> {
        use std::process::{Command, Stdio};
        // Run on the existing background task, and don't inherit stderr/stdout
        // from file-manager launchers: they may print the user's path.
        let status = Command::new(program)
            .args(args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| Failure::from_io("launch", error))?;
        if status.success() {
            Ok(())
        } else {
            Err(Failure::new("exit", io::ErrorKind::Other, status.code()))
        }
    }

    if cfg!(target_os = "macos") {
        run("/usr/bin/open", &[], path)
    } else {
        match run("xdg-open", &[], path) {
            Err(failure)
                if failure.stage == "launch" && failure.kind == io::ErrorKind::NotFound =>
            {
                run("gio", &["open"], path).map_err(|secondary| {
                    failure.report();
                    secondary
                })
            }
            outcome => outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows desktop; opens the directory named in JANUS_TEST_OPEN_FOLDER"]
    fn native_janus_folder_open() {
        let path = std::env::var_os("JANUS_TEST_OPEN_FOLDER").expect("set a fixture directory");
        let path = Path::new(&path);
        assert!(path.is_dir());
        super::open(path, None).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn arke_tab_request_has_literal_folder_and_new_tab() {
        let path = Path::new(r"C:\日志目录\含 空格&符号");
        let request: serde_json::Value =
            serde_json::from_str(&arke_tab_request(path).unwrap()).unwrap();
        assert_eq!(request["v"], 1);
        assert_eq!(request["cmd"], "open");
        assert_eq!(request["new_tab"], true);
        assert_eq!(request["path"], path.to_str().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn reveal_prefers_log_and_can_use_an_immediate_directory() {
        let root = std::env::temp_dir().join(format!(
            "janus-reveal-child-{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        let dir = root.join("device");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(reveal_child(&root), Some(dir.clone()));
        let logfile = root.join("current.LOG");
        std::fs::write(&logfile, []).unwrap();
        let csv = root.join("recent.csv");
        std::fs::write(&csv, []).unwrap();
        assert_eq!(reveal_child(&root), Some(logfile.clone()));
        std::fs::remove_file(logfile).unwrap();
        std::fs::remove_file(csv).unwrap();
        std::fs::remove_dir(dir).unwrap();
        assert_eq!(reveal_child(&root), None);
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn validate_before_open_and_preserve_safe_failure_fields() {
        for path in [Path::new("relative"), Path::new("/fatal\0suffix")] {
            let error = open_with(path, |_| panic!("must not launch")).unwrap_err();
            assert_eq!(error.stage, "validate");
            assert_eq!(error.kind, io::ErrorKind::InvalidInput);
            assert_eq!(error.code, None);
        }
        let root = std::env::temp_dir().join(format!(
            "janus-open-folder-{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        let path = root.join("应用日志");
        open_with(&path, |requested| {
            assert_eq!(requested, path);
            assert!(requested.is_dir());
            Ok(())
        })
        .unwrap();
        let failure = open_with(&path, |_| {
            Err(Failure::new(
                "open_pidl",
                io::ErrorKind::PermissionDenied,
                Some(5),
            ))
        })
        .unwrap_err();
        assert_eq!(
            (failure.stage, failure.kind, failure.code),
            ("open_pidl", io::ErrorKind::PermissionDenied, Some(5))
        );
        let file = root.join("not-a-folder");
        std::fs::write(&file, []).unwrap();
        let failure = open_with(&file, |_| panic!("must not launch")).unwrap_err();
        assert_eq!(failure.stage, "create_directory");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
