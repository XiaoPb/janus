use futures_channel::oneshot;
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    },
    core::{Result, w},
};

type Selection = Result<Option<Vec<PathBuf>>>;
const CSV_TYPES: [COMDLG_FILTERSPEC; 1] = [COMDLG_FILTERSPEC {
    pszName: w!("CSV (*.csv)"),
    pszSpec: w!("*.csv"),
}];

#[derive(Clone, Copy)]
pub(crate) enum Filter {
    Csv,
    Text,
    Smp,
    Goodix,
    Json,
    Lua,
}
impl Filter {
    fn types(
        self,
    ) -> (
        windows::core::PCWSTR,
        windows::core::PCWSTR,
        windows::core::PCWSTR,
    ) {
        match self {
            Filter::Json => (w!("JSON (*.json)"), w!("*.json"), w!("json")),
            Filter::Lua => (w!("Lua (*.lua)"), w!("*.lua"), w!("lua")),
            Filter::Csv => (CSV_TYPES[0].pszName, CSV_TYPES[0].pszSpec, w!("csv")),
            Filter::Text => (w!("TXT (*.txt)"), w!("*.txt"), w!("txt")),
            Filter::Smp => (w!("SMP (*.zip)"), w!("*.zip"), w!("zip")),
            Filter::Goodix => (w!("Goodix (*.bin;*.zip)"), w!("*.bin;*.zip"), w!("bin")),
        }
    }
}
pub(crate) fn pick(window: &Window, filter: Filter) -> oneshot::Receiver<Selection> {
    let (tx, rx) = oneshot::channel();
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(raw) = handle.as_raw()
    {
        let owner = raw.hwnd.get();
        // A fresh STA keeps the modal message loop off GPUI's executor. On failure
        // the sender drops, using the same error path as a cancelled GPUI task.
        let _ = std::thread::Builder::new()
            .name("file-picker".into())
            .spawn(move || {
                let _ = tx.send(show(owner, filter));
            });
    }
    rx
}

fn with_file_dialog<T>(
    filter: Filter,
    use_dialog: impl FnOnce(&IFileOpenDialog) -> Result<T>,
) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Created only after successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }

    // SAFETY: All COM objects stay on this thread and drop before the apartment.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FILEMUSTEXIST
                | FOS_PATHMUSTEXIST
                | FOS_FORCEFILESYSTEM
                | FOS_NOCHANGEDIR,
        )?;
        let (name, spec, ext) = filter.types();
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: name,
            pszSpec: spec,
        }])?;
        dialog.SetFileTypeIndex(1)?;
        dialog.SetDefaultExtension(ext)?;
        use_dialog(&dialog)
    }
}

fn show(owner: isize, filter: Filter) -> Selection {
    with_file_dialog(filter, |dialog| {
        // SAFETY: We pass the GPUI owner only as a native window handle. The
        // selected path remains owned by the shell allocator until freed here.
        unsafe {
            if let Err(err) = dialog.Show(Some(HWND(owner as *mut _))) {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(err);
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let selected = OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.0.cast()));
            Ok(Some(vec![PathBuf::from(selected)]))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_filters_match_only_the_intended_suffix() {
        for (kind, pattern, extension) in [
            (Filter::Json, "*.json", "json"),
            (Filter::Lua, "*.lua", "lua"),
        ] {
            let (_, spec, ext) = kind.types();
            // SAFETY: Both strings are static and NUL-terminated by w!.
            unsafe {
                assert_eq!(spec.to_string().unwrap(), pattern);
                assert_eq!(ext.to_string().unwrap(), extension);
            }
        }
    }
    #[test]
    #[ignore = "requires Windows Shell, does not open a dialog"]
    fn native_dialog_configures_csv_as_the_only_type() {
        with_file_dialog(Filter::Csv, |dialog| {
            // SAFETY: The dialog belongs to this test's initialized apartment.
            unsafe {
                assert_eq!(dialog.GetFileTypeIndex()?, 1);
                assert_eq!(CSV_TYPES.len(), 1);
                assert_eq!(CSV_TYPES[0].pszSpec.to_string()?, "*.csv");
            }
            Ok(())
        })
        .unwrap();
    }
}
