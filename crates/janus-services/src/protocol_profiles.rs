//! Explicit, inert protocol drafts. Never serialize a live binding, command or sample.
use crate::{
    Error, ProtocolConfig,
    line_rules::{LineField, LineKind, LineRule, LineSource},
};
use janus_protocols::session::SessionRegistry;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

const MAX_BYTES: usize = 256 * 1024;
const MAX_PROFILES: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Profiles {
    schema_version: u16,
    profiles: Vec<Draft>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    name: String,
    route: String,
    id: String,
    version: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<Rule>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
enum Rule {
    WaveRegex {
        pattern: String,
    },
    WaveBinary {
        layout: String,
        sync: String,
    },
    Delimited {
        delimiter: String,
        fields: Vec<Field>,
    },
    Regex {
        pattern: String,
        fields: Vec<Field>,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "LineSource", rename_all = "camelCase")]
enum Source {
    Column(usize),
    Group(usize),
    Name(String),
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "LineKind", rename_all = "camelCase")]
enum Kind {
    Text,
    Number,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    #[serde(with = "Source")]
    source: LineSource,
    alias: String,
    #[serde(with = "Kind")]
    kind: LineKind,
}
fn encode(fields: &[LineField]) -> Vec<Field> {
    fields
        .iter()
        .map(|f| Field {
            source: f.source.clone(),
            alias: f.alias.clone(),
            kind: f.kind,
        })
        .collect()
}
fn decode(fields: &[Field]) -> Vec<LineField> {
    fields
        .iter()
        .map(|f| LineField {
            source: f.source.clone(),
            alias: f.alias.clone(),
            kind: f.kind,
        })
        .collect()
}
impl Draft {
    fn config(&self) -> ProtocolConfig {
        let line = self.line.as_ref().map(|rule| match rule {
            Rule::WaveRegex { pattern } => LineRule::WaveRegex {
                pattern: pattern.clone(),
            },
            Rule::WaveBinary { layout, sync } => LineRule::WaveBinary {
                layout: layout.clone(),
                sync: sync.clone(),
            },
            Rule::Delimited { delimiter, fields } => LineRule::Delimited {
                delimiter: delimiter.clone(),
                fields: decode(fields),
            },
            Rule::Regex { pattern, fields } => LineRule::Regex {
                pattern: pattern.clone(),
                fields: decode(fields),
            },
        });
        ProtocolConfig {
            id: self.id.clone(),
            version: self.version,
            line,
        }
    }
}
fn invalid() -> Error {
    Error::InvalidConfiguration("invalid protocol profile or schema".into())
}
fn io_err(e: io::Error) -> Error {
    Error::Operation(e.to_string())
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s == s.trim()
        && s.chars().any(char::is_alphanumeric)
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
}
fn validate(data: &Profiles) -> Result<(), Error> {
    if data.schema_version != 1 || data.profiles.len() > MAX_PROFILES {
        return Err(invalid());
    }
    let mut names = HashSet::new();
    for draft in &data.profiles {
        let (kind, alias) = draft
            .route
            .split_once('/')
            .map_or((draft.route.as_str(), None), |(k, a)| (k, Some(a)));
        if !label(&draft.name)
            || !names.insert(&draft.name)
            || !matches!(kind, "uart" | "serial" | "ble" | "tcp")
            || alias.is_some_and(|v| !label(v))
        {
            return Err(invalid());
        }
        let cfg = draft.config();
        SessionRegistry::open_config(&cfg.id, cfg.version, cfg.line).map_err(|_| invalid())?;
    }
    Ok(())
}
fn read(path: &Path) -> Result<Profiles, Error> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Profiles {
                schema_version: 1,
                profiles: vec![],
            });
        }
        Err(e) => return Err(io_err(e)),
    };
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(io_err)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_err)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    let data = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    validate(&data)?;
    Ok(data)
}
pub fn list_protocol_profiles(path: &Path) -> Result<Vec<(String, String)>, Error> {
    Ok(read(path)?
        .profiles
        .into_iter()
        .map(|p| (p.name, p.route))
        .collect())
}
/// Returns a draft only; the caller must explicitly re-select and apply a live binding.
pub fn load_protocol_profile(path: &Path, name: &str) -> Result<(String, ProtocolConfig), Error> {
    let p = read(path)?
        .profiles
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| Error::InvalidConfiguration("protocol profile not found".into()))?;
    let config = p.config();
    Ok((p.route, config))
}

/// Save one validated named draft without discarding other profiles. Logical route
/// is uart, serial, ble or tcp with an optional slash and user-defined label.
pub fn save_protocol_profile(
    path: &Path,
    name: &str,
    route: &str,
    config: &ProtocolConfig,
) -> Result<(), Error> {
    if !label(name) || route.len() > 72 {
        return Err(invalid());
    }
    let line = config.line.as_ref().map(|r| match r {
        LineRule::WaveRegex { pattern } => Rule::WaveRegex {
            pattern: pattern.clone(),
        },
        LineRule::WaveBinary { layout, sync } => Rule::WaveBinary {
            layout: layout.clone(),
            sync: sync.clone(),
        },
        LineRule::Delimited { delimiter, fields } => Rule::Delimited {
            delimiter: delimiter.clone(),
            fields: encode(fields),
        },
        LineRule::Regex { pattern, fields } => Rule::Regex {
            pattern: pattern.clone(),
            fields: encode(fields),
        },
    });
    let draft = Draft {
        name: name.into(),
        route: route.into(),
        id: config.id.clone(),
        version: config.version,
        line,
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(io_err)?
    }
    // A sibling created exclusively serializes read/modify/write across app windows.
    let mut temp = path.as_os_str().to_owned();
    temp.push(".janus-writing");
    let mut file = File::create_new(&temp).map_err(io_err)?;
    let result = (|| {
        let mut data = read(path)?;
        data.profiles.retain(|p| p.name != name);
        data.profiles.push(draft);
        validate(&data)?;
        let bytes = serde_json::to_vec_pretty(&data).map_err(|_| invalid())?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(io_err)?;
        drop(file);
        fs::rename(&temp, path).map_err(io_err)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scratch(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "janus-protocol-{label}-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn gh() -> ProtocolConfig {
        ProtocolConfig {
            id: "gh-uprotocol".into(),
            version: 1,
            line: None,
        }
    }
    #[test]
    fn named_drafts_round_trip_and_replace_without_live_state() {
        let path = scratch("replace");
        assert!(list_protocol_profiles(&path).unwrap().is_empty());
        assert!(!path.exists());
        let config = ProtocolConfig {
            id: "line-regex".into(),
            version: 1,
            line: Some(LineRule::Regex {
                pattern: "^T=(?<t>[0-9]+)$".into(),
                fields: vec![LineField {
                    source: LineSource::Name("t".into()),
                    alias: "temp".into(),
                    kind: LineKind::Number,
                }],
            }),
        };
        save_protocol_profile(&path, "temp", "uart/meter", &config).unwrap();
        save_protocol_profile(&path, "g", "ble", &gh()).unwrap();
        let (route, loaded) = load_protocol_profile(&path, "temp").unwrap();
        assert_eq!(route, "uart/meter");
        assert_eq!(loaded.line, config.line);
        assert_eq!(
            crate::preview_protocol(loaded, b"T=23\n").unwrap().records[0].fields,
            [("temp".into(), 23.)]
        );
        let comma = ProtocolConfig {
            id: "line-delimited".into(),
            version: 1,
            line: Some(LineRule::comma(vec![LineField {
                source: LineSource::Column(2),
                alias: "label".into(),
                kind: LineKind::Text,
            }])),
        };
        save_protocol_profile(&path, "temp", "tcp", &comma).unwrap();
        assert_eq!(
            load_protocol_profile(&path, "temp").unwrap().1.line,
            comma.line
        );
        assert_eq!(
            load_protocol_profile(&path, "g").unwrap().1.id,
            "gh-uprotocol"
        );
        assert_eq!(list_protocol_profiles(&path).unwrap().len(), 2);
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("\"schemaVersion\": 1"));
        for forbidden in [
            "session",
            "epoch",
            "payload",
            "command",
            "password",
            "T=23",
            "history",
            "generation",
        ] {
            assert!(!content.contains(forbidden))
        }
        assert!(save_protocol_profile(&path, "a", "tcp://user:pw@host", &gh()).is_err());
        assert!(
            save_protocol_profile(&path, "a", "ble", &ProtocolConfig { version: 3, ..gh() })
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn delimited_profiles_preserve_empty_and_explicit_mappings() {
        let path = scratch("delimited-aliases");
        let cases = [
            (
                "unnamed",
                vec![],
                vec![("ch0".into(), 1.0), ("ch2".into(), 3.0)],
            ),
            (
                "renamed",
                vec![LineField {
                    source: LineSource::Column(2),
                    alias: "temperature".into(),
                    kind: LineKind::Number,
                }],
                vec![("temperature".into(), 3.0), ("ch0".into(), 1.0)],
            ),
        ];
        for (name, fields, expected) in cases {
            let config = ProtocolConfig {
                id: "line-delimited".into(),
                version: 1,
                line: Some(LineRule::comma(fields)),
            };
            save_protocol_profile(&path, name, "serial/rx", &config).unwrap();
            let (_, loaded) = load_protocol_profile(&path, name).unwrap();
            assert_eq!(loaded.line, config.line);
            assert_eq!(
                crate::preview_protocol(loaded, b"1,,3\n").unwrap().records[0].fields,
                expected
            );
        }
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("\"schemaVersion\": 1"));
        assert!(content.contains("\"fields\": []"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn corrupt_unknown_duplicate_or_busy_files_are_not_overwritten() {
        let path = scratch("invalid");
        let draft = r#"{"name":"x","route":"ble","id":"gh-uprotocol","version":1}"#;
        for bad in [
            "{".into(),
            r#"{"schemaVersion":2,"profiles":[]}"#.into(),
            r#"{"schemaVersion":1,"profiles":[],"autoSend":true}"#.into(),
            format!(r#"{{"schemaVersion":1,"profiles":[{draft},{draft}]}}"#),
            " ".repeat(MAX_BYTES + 1),
        ] {
            fs::write(&path, &bad).unwrap();
            assert!(list_protocol_profiles(&path).is_err());
            assert!(save_protocol_profile(&path, "g", "ble", &gh()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
        fs::remove_file(&path).unwrap();
        let mut lock = path.as_os_str().to_owned();
        lock.push(".janus-writing");
        File::create_new(&lock).unwrap().write_all(b"busy").unwrap();
        assert!(save_protocol_profile(&path, "g", "ble", &gh()).is_err());
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        assert!(!path.exists());
        fs::remove_file(lock).unwrap();
    }
}
