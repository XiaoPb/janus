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
#[derive(Clone, Copy)]
pub(crate) enum Filter {
    Csv { en: bool },
    Smp,
    Goodix,
    Json,
    Lua,
    Elf,
    Obj,
}
impl Filter {
    fn types(self) -> (Vec<COMDLG_FILTERSPEC>, Option<windows::core::PCWSTR>) {
        let spec = |name, pattern| COMDLG_FILTERSPEC {
            pszName: name,
            pszSpec: pattern,
        };
        let (name, pattern, extension) = match self {
            Filter::Json => (w!("JSON (*.json)"), w!("*.json"), w!("json")),
            Filter::Lua => (w!("Lua (*.lua)"), w!("*.lua"), w!("lua")),
            Filter::Obj => (w!("OBJ (*.obj)"), w!("*.obj"), w!("obj")),
            Filter::Elf => {
                return (
                    vec![spec(w!("ELF/AXF (*.elf;*.axf)"), w!("*.elf;*.axf"))],
                    None,
                );
            }
            Filter::Csv { en } => {
                let all = if en {
                    w!("All files (*.*)")
                } else {
                    w!("所有文件 (*.*)")
                };
                return (
                    vec![
                        spec(w!("CSV (*.csv)"), w!("*.csv")),
                        spec(w!("TXT (*.txt)"), w!("*.txt")),
                        spec(all, w!("*.*")),
                    ],
                    None,
                );
            }
            Filter::Smp => (w!("SMP (*.zip)"), w!("*.zip"), w!("zip")),
            Filter::Goodix => (w!("Goodix (*.bin;*.zip)"), w!("*.bin;*.zip"), w!("bin")),
        };
        (vec![spec(name, pattern)], Some(extension))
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
        let (types, ext) = filter.types();
        dialog.SetFileTypes(&types)?;
        dialog.SetFileTypeIndex(1)?;
        if let Some(ext) = ext {
            dialog.SetDefaultExtension(ext)?;
        }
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
    fn rtt_picker_only_offers_elf_and_axf() {
        let (types, extension) = Filter::Elf.types();
        assert_eq!(types.len(), 1);
        assert!(extension.is_none());
        // SAFETY: The glob pointer is a static NUL-terminated w! string.
        unsafe {
            assert_eq!(types[0].pszSpec.to_string().unwrap(), "*.elf;*.axf");
        }
    }

    #[test]
    fn orientation_picker_only_offers_obj() {
        let (types, extension) = Filter::Obj.types();
        assert_eq!(types.len(), 1);
        // SAFETY: Static NUL-terminated filter strings.
        unsafe {
            assert_eq!(types[0].pszName.to_string().unwrap(), "OBJ (*.obj)");
            assert_eq!(types[0].pszSpec.to_string().unwrap(), "*.obj");
            assert_eq!(extension.unwrap().to_string().unwrap(), "obj");
        }
    }
    #[test]
    fn automation_filters_match_only_the_intended_suffix() {
        for (kind, pattern, extension) in [
            (Filter::Json, "*.json", "json"),
            (Filter::Lua, "*.lua", "lua"),
        ] {
            let (types, ext) = kind.types();
            assert_eq!(types.len(), 1);
            // SAFETY: Both strings are static and NUL-terminated by w!.
            unsafe {
                assert_eq!(types[0].pszSpec.to_string().unwrap(), pattern);
                assert_eq!(ext.unwrap().to_string().unwrap(), extension);
            }
        }
    }
    #[test]
    fn plot_dialog_lists_csv_txt_and_all_in_order_without_forcing_a_suffix() {
        for en in [true, false] {
            let (types, extension) = Filter::Csv { en }.types();
            let all = if en {
                "All files (*.*)"
            } else {
                "所有文件 (*.*)"
            };
            assert!(extension.is_none());
            assert_eq!(types.len(), 3);
            for (ty, (label, pattern)) in types.iter().zip([
                ("CSV (*.csv)", "*.csv"),
                ("TXT (*.txt)", "*.txt"),
                (all, "*.*"),
            ]) {
                // SAFETY: Both strings are static and NUL-terminated by w!.
                unsafe {
                    assert_eq!(ty.pszName.to_string().unwrap(), label);
                    assert_eq!(ty.pszSpec.to_string().unwrap(), pattern);
                }
            }
        }
    }
    #[test]
    #[ignore = "requires Windows Shell, does not show a dialog"]
    fn native_dialog_supports_each_plot_type_and_defaults_to_csv() {
        with_file_dialog(Filter::Csv { en: true }, |dialog| {
            // SAFETY: The dialog belongs to this test's initialized apartment.
            unsafe {
                assert_eq!(dialog.GetFileTypeIndex()?, 1);
                for index in [2, 3, 1] {
                    dialog.SetFileTypeIndex(index)?;
                    assert_eq!(dialog.GetFileTypeIndex()?, index);
                }
            }
            Ok(())
        })
        .unwrap();
    }
}
