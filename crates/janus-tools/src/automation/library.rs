use super::{Matcher, Step, compile_bytes, compile_sequence};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::Write, path::Path};
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Command {
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub body: String,
    pub format: String,
    pub encoding: String,
    pub eol: String,
    pub checksum: String,
    pub note: String,
    pub shortcut: String,
}
impl Command {
    pub fn compile(&self) -> Result<Vec<u8>, String> {
        compile_bytes(
            &self.body,
            &self.format,
            &self.encoding,
            &self.eol,
            &self.checksum,
        )
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sequence {
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub steps: Vec<Step>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub enabled: bool,
    pub mode: String,
    pub pattern: String,
    pub reply: Vec<u8>,
    pub delay_ms: u64,
    pub cooldown_ms: u64,
    pub max_hits: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Script {
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub source: String,
    pub archived: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub schema_version: u32,
    pub commands: Vec<Command>,
    pub sequences: Vec<Sequence>,
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub scripts: Vec<Script>,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            schema_version: 1,
            commands: vec![],
            sequences: vec![],
            rules: vec![],
            scripts: vec![],
        }
    }
}
const MAX_FILE: usize = 8 * 1024 * 1024;
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if fs::read(temp.path()).map_err(|e| e.to_string())? != bytes {
        return Err("write verification failed".into());
    }
    temp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}
impl Library {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1
            || self.rules.len() > 128
            || self.commands.len() > 4096
            || self.sequences.len() > 256
            || self.scripts.len() > 1024
        {
            return Err("invalid library version or size".into());
        }
        let mut ids = HashSet::new();
        for (id, rev) in self
            .commands
            .iter()
            .map(|c| (&c.id, 0))
            .chain(self.sequences.iter().map(|s| (&s.id, 0)))
            .chain(self.rules.iter().map(|r| (&r.id, 0)))
            .chain(self.scripts.iter().map(|s| (&s.id, s.revision)))
        {
            if id.trim().is_empty()
                || id.len() > 128
                || id.contains(['/', '\\', ':'])
                || id == "."
                || id == ".."
                || !ids.insert((id, rev))
            {
                return Err("duplicate or invalid ID".into());
            }
        }
        for c in &self.commands {
            c.compile()?;
        }
        for s in &self.sequences {
            compile_sequence(&s.steps)?;
        }
        for r in &self.rules {
            Matcher::new(&r.mode, &r.pattern)?;
            if r.reply.is_empty()
                || r.reply.len() > super::MAX_BYTES
                || r.delay_ms > 600000
                || r.cooldown_ms > 600000
            {
                return Err("invalid reply".into());
            }
        }
        for s in &self.scripts {
            if s.source.len() > 256 * 1024 || s.source.contains('\0') {
                return Err("invalid script".into());
            }
        }
        Ok(())
    }
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_FILE {
            return Err("library too large".into());
        }
        let lib: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        lib.validate()?;
        Ok(lib)
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        let mut bytes = Vec::new();
        match fs::File::open(path) {
            Ok(file) => {
                file.take(MAX_FILE as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                Self::from_bytes(&bytes)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FILE {
            return Err("library too large".into());
        }
        if path.try_exists().map_err(|e| e.to_string())? {
            let prev = Self::load(path)?;
            let mut backup = path.as_os_str().to_owned();
            backup.push(".bak");
            write_atomic(
                Path::new(&backup),
                &serde_json::to_vec(&prev).map_err(|e| e.to_string())?,
            )?;
        }
        write_atomic(path, &bytes)
    }
}
