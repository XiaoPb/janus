mod catalog;
mod defaults;
use super::*;
pub use catalog::{WorkspaceFile, WorkspaceMode};
use sha2::{Digest, Sha256};
use std::io::Read;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Timers {
    schema_version: u32,
    timers: Vec<TimerProfile>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Commands {
    schema_version: u32,
    commands: Vec<Command>,
    sequences: Vec<Sequence>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    schema_version: u32,
    rules: Vec<Rule>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LuaRecord {
    id: String,
    revision: u64,
    group: String,
    name: String,
    archived: bool,
    #[serde(default)]
    binding: Option<DeviceBinding>,
    source_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LuaIndex {
    schema_version: u32,
    scripts: Vec<LuaRecord>,
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}
fn exists_managed(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if linked(&m) => Err("workspace symlink is not supported".into()),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    if !exists_managed(path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("workspace file too large".into());
    }
    Ok(Some(bytes))
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    read_file(path, MAX_FILE)?
        .map(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .transpose()
}

fn json<T: Serialize>(val: &T) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(val).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FILE {
        return Err("workspace index too large".into());
    }
    Ok(bytes)
}

fn source_digest(code: &[u8]) -> String {
    format!("{:x}", Sha256::digest(code))
}

fn source_path(dir: &Path, digest: &str) -> Result<std::path::PathBuf, String> {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid source digest".into());
    }
    Ok(dir.join(format!("{digest}.lua")))
}

struct Workspace {
    dir: std::path::PathBuf,
}

impl Workspace {
    fn new(root: &Path) -> Result<Self, String> {
        let dir = root.join("scripts");
        for path in [
            &dir,
            &dir.join("timer"),
            &dir.join("commands"),
            &dir.join("rules"),
            &dir.join("lua"),
        ] {
            if exists_managed(path)? && !path.is_dir() {
                return Err("invalid workspace directory".into());
            }
        }
        Ok(Self { dir })
    }

    fn load(&self) -> Result<Library, String> {
        let mut lib = Library::default();
        if let Some(file) = read_json::<Timers>(&self.dir.join("timer/timer.json"))? {
            if file.schema_version != 1 {
                return Err("invalid timer schema version".into());
            }
            lib.timers = file.timers;
        }
        if let Some(file) = read_json::<Commands>(&self.dir.join("commands/library.json"))? {
            if file.schema_version != 1 {
                return Err("invalid commands schema version".into());
            }
            lib.commands = file.commands;
            lib.sequences = file.sequences;
        }
        if let Some(file) = read_json::<Rules>(&self.dir.join("rules/rules.json"))? {
            if file.schema_version != 1 {
                return Err("invalid rules schema version".into());
            }
            lib.rules = file.rules;
        }
        let lua = self.dir.join("lua");
        if let Some(file) = read_json::<LuaIndex>(&lua.join("index.json"))? {
            if file.schema_version != 1 || file.scripts.len() > 1024 {
                return Err("invalid Lua index version or size".into());
            }
            let mut budget = MAX_FILE;
            for row in file.scripts {
                let path = source_path(&lua, &row.source_sha256)?;
                let bytes =
                    read_file(&path, budget.min(256 * 1024))?.ok_or("missing Lua source")?;
                if source_digest(&bytes) != row.source_sha256 {
                    return Err("Lua source checksum mismatch".into());
                }
                budget -= bytes.len();
                lib.scripts.push(Script {
                    id: row.id,
                    revision: row.revision,
                    group: row.group,
                    name: row.name,
                    archived: row.archived,
                    binding: row.binding,
                    source: String::from_utf8(bytes).map_err(|e| e.to_string())?,
                });
            }
        }
        lib.validate()?;
        Ok(lib)
    }

    fn save(&self, lib: &Library) -> Result<(), String> {
        self.save_with(lib, write_atomic)
    }

    fn save_with(
        &self,
        lib: &Library,
        mut write: impl FnMut(&Path, &[u8], bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let previous = self.load()?;
        lib.validate()?;
        if lib
            .scripts
            .iter()
            .map(|script| script.source.len())
            .sum::<usize>()
            > MAX_FILE
        {
            return Err("workspace Lua source budget exceeded".into());
        }
        let timers = json(&Timers {
            schema_version: 1,
            timers: lib.timers.clone(),
        })?;
        let commands = json(&Commands {
            schema_version: 1,
            commands: lib.commands.clone(),
            sequences: lib.sequences.clone(),
        })?;
        let rules = json(&Rules {
            schema_version: 1,
            rules: lib.rules.clone(),
        })?;
        let mut files = std::collections::BTreeMap::new();
        let lua = self.dir.join("lua");
        let scripts = lib
            .scripts
            .iter()
            .map(|script| {
                let source_sha256 = source_digest(script.source.as_bytes());
                let path = source_path(&lua, &source_sha256)?;
                match read_file(&path, 256 * 1024)? {
                    Some(old) if old != script.source.as_bytes() => {
                        return Err("Lua source checksum mismatch".into());
                    }
                    None => {
                        let body = files.entry(path).or_insert(script.source.as_bytes());
                        if *body != script.source.as_bytes() {
                            return Err("Lua source checksum collision".into());
                        }
                    }
                    _ => {}
                }
                Ok(LuaRecord {
                    id: script.id.clone(),
                    revision: script.revision,
                    group: script.group.clone(),
                    name: script.name.clone(),
                    archived: script.archived,
                    binding: script.binding.clone(),
                    source_sha256,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let index = json(&LuaIndex {
            schema_version: 1,
            scripts,
        })?;
        let mut updates = Vec::new();
        for (path, bytes, changed) in [
            (
                self.dir.join("timer/timer.json"),
                timers,
                previous.timers != lib.timers,
            ),
            (
                self.dir.join("commands/library.json"),
                commands,
                previous.commands != lib.commands || previous.sequences != lib.sequences,
            ),
            (
                self.dir.join("rules/rules.json"),
                rules,
                previous.rules != lib.rules,
            ),
            (
                lua.join("index.json"),
                index,
                previous.scripts != lib.scripts,
            ),
        ] {
            let old = read_file(&path, MAX_FILE)?;
            if changed || old.is_none() {
                updates.push((path, bytes, old));
            }
        }
        for (path, body) in files {
            write(&path, body, false)?;
        }
        for (i, (path, bytes, old)) in updates.iter().enumerate() {
            if let Err(error) = write(path, bytes, old.is_some()) {
                let failures: Vec<_> = updates[..i]
                    .iter()
                    .rev()
                    .filter_map(|(path, _, previous)| {
                        match previous {
                            Some(bytes) => write_atomic(path, bytes, true),
                            None => fs::remove_file(path).map_err(|e| e.to_string()),
                        }
                        .err()
                        .map(|err| format!("{}: {err}", path.display()))
                    })
                    .collect();
                return Err(if failures.is_empty() {
                    error
                } else {
                    format!(
                        "{error}; workspace partially saved, rollback failed: {}",
                        failures.join("; ")
                    )
                });
            }
        }
        Ok(())
    }
}

impl Library {
    pub fn workspace_exists(root: &Path) -> Result<bool, String> {
        let workspace = Workspace::new(root)?;
        for path in [
            "timer/timer.json",
            "commands/library.json",
            "rules/rules.json",
            "lua/index.json",
        ] {
            if exists_managed(&workspace.dir.join(path))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Read only the selected storage root, optionally migrating old local config once.
    pub fn load_workspace(root: &Path, legacy: Option<&Path>) -> Result<Self, String> {
        let workspace = Workspace::new(root)?;
        let current = workspace.load()?;
        let Some(legacy) = legacy else {
            return Ok(current);
        };
        // Any existing workspace data, even an intentionally empty manifest, is authoritative.
        if exists_managed(&workspace.dir)?
            && fs::read_dir(&workspace.dir)
                .map_err(|e| e.to_string())?
                .next()
                .transpose()
                .map_err(|e| e.to_string())?
                .is_some()
        {
            return Ok(current);
        }
        let mut marker = legacy.as_os_str().to_owned();
        marker.push(".migrated");
        let marker = Path::new(&marker);
        if exists_managed(marker)? || !exists_managed(legacy)? {
            return Ok(current);
        }
        let lib = Self::load(legacy)?;
        workspace.save(&lib)?;
        write_atomic(marker, b"1\n", false)?;
        Ok(lib)
    }

    /// Persist declarative plans, not session IDs, live runs, or script authorizations.
    pub fn save_workspace(&self, root: &Path) -> Result<(), String> {
        Workspace::new(root)?.save(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Library {
        let binding = DeviceBinding {
            device: DeviceIdentity::Uart {
                port: "COM9".into(),
            },
            tx: BindingRoute::Default,
            rx: BindingRoute::Default,
        };
        let command = Command {
            id: "command".into(),
            body: "hello".into(),
            format: "text".into(),
            encoding: "utf-8".into(),
            eol: "none".into(),
            checksum: "none".into(),
            ..Default::default()
        };
        Library {
            timers: vec![TimerProfile {
                id: "timer".into(),
                command: command.clone(),
                interval_ms: 1000,
                binding: Some(binding.clone()),
                ..Default::default()
            }],
            commands: vec![command],
            scripts: vec![Script {
                id: "script".into(),
                source: "print('hello')".into(),
                binding: Some(binding),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn workspace_saves_mode_files_and_loads_actual_lua() {
        let dir = tempfile::tempdir().unwrap();
        let lib = sample();
        lib.save_workspace(dir.path()).unwrap();
        assert_eq!(Library::load_workspace(dir.path(), None).unwrap(), lib);
        for path in [
            "timer/timer.json",
            "commands/library.json",
            "rules/rules.json",
            "lua/index.json",
        ] {
            assert!(dir.path().join("scripts").join(path).is_file());
        }
        let lua = dir.path().join("scripts/lua");
        let source = source_path(&lua, &source_digest(lib.scripts[0].source.as_bytes())).unwrap();
        assert_eq!(fs::read_to_string(&source).unwrap(), lib.scripts[0].source);
        fs::write(&source, "corrupt").unwrap();
        assert!(Library::load_workspace(dir.path(), None).is_err());
        assert!(lib.save_workspace(dir.path()).is_err());
        assert_eq!(fs::read_to_string(&source).unwrap(), "corrupt");
    }

    #[test]
    fn identical_sources_share_one_blob_on_first_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = sample();
        let mut same = lib.scripts[0].clone();
        same.revision += 1;
        lib.scripts.push(same.clone());
        same.id = "other-script".into();
        lib.scripts.push(same);
        lib.save_workspace(dir.path()).unwrap();
        let blob_count = fs::read_dir(dir.path().join("scripts/lua"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().and_then(|ext| ext.to_str()) == Some("lua"))
            .count();
        assert_eq!(blob_count, 1);
        assert_eq!(Library::load_workspace(dir.path(), None).unwrap(), lib);
    }

    #[test]
    fn timer_update_skips_other_modes_and_rolls_back_if_second_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).unwrap();
        let original = sample();
        workspace.save(&original).unwrap();
        let mut updated = original.clone();
        updated.timers[0].interval_ms += 100;
        workspace
            .save_with(&updated, |path, bytes, replace| {
                assert!(path.ends_with("timer/timer.json"));
                write_atomic(path, bytes, replace)
            })
            .unwrap();
        let before = fs::read(workspace.dir.join("timer/timer.json")).unwrap();
        let mut second = updated.clone();
        second.timers[0].interval_ms += 100;
        second.commands[0].name = "renamed".into();
        assert!(
            workspace
                .save_with(&second, |path, bytes, replace| {
                    if path.ends_with("commands/library.json") {
                        return Err("injected write fault".into());
                    }
                    write_atomic(path, bytes, replace)
                })
                .is_err()
        );
        assert_eq!(
            fs::read(workspace.dir.join("timer/timer.json")).unwrap(),
            before
        );
        assert_eq!(workspace.load().unwrap(), updated);
    }

    #[test]
    fn migration_is_nondestructive_and_cannot_leak_to_a_second_root() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("config/library.json");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let c = dir.path().join("c");
        let sample = sample();
        sample.save(&legacy).unwrap();
        Library::default().save_workspace(&b).unwrap();
        assert_eq!(
            Library::load_workspace(&b, Some(&legacy)).unwrap(),
            Library::default()
        );
        assert_eq!(Library::load_workspace(&a, Some(&legacy)).unwrap(), sample);
        assert_eq!(Library::load(&legacy).unwrap(), sample);
        assert_eq!(
            Library::load_workspace(&c, Some(&legacy)).unwrap(),
            Library::default()
        );
        assert!(!c.exists());
    }
}
