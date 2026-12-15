use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceMode {
    Timer,
    Commands,
    Rules,
    Lua,
}
impl WorkspaceMode {
    fn folder(self) -> &'static str {
        match self {
            Self::Timer => "timer",
            Self::Commands => "commands",
            Self::Rules => "rules",
            Self::Lua => "lua",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceFile {
    pub name: String,
    file_name: String,
    dir: std::path::PathBuf,
    sha256: String,
}

const MAX_ENTRIES: usize = 1024;
const MAX_CATALOG_BYTES: usize = 64 * 1024 * 1024;

fn selectable(mode: WorkspaceMode, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name.starts_with('.')
        || name.starts_with("~$")
        || name.ends_with(".bak.json")
        || name.ends_with(".tmp.json")
        || name.ends_with(".bak.lua")
        || name.ends_with(".tmp.lua")
    {
        return false;
    }
    if mode == WorkspaceMode::Lua {
        if name == "index.json" {
            return false;
        }
        if let Some(stem) = name.strip_suffix(".lua") {
            return !(stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
    name.ends_with(".json")
}

fn scoped_file(path: &Path, dir: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if linked(&meta) || !meta.is_file() {
        return Err("workspace selection is not a regular file".into());
    }
    if path.canonicalize().map_err(|e| e.to_string())?.parent() != Some(dir) {
        return Err("workspace selection is outside its folder".into());
    }
    read_file(path, limit)?.ok_or("workspace selection no longer exists".into())
}

fn project(mode: WorkspaceMode, mut lib: Library) -> Library {
    if mode != WorkspaceMode::Timer {
        lib.timers.clear();
    }
    if mode != WorkspaceMode::Commands {
        lib.commands.clear();
        lib.sequences.clear();
    }
    if mode != WorkspaceMode::Rules {
        lib.rules.clear();
    }
    if mode != WorkspaceMode::Lua {
        lib.scripts.clear();
    }
    lib
}

fn parse(mode: WorkspaceMode, name: &str, bytes: &[u8]) -> Result<Library, String> {
    let mut result = Library::default();
    if mode == WorkspaceMode::Lua && name.to_ascii_lowercase().ends_with(".lua") {
        let source = std::str::from_utf8(bytes)
            .map_err(|e| e.to_string())?
            .to_owned();
        let short_hash = source_digest(name.as_bytes());
        result.scripts.push(Script {
            id: format!("local-{}", &short_hash[..24]),
            revision: 1,
            name: Path::new(name)
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or(name)
                .to_owned(),
            source,
            ..Default::default()
        });
    } else if let Ok(exchange) = Library::from_bytes(bytes) {
        result = project(mode, exchange);
        if result == Library::default() {
            return Err("no records for this mode".into());
        }
    } else {
        macro_rules! bucket {
            ($schema:ty, $($field:ident),+) => {{
                let file: $schema = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
                result.schema_version = file.schema_version;
                $(result.$field = file.$field;)+
            }};
        }
        match mode {
            WorkspaceMode::Timer => bucket!(Timers, timers),
            WorkspaceMode::Commands => bucket!(Commands, commands, sequences),
            WorkspaceMode::Rules => bucket!(Rules, rules),
            WorkspaceMode::Lua => return Err("not a Lua source or exchange file".into()),
        }
    }
    result.validate()?;
    Ok(result)
}

impl Library {
    /// Files are restricted to the selected mode folder. No write or execution occurs.
    pub fn catalog_workspace(
        root: &Path,
        mode: WorkspaceMode,
    ) -> Result<Vec<WorkspaceFile>, String> {
        let workspace = Workspace::new(root)?;
        let folder = workspace.dir.join(mode.folder());
        if !exists_managed(&folder)? {
            return Ok(Vec::new());
        }
        let dir = folder.canonicalize().map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        let mut remaining = MAX_CATALOG_BYTES;
        for (index, entry) in fs::read_dir(&dir).map_err(|e| e.to_string())?.enumerate() {
            if index == MAX_ENTRIES {
                return Err("workspace directory has too many entries".into());
            }
            let entry = entry.map_err(|e| e.to_string())?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !selectable(mode, &name) {
                continue;
            }
            let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            if !meta.is_file() || linked(&meta) {
                continue;
            }
            let limit = limit_for(&name);
            if meta.len() > limit as u64 {
                continue;
            }
            if meta.len() > remaining as u64 {
                return Err("workspace catalog byte budget exceeded".into());
            }
            let data = scoped_file(&entry.path(), &dir, limit.min(remaining))?;
            remaining -= data.len();
            if parse(mode, &name, &data).is_ok() {
                files.push(WorkspaceFile {
                    name: name.clone(),
                    file_name: name,
                    dir: dir.clone(),
                    sha256: source_digest(&data),
                });
            }
        }
        files.sort_by(|a, b| {
            a.file_name
                .to_ascii_lowercase()
                .cmp(&b.file_name.to_ascii_lowercase())
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        Ok(files)
    }

    /// Identify a user-picked path inside the current mode directory without importing it.
    pub fn workspace_file_from_path(
        root: &Path,
        mode: WorkspaceMode,
        path: &Path,
    ) -> Result<Option<WorkspaceFile>, String> {
        let workspace = Workspace::new(root)?;
        let folder = workspace.dir.join(mode.folder());
        if !exists_managed(&folder)? {
            return Ok(None);
        }
        let dir = folder.canonicalize().map_err(|e| e.to_string())?;
        let parent = path
            .parent()
            .ok_or("missing parent directory")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if parent != dir {
            return Ok(None);
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| selectable(mode, n))
            .ok_or("file is not available in the mode catalog")?;
        let bytes = scoped_file(&dir.join(name), &dir, limit_for(name))?;
        parse(mode, name, &bytes)?;
        Ok(Some(WorkspaceFile {
            name: name.into(),
            file_name: name.into(),
            dir,
            sha256: source_digest(&bytes),
        }))
    }

    /// Read exactly the unchanged file selected from this root and mode.
    pub fn load_workspace_file(
        root: &Path,
        mode: WorkspaceMode,
        file: &WorkspaceFile,
    ) -> Result<Self, String> {
        let workspace = Workspace::new(root)?;
        let dir = workspace
            .dir
            .join(mode.folder())
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if file.dir != dir || !selectable(mode, &file.file_name) {
            return Err("workspace selection belongs to a different directory".into());
        }
        let path = dir.join(&file.file_name);
        let bytes = scoped_file(&path, &dir, limit_for(&file.file_name))?;
        if source_digest(&bytes) != file.sha256 {
            return Err("workspace file changed; refresh the list".into());
        }
        parse(mode, &file.file_name, &bytes)
    }
}

fn limit_for(name: &str) -> usize {
    if name.to_ascii_lowercase().ends_with(".lua") {
        256 * 1024
    } else {
        MAX_FILE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> Command {
        Command {
            id: "command".into(),
            body: "hello".into(),
            format: "text".into(),
            encoding: "utf-8".into(),
            eol: "none".into(),
            checksum: "none".into(),
            ..Default::default()
        }
    }

    #[test]
    fn mixed_suffixes_mode_filter_and_changed_selection() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("scripts/commands");
        fs::create_dir_all(&dir).unwrap();
        let binding = DeviceBinding {
            device: DeviceIdentity::Uart {
                port: "COM9".into(),
            },
            tx: BindingRoute::Default,
            rx: BindingRoute::Default,
        };
        let lib = Library {
            commands: vec![Command {
                binding: Some(binding),
                ..command()
            }],
            ..Default::default()
        };
        let good = dir.join("custom.JSON");
        lib.save(&good).unwrap();
        fs::copy(&good, dir.join("recovery.tmp.json")).unwrap();
        fs::copy(&good, dir.join("no.txt")).unwrap();
        fs::write(
            dir.join("wrong.json"),
            br#"{"schema_version":1,"rules":[]}"#,
        )
        .unwrap();
        fs::write(dir.join("malformed.json"), b"not json").unwrap();
        let mode = WorkspaceMode::Commands;
        let mut catalog = Library::catalog_workspace(root, mode).unwrap();
        assert_eq!(catalog.len(), 1);
        let file = catalog.pop().unwrap();
        assert_eq!(file.name, "custom.JSON");
        assert_eq!(
            Library::load_workspace_file(root, mode, &file).unwrap(),
            lib
        );
        assert_eq!(
            Library::workspace_file_from_path(root, mode, &good).unwrap(),
            Some(file.clone())
        );
        assert!(Library::load_workspace_file(root, WorkspaceMode::Rules, &file).is_err());
        fs::write(
            &good,
            json(&Commands {
                schema_version: 1,
                commands: vec![command()],
                sequences: vec![],
            })
            .unwrap(),
        )
        .unwrap();
        assert!(Library::load_workspace_file(root, mode, &file).is_err());
    }

    #[test]
    fn lua_ignores_internal_index_and_managed_blob_and_rejects_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("scripts/lua");
        let lib = Library {
            scripts: vec![Script {
                id: "managed".into(),
                source: "return 0".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        lib.save_workspace(root).unwrap();
        fs::write(dir.join("local.LUA"), b"return 0").unwrap();
        let mode = WorkspaceMode::Lua;
        let mut catalog = Library::catalog_workspace(root, mode).unwrap();
        assert_eq!(catalog.len(), 1);
        let mut file = catalog.pop().unwrap();
        assert_eq!(
            Library::load_workspace_file(root, mode, &file)
                .unwrap()
                .scripts[0]
                .source,
            "return 0"
        );
        fs::write(dir.parent().unwrap().join("outside.lua"), b"return 0").unwrap();
        file.file_name = "../outside.lua".into();
        assert!(Library::load_workspace_file(root, mode, &file).is_err());
    }
}
