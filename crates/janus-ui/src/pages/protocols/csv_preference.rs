//! One application-wide preference for future GH3220 bindings. Never
//! persist session IDs, current writer status or an independent output path.
use crate::JanusApp;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "gh3220-preferences-v1.json";
const MAX_BYTES: u64 = 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    enabled: bool,
}

#[derive(Default)]
pub(super) struct Preference {
    loaded: Option<Snapshot>,
}

struct Snapshot {
    path: Option<PathBuf>,
    previous: Option<Vec<u8>>,
    enabled: bool,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        _ => return Err(()),
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| ())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(());
    }
    Ok(Some(bytes))
}

impl Snapshot {
    fn open(root: &Path) -> Result<Self, ()> {
        if !root.is_absolute() {
            return Err(());
        }
        let path = root.join(FILE);
        let previous = read(&path)?;
        let enabled = match &previous {
            Some(bytes) => {
                let document: Document = serde_json::from_slice(bytes).map_err(|_| ())?;
                if document.version != 1 {
                    return Err(());
                }
                document.enabled
            }
            None => true,
        };
        Ok(Self {
            path: Some(path),
            previous,
            enabled,
        })
    }

    fn save(&mut self, enabled: bool) -> Result<(), ()> {
        let Some(path) = &self.path else {
            self.enabled = enabled;
            return Ok(());
        };
        let parent = path.parent().ok_or(())?;
        fs::create_dir_all(parent).map_err(|_| ())?;
        let lock_path = path.with_extension("lock");
        match fs::symlink_metadata(&lock_path) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            _ => return Err(()),
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|_| ())?;
        lock.try_lock().map_err(|_| ())?;
        if read(path)? != self.previous {
            return Err(());
        }
        let data = serde_json::to_vec(&Document {
            version: 1,
            enabled,
        })
        .map_err(|_| ())?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| ())?;
        temp.write_all(&data).map_err(|_| ())?;
        temp.as_file().sync_all().map_err(|_| ())?;
        if read(path)? != self.previous {
            return Err(());
        }
        if self.previous.is_none() {
            temp.persist_noclobber(path).map_err(|_| ())?;
        } else {
            temp.persist(path).map_err(|_| ())?;
        }
        self.previous = Some(data);
        self.enabled = enabled;
        Ok(())
    }
}

impl Preference {
    fn load(&mut self, root: Option<&Path>) -> bool {
        self.loaded = match root {
            Some(root) => Snapshot::open(root).ok(),
            None => Some(Snapshot {
                path: None,
                previous: None,
                enabled: self
                    .loaded
                    .as_ref()
                    .is_none_or(|s| s.path.is_none() && s.enabled),
            }),
        };
        self.get() == Ok(true)
    }
    fn get(&self) -> Result<bool, ()> {
        self.loaded.as_ref().map(|s| s.enabled).ok_or(())
    }
    fn set(&mut self, enabled: bool) -> Result<(), ()> {
        self.loaded.as_mut().ok_or(())?.save(enabled)
    }
}

impl JanusApp {
    /// Called only after a new binding succeeds, outside the render path.
    pub(super) fn load_gh3220_auto_csv(&mut self) -> bool {
        if self.is_mock() {
            return false;
        }
        let root = self.preferences.dashboard_layout_root();
        self.protocol_panel.csv_preference.load(root.as_deref())
    }

    pub(crate) fn gh3220_auto_csv(&self) -> Result<bool, ()> {
        if self.is_mock() {
            return Err(());
        }
        self.protocol_panel.csv_preference.get()
    }

    pub(crate) fn set_gh3220_auto_csv(&mut self, enabled: bool) -> Result<(), ()> {
        if self.is_mock() {
            return Err(());
        }
        self.protocol_panel.csv_preference.set(enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_defaults_on_and_explicit_off_survives_a_new_binding() {
        let dir = tempfile::tempdir().unwrap();
        let mut setting = Preference::default();
        assert!(setting.get().is_err());
        assert!(setting.load(Some(dir.path())));
        assert!(!dir.path().join(FILE).exists());
        setting.set(false).unwrap();
        assert_eq!(setting.get(), Ok(false));
        assert!(!Preference::default().load(Some(dir.path())));
        setting.set(true).unwrap();
        assert!(Preference::default().load(Some(dir.path())));
    }

    #[test]
    fn corrupt_or_future_file_blocks_auto_recording_and_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        for bytes in [
            b"{}".as_slice(),
            br#"{"version":2,"enabled":true}"#,
            br#"{"version":1,"enabled":true,"unexpected":1}"#,
            &vec![0; 1025],
        ] {
            std::fs::write(&path, bytes).unwrap();
            let mut setting = Preference::default();
            assert!(!setting.load(Some(dir.path())));
            assert!(setting.get().is_err());
            assert!(setting.set(true).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn occupied_lock_or_stale_snapshot_cannot_overwrite_another_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let mut first = Preference::default();
        let mut stale = Preference::default();
        assert!(first.load(Some(dir.path())));
        assert!(stale.load(Some(dir.path())));
        let lock = std::fs::File::create(path.with_extension("lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(first.set(false).is_err());
        assert_eq!(first.get(), Ok(true));
        drop(lock);
        first.set(false).unwrap();
        assert!(stale.set(false).is_err());
        assert_eq!(stale.get(), Ok(true));
        assert!(!stale.load(Some(dir.path())));
    }

    #[test]
    fn memory_setting_does_not_touch_disk_or_reset_on_rebind() {
        let mut setting = Preference::default();
        assert!(setting.load(None));
        setting.set(false).unwrap();
        assert!(!setting.load(None));
    }
}
