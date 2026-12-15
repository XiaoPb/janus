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

pub(super) fn open(path: &Path) -> io::Result<()> {
    open_with(path, platform_open).map_err(|failure| {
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
fn platform_open(path: &Path) -> Result<(), Failure> {
    let path = path.to_owned();
    // GPUI's background executor doesn't guarantee a COM apartment model.
    std::thread::Builder::new()
        .name("janus-open-folder".into())
        .spawn(move || open_in_sta(&path))
        .map_err(|err| Failure::from_io("launch", err))?
        .join()
        .map_err(|_| Failure::new("launch", io::ErrorKind::Other, None))?
}

#[cfg(windows)]
fn open_in_sta(path: &Path) -> Result<(), Failure> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
                CoUninitialize, IBindCtx,
            },
            UI::{
                Shell::{
                    Common::ITEMIDLIST, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC,
                    SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SHParseDisplayName,
                    ShellExecuteExW,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{PCWSTR, w},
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
                lpFile: name,
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            match ShellExecuteExW(&mut info) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let second_failure = hresult("shell_execute", error);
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
fn platform_open(path: &Path) -> Result<(), Failure> {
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
