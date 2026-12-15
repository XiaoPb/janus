mod workspace;
use super::{Matcher, Step, compile_bytes, compile_sequence};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::Write, path::Path};
pub use workspace::{WorkspaceFile, WorkspaceMode};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DeviceBinding {
    pub device: DeviceIdentity,
    pub tx: BindingRoute,
    pub rx: BindingRoute,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceIdentity {
    Uart {
        port: String,
    },
    Ble {
        peer: String,
    },
    Tcp {
        endpoint: String,
    },
    Mqtt {
        endpoint: String,
        client_id: String,
        tls: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BindingRoute {
    Default,
    Gatt {
        service: String,
        characteristic: String,
    },
    Topic {
        name: String,
    },
}

impl DeviceBinding {
    fn validate(&self) -> Result<(), String> {
        let nonempty =
            |value: &str| !value.trim().is_empty() && value.len() <= 1024 && !value.contains('\0');
        let valid = match (&self.device, &self.tx, &self.rx) {
            (
                DeviceIdentity::Tcp { endpoint: value } | DeviceIdentity::Uart { port: value },
                BindingRoute::Default,
                BindingRoute::Default,
            ) => nonempty(value),
            (
                DeviceIdentity::Ble { peer },
                BindingRoute::Gatt {
                    service: tx_s,
                    characteristic: tx_c,
                },
                BindingRoute::Gatt {
                    service: rx_s,
                    characteristic: rx_c,
                },
            ) => {
                nonempty(peer)
                    && [tx_s, tx_c, rx_s, rx_c]
                        .iter()
                        .all(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            }
            (
                DeviceIdentity::Mqtt {
                    endpoint,
                    client_id,
                    ..
                },
                BindingRoute::Topic { name: tx },
                BindingRoute::Topic { name: rx },
            ) => {
                nonempty(endpoint)
                    && nonempty(client_id)
                    && [tx, rx]
                        .iter()
                        .all(|t| !t.is_empty() && t.len() <= 65535 && !t.contains(['#', '+', '\0']))
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err("invalid device binding".into())
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Command {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DeviceBinding>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DeviceBinding>,
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub steps: Vec<Step>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DeviceBinding>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DeviceBinding>,
    pub id: String,
    pub revision: u64,
    pub group: String,
    pub name: String,
    pub source: String,
    pub archived: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TimerProfile {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub command: Command,
    pub interval_ms: u64,
    pub count: u64,
    pub immediate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DeviceBinding>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub schema_version: u32,
    #[serde(default)]
    pub timers: Vec<TimerProfile>,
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
            timers: vec![],
            commands: vec![],
            sequences: vec![],
            rules: vec![],
            scripts: vec![],
        }
    }
}
const MAX_FILE: usize = 8 * 1024 * 1024;
fn write_atomic(path: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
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
    if replace {
        temp.persist(path).map_err(|e| e.error.to_string())?;
    } else {
        temp.persist_noclobber(path)
            .map_err(|e| e.error.to_string())?;
    }
    Ok(())
}
impl Library {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1
            || self.timers.len() > 256
            || self.rules.len() > 128
            || self.commands.len() > 4096
            || self.sequences.len() > 256
            || self.scripts.len() > 1024
        {
            return Err("invalid library version or size".into());
        }
        for binding in self
            .commands
            .iter()
            .filter_map(|x| x.binding.as_ref())
            .chain(self.sequences.iter().filter_map(|x| x.binding.as_ref()))
            .chain(self.rules.iter().filter_map(|x| x.binding.as_ref()))
            .chain(self.scripts.iter().filter_map(|x| x.binding.as_ref()))
            .chain(self.timers.iter().filter_map(|x| x.binding.as_ref()))
        {
            binding.validate()?;
        }
        let mut ids = HashSet::new();
        for (id, rev) in self
            .commands
            .iter()
            .map(|c| (&c.id, 0))
            .chain(self.sequences.iter().map(|s| (&s.id, 0)))
            .chain(self.rules.iter().map(|r| (&r.id, 0)))
            .chain(self.scripts.iter().map(|s| (&s.id, s.revision)))
            .chain(self.timers.iter().map(|t| (&t.id, 0)))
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
        for t in &self.timers {
            if !(100..=60_000).contains(&t.interval_ms) || t.command.binding.is_some() {
                return Err("invalid timer".into());
            }
            t.command.compile()?;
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
    /// Atomically initialize a new library without replacing any existing file.
    pub fn save_new(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FILE {
            return Err("library too large".into());
        }
        write_atomic(path, &bytes, false)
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
                true,
            )?;
        }
        write_atomic(path, &bytes, true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn factory_initialization_does_not_clobber_a_racing_library() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("library.json");
        let mut other = Library::default();
        other.commands.push(Command {
            id: "user".into(),
            name: "My command".into(),
            body: "AT".into(),
            ..Default::default()
        });
        other.save_new(&path).unwrap();
        assert!(Library::default().save_new(&path).is_err());
        assert_eq!(Library::load(&path).unwrap(), other);
        assert!(!folder.path().join("library.json.bak").exists());
    }

    use super::*;

    #[test]
    fn legacy_command_is_unbound_and_local_binding_survives_save() {
        let mut lib = Library::from_bytes(br#"{"schema_version":1,"commands":[{"id":"a","format":"text","body":"ping","encoding":"utf-8","eol":"none","checksum":"none"}],"sequences":[],"rules":[]}"#).unwrap();
        assert!(lib.commands[0].binding.is_none());
        lib.commands[0].binding = Some(DeviceBinding {
            device: DeviceIdentity::Uart {
                port: "COM9".into(),
            },
            tx: BindingRoute::Default,
            rx: BindingRoute::Default,
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.json");
        lib.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), lib);
        lib.commands[0].binding.as_mut().unwrap().rx = BindingRoute::Topic {
            name: "other".into(),
        };
        assert!(lib.save(&path).is_err());
    }
}
