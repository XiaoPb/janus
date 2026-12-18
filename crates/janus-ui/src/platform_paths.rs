//! Platform paths for persisted settings and the default capture root.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum Desktop {
    Windows,
    Mac,
    Linux,
    Other,
}

impl Desktop {
    fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "macos" => Self::Mac,
            "linux" => Self::Linux,
            _ => Self::Other,
        }
    }

    fn config(self, home: Option<&Path>, base: Option<PathBuf>) -> Option<PathBuf> {
        let base = base.filter(|p| p.is_absolute());
        let home = home.filter(|p| p.is_absolute());
        match self {
            Self::Windows => Some(base?.join("Janus")),
            Self::Mac => Some(home?.join("Library/Application Support/Janus")),
            Self::Linux => Some(base.or_else(|| Some(home?.join(".config")))?.join("janus")),
            Self::Other => None,
        }
    }

    fn recording(
        self,
        exe: Option<&Path>,
        home: Option<&Path>,
        data: Option<PathBuf>,
    ) -> Option<PathBuf> {
        let home = home.filter(|p| p.is_absolute());
        match self {
            Self::Windows => Some(exe?.parent()?.to_owned()).filter(|p| p.is_absolute()),
            Self::Mac => self.config(home, None),
            Self::Linux => Some(
                data.filter(|p| p.is_absolute())
                    .or_else(|| Some(home?.join(".local/share")))?
                    .join("janus"),
            ),
            Self::Other => None,
        }
    }
}

#[cfg(any(windows, test))]
fn windows_package_root(
    home: Option<&Path>,
    local: Option<PathBuf>,
    family: Option<&str>,
) -> Option<PathBuf> {
    let family = family?;
    let (name, publisher) = family.split_once('_')?;
    if !(3..=50).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        || publisher.len() != 13
        || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    let base = local
        .filter(|p| p.is_absolute())
        .or_else(|| Some(home.filter(|p| p.is_absolute())?.join("AppData/Local")))?;
    // Use the physical package path, so Explorer outside the app container
    // opens the same files. LocalCache persists on this device without backup.
    Some(
        base.join("Packages")
            .join(family)
            .join("LocalCache")
            .join("Janus"),
    )
}

#[cfg(windows)]
fn packaged_windows_root(home: Option<&Path>) -> Option<PathBuf> {
    use windows::{
        Win32::{Foundation::ERROR_SUCCESS, Storage::Packaging::Appx::GetCurrentPackageFamilyName},
        core::PWSTR,
    };
    static FAMILY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let family = FAMILY.get_or_init(|| {
        // Native maximum is under 256 UTF-16 code units including the NUL.
        let mut buffer = [0u16; 256];
        let mut len = buffer.len() as u32;
        // The buffer is writable and its length comes from this exact array.
        let status =
            unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buffer.as_mut_ptr()))) };
        let value = buffer.get(..len as usize)?;
        if status != ERROR_SUCCESS || value.last() != Some(&0) {
            return None;
        }
        String::from_utf16(&value[..value.len() - 1]).ok()
    });
    windows_package_root(
        home,
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        family.as_deref(),
    )
}

#[cfg(not(windows))]
fn packaged_windows_root(_: Option<&Path>) -> Option<PathBuf> {
    None
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    let desktop = Desktop::current();
    let home = std::env::home_dir();
    if crate::windows_delivery::current().use_user_data_root() {
        return packaged_windows_root(home.as_deref());
    }
    let base = match desktop {
        Desktop::Windows => std::env::var_os("LOCALAPPDATA"),
        Desktop::Linux => std::env::var_os("XDG_CONFIG_HOME"),
        _ => None,
    };
    desktop.config(home.as_deref(), base.map(PathBuf::from))
}

pub(crate) fn default_recording_root() -> Option<PathBuf> {
    let home = std::env::home_dir();
    if crate::windows_delivery::current().use_user_data_root() {
        return packaged_windows_root(home.as_deref());
    }
    Desktop::current().recording(
        std::env::current_exe().ok().as_deref(),
        home.as_deref(),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
    )
}

/// Keep existing desktop picker defaults, but never fall back to a package's
/// installation directory or the working directory on a packaged Windows run.
pub(crate) fn export_start_dir(
    preferred: Option<PathBuf>,
    ordinary_default: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    select_export_dir(
        preferred,
        crate::windows_delivery::current().use_user_data_root(),
        default_recording_root,
        ordinary_default,
    )
}

fn select_export_dir(
    preferred: Option<PathBuf>,
    use_user_data: bool,
    user_data: impl FnOnce() -> Option<PathBuf>,
    ordinary_default: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    preferred.or_else(|| {
        if use_user_data {
            user_data()
        } else {
            ordinary_default()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_windows_uses_its_physical_user_storage_or_has_no_default() {
        let home = std::env::temp_dir().join("fixture home");
        let local = home.join("User data");
        let family = Some("Janus.Tool_0123456789abc");
        assert_eq!(
            windows_package_root(Some(&home), Some(local.clone()), family),
            Some(local.join("Packages/Janus.Tool_0123456789abc/LocalCache/Janus"))
        );
        assert_eq!(
            windows_package_root(Some(&home), Some("relative".into()), family),
            Some(home.join("AppData/Local/Packages/Janus.Tool_0123456789abc/LocalCache/Janus"))
        );
        assert_eq!(windows_package_root(None, None, family), None);
        for invalid in [
            None,
            Some("../Janus_0123456789abc"),
            Some("Janus_bad"),
            Some("Janus:C_0123456789abc"),
        ] {
            assert_eq!(
                windows_package_root(Some(&home), Some(local.clone()), invalid),
                None
            );
        }
    }

    #[test]
    fn packaged_export_preserves_explicit_root_and_never_uses_ordinary_fallback() {
        let custom = std::env::temp_dir().join("custom logs");
        assert_eq!(
            select_export_dir(
                Some(custom.clone()),
                true,
                || panic!("not default"),
                || panic!("not ordinary")
            ),
            Some(custom)
        );
        assert_eq!(
            select_export_dir(None, true, || None, || panic!("no package fallback to CWD")),
            None
        );
    }

    #[test]
    fn platform_defaults_keep_windows_portable_and_unix_outside_installation() {
        let home = std::env::temp_dir().join("fixture home");
        assert!(home.is_absolute());
        let bin = home.join("安装/Janus.app/Contents/MacOS/janus");
        let custom = home.join("xdg-dir");
        assert_eq!(
            Desktop::Windows
                .recording(Some(&bin), None, None)
                .as_deref(),
            bin.parent()
        );
        assert_eq!(
            Desktop::Windows.config(None, Some(custom.clone())),
            Some(custom.join("Janus"))
        );
        assert_eq!(
            Desktop::Mac.recording(Some(&bin), Some(&home), None),
            Some(home.join("Library/Application Support/Janus"))
        );
        assert_eq!(
            Desktop::Linux.recording(Some(&bin), Some(&home), Some(custom.clone())),
            Some(custom.join("janus"))
        );
        assert_eq!(
            Desktop::Linux.config(Some(&home), Some(custom.clone())),
            Some(custom.join("janus"))
        );
        assert_eq!(
            Desktop::Linux.recording(Some(&bin), Some(&home), Some("relative".into())),
            Some(home.join(".local/share/janus"))
        );
        assert_eq!(
            Desktop::Linux.config(Some(&home), Some("".into())),
            Some(home.join(".config/janus"))
        );
        assert_eq!(
            Desktop::Linux.recording(Some(&bin), Some(Path::new("relative")), None),
            None
        );
        assert_eq!(Desktop::Mac.recording(Some(&bin), None, None), None);
    }
}
