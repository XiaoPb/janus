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

pub(crate) fn config_dir() -> Option<PathBuf> {
    let desktop = Desktop::current();
    let base = match desktop {
        Desktop::Windows => std::env::var_os("LOCALAPPDATA"),
        Desktop::Linux => std::env::var_os("XDG_CONFIG_HOME"),
        _ => None,
    };
    desktop.config(std::env::home_dir().as_deref(), base.map(PathBuf::from))
}

pub(crate) fn default_recording_root() -> Option<PathBuf> {
    Desktop::current().recording(
        std::env::current_exe().ok().as_deref(),
        std::env::home_dir().as_deref(),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
