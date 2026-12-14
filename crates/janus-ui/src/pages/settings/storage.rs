//! Versioned, explicit, process-safe local settings. No device state or MCP grants.
use super::preferences::{SECTIONS, Section, SettingsApi, Values};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
const INVALID: &str = "配置损坏或不兼容。已保留原件；请先备份并移走原文件，再重新保存。";
const DENIED: &str = "设置目录不可写或目标只读。未覆盖原件。";
const STALE: &str = "已有更新的设置，请重启后核对再保存。";
const IO: &str = "写入或同步失败，原设置和草稿已保留。";
pub fn location() -> Result<PathBuf, &'static str> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Janus").join("preferences-v1.json"))
        .ok_or("未找到本地应用数据目录。")
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    version: u8,
    pub revision: u64,
    pub values: Values,
}
fn check(v: &Values) -> Result<(), &'static str> {
    for s in SECTIONS {
        if !matches!(s, Section::Shortcuts | Section::About) {
            v.validate(s)?;
        }
    }
    if v.path.len() > 2048
        || v.skip > 10000
        || v.window > 3600
        || v.ble > 60
        || v.tcp > 120
        || !(5..=600).contains(&v.mqtt)
        || !(500..=100000).contains(&v.lines)
        || !(16..=1024).contains(&v.mib)
    {
        return Err("偏好值超出可用范围。");
    }
    Ok(())
}
pub fn read(path: &Path) -> Result<Option<Snapshot>, &'static str> {
    let f = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("设置文件不可读，已保留原件。"),
    };
    let mut bytes = Vec::new();
    f.take(65537).read_to_end(&mut bytes).map_err(|_| INVALID)?;
    if bytes.len() > 65536 {
        return Err(INVALID);
    }
    let snap: Snapshot = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if snap.version != 1 || snap.revision == 0 || check(&snap.values).is_err() {
        return Err(INVALID);
    }
    Ok(Some(snap))
}
pub struct LocalStore {
    pub path: PathBuf,
    pub revision: u64,
}
impl LocalStore {
    pub fn save(&mut self, values: &Values) -> Result<(), &'static str> {
        check(values)?;
        let dir = self.path.parent().ok_or(DENIED)?;
        fs::create_dir_all(dir).map_err(|_| DENIED)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path.with_extension("lock"))
            .map_err(|_| DENIED)?;
        lock.try_lock()
            .map_err(|_| "其他窗口正在保存，请稍后重试。")?;
        let revision = read(&self.path)?.map_or(0, |s| s.revision);
        if self.revision != revision {
            return Err(STALE);
        }
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.permissions().readonly() || !m.is_file())
        {
            return Err(DENIED);
        }
        let next = revision.checked_add(1).ok_or(STALE)?;
        let bytes = serde_json::to_vec_pretty(&Snapshot {
            version: 1,
            revision: next,
            values: values.clone(),
        })
        .map_err(|_| IO)?;
        let tmp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|_| IO)?;
        let outcome = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if outcome.and_then(|_| fs::rename(&tmp, &self.path)).is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(IO);
        }
        self.revision = next;
        Ok(())
    }
}
impl SettingsApi for LocalStore {
    fn commit(&mut self, _: Section, snapshot: &Values) -> Result<(), &'static str> {
        self.save(snapshot)
    }
}
#[cfg(test)]
mod tests {
    use super::super::preferences::Drafts;
    use super::*;
    #[test]
    fn revisioned_explicit_save_reopens_rejects_stale_and_preserves_corruption() {
        let dir = std::env::temp_dir().join(format!(
            "janus-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut store = LocalStore {
            revision: 0,
            path: path.clone(),
        };
        let mut d = Drafts::default();
        for i in 1..=7 {
            d.draft.size = 14 + i;
            d.apply(&mut store).unwrap();
        }
        let saved = read(&path).unwrap().unwrap();
        assert_eq!(saved.revision, 7);
        assert_eq!(saved.values, d.applied);
        let mut concurrent = LocalStore {
            revision: 6,
            path: path.clone(),
        };
        d.draft.size = 22;
        assert_eq!(d.apply(&mut concurrent), Err(STALE));
        assert_eq!(d.applied.size, 21);
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, b"uncommitted").unwrap();
        assert_eq!(d.apply(&mut store), Err(IO));
        assert_eq!(store.revision, 7);
        assert_eq!(read(&path).unwrap().unwrap().revision, 7);
        assert_eq!(d.draft.size, 22);
        fs::write(&path, b"corrupt").unwrap();
        assert_eq!(d.apply(&mut store), Err(INVALID));
        assert_eq!(fs::read(&path).unwrap(), b"corrupt");
        for p in [path.with_extension("lock"), path, tmp] {
            fs::remove_file(p).unwrap()
        }
        fs::remove_dir(dir).unwrap();
    }
}
