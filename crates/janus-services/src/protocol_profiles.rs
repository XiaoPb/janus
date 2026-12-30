//! Explicit, inert protocol drafts. Never serialize a live binding, command or sample.
use crate::{
    Error, ProtocolConfig,
    line_rules::{
        DelimitedFormat, LineField, LineKind, LineRule, LineSource, NamedField, PayloadSelector,
        TextPayloadBase,
    },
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
    NativeFrame {
        framing: String,
        mapping: String,
    },
    Delimited {
        delimiter: String,
        fields: Vec<Field>,
    },
    Regex {
        pattern: String,
        fields: Vec<Field>,
    },
    LogDelimited {
        #[serde(with = "StoredSelector")]
        selector: PayloadSelector,
        format: StoredFormat,
    },
    TextPayload {
        #[serde(with = "StoredSelector")]
        selector: PayloadSelector,
        #[serde(with = "StoredBase")]
        base: TextPayloadBase,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "PayloadSelector", rename_all = "camelCase")]
enum StoredSelector {
    Whole,
    AfterLiteral(String),
    RegexCapture(String),
}

#[derive(Serialize, Deserialize)]
#[serde(
    remote = "TextPayloadBase",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum StoredBase {
    Plain,
    WaveText,
    Json { pointer: String, channel: String },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode", deny_unknown_fields)]
enum StoredFormat {
    Columns {
        delimiter: String,
        fields: Vec<Field>,
    },
    Named {
        fields: Vec<StoredNamedField>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredNamedField {
    key: String,
    alias: String,
    count: usize,
    #[serde(with = "Kind")]
    kind: LineKind,
}

impl StoredFormat {
    fn from_rule(format: &DelimitedFormat) -> Self {
        match format {
            DelimitedFormat::Columns { delimiter, fields } => Self::Columns {
                delimiter: delimiter.clone(),
                fields: encode(fields),
            },
            DelimitedFormat::Named { fields } => Self::Named {
                fields: fields
                    .iter()
                    .map(|f| StoredNamedField {
                        key: f.key.clone(),
                        alias: f.alias.clone(),
                        count: f.count,
                        kind: f.kind,
                    })
                    .collect(),
            },
        }
    }

    fn to_rule(&self) -> DelimitedFormat {
        match self {
            Self::Columns { delimiter, fields } => DelimitedFormat::Columns {
                delimiter: delimiter.clone(),
                fields: decode(fields),
            },
            Self::Named { fields } => DelimitedFormat::Named {
                fields: fields
                    .iter()
                    .map(|f| NamedField {
                        key: f.key.clone(),
                        alias: f.alias.clone(),
                        count: f.count,
                        kind: f.kind,
                    })
                    .collect(),
            },
        }
    }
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
            Rule::NativeFrame { framing, mapping } => LineRule::NativeFrame {
                framing: framing.clone(),
                mapping: mapping.clone(),
            },
            Rule::Delimited { delimiter, fields } => LineRule::Delimited {
                delimiter: delimiter.clone(),
                fields: decode(fields),
            },
            Rule::Regex { pattern, fields } => LineRule::Regex {
                pattern: pattern.clone(),
                fields: decode(fields),
            },
            Rule::LogDelimited { selector, format } => LineRule::LogDelimited {
                selector: selector.clone(),
                format: format.to_rule(),
            },
            Rule::TextPayload { selector, base } => LineRule::TextPayload {
                selector: selector.clone(),
                base: base.clone(),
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
    if !matches!(data.schema_version, 1 | 2 | 3) || data.profiles.len() > MAX_PROFILES {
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
            || !matches!(kind, "uart" | "serial" | "ble" | "tcp" | "udp")
            || (kind == "udp" && !crate::MessageProtocol::supports(&draft.id))
            || alias.is_some_and(|v| !label(v))
        {
            return Err(invalid());
        }
        if matches!(draft.line, Some(Rule::NativeFrame { .. })) && data.schema_version < 3 {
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
    load_profile(read(path)?, name)
}

/// Read the new catalog when present; do not mask a corrupt new catalog.
/// Rollback to an older application can still use the untouched v1 file.
pub fn load_protocol_profile_with_legacy(
    path: &Path,
    legacy: &Path,
    name: &str,
) -> Result<(String, ProtocolConfig), Error> {
    load_profile(read_preferred(path, Some(legacy))?, name)
}

fn read_preferred(path: &Path, legacy: Option<&Path>) -> Result<Profiles, Error> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && legacy.is_some() => {
            read(legacy.expect("legacy path checked"))
        }
        _ => read(path),
    }
}

fn load_profile(data: Profiles, name: &str) -> Result<(String, ProtocolConfig), Error> {
    let p = data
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
    save_profile(path, None, name, route, config)
}

/// First save copies the validated legacy catalog into the new transaction.
/// Neither opening the list nor saving to the new file changes the old file.
pub fn save_protocol_profile_with_legacy(
    path: &Path,
    legacy: &Path,
    name: &str,
    route: &str,
    config: &ProtocolConfig,
) -> Result<(), Error> {
    if path == legacy {
        return Err(invalid());
    }
    save_profile(path, Some(legacy), name, route, config)
}

fn save_profile(
    path: &Path,
    legacy: Option<&Path>,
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
        LineRule::NativeFrame { framing, mapping } => Rule::NativeFrame {
            framing: framing.clone(),
            mapping: mapping.clone(),
        },
        LineRule::Delimited { delimiter, fields } => Rule::Delimited {
            delimiter: delimiter.clone(),
            fields: encode(fields),
        },
        LineRule::Regex { pattern, fields } => Rule::Regex {
            pattern: pattern.clone(),
            fields: encode(fields),
        },
        LineRule::LogDelimited { selector, format } => Rule::LogDelimited {
            selector: selector.clone(),
            format: StoredFormat::from_rule(format),
        },
        LineRule::TextPayload { selector, base } => Rule::TextPayload {
            selector: selector.clone(),
            base: base.clone(),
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
        let mut data = read_preferred(path, legacy)?;
        if legacy.is_some() {
            data.schema_version = data.schema_version.max(2);
        }
        data.profiles.retain(|p| p.name != name);
        data.profiles.push(draft);
        if data
            .profiles
            .iter()
            .any(|p| matches!(p.line, Some(Rule::NativeFrame { .. })))
        {
            data.schema_version = 3;
        }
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
    fn native_v3_catalog_migrates_previous_profiles_without_touching_them() {
        let v1 = scratch("native-v1-previous");
        let v2 = scratch("native-v2-previous");
        let v3 = scratch("native-v3-current");
        save_protocol_profile(&v1, "old", "uart", &gh()).unwrap();
        save_protocol_profile_with_legacy(&v2, &v1, "second", "ble", &gh()).unwrap();
        let old1 = fs::read(&v1).unwrap();
        let old2 = fs::read(&v2).unwrap();
        let native = ProtocolConfig {
            id: "native-frame".into(),
            version: 1,
            line: Some(LineRule::NativeFrame {
                framing: "slip".into(),
                mapping: "tlv-be;1/i16:value".into(),
            }),
        };
        assert!(load_protocol_profile_with_legacy(&v3, &v2, "old").is_ok());
        save_protocol_profile_with_legacy(&v3, &v2, "native", "tcp", &native).unwrap();
        assert_eq!(read(&v3).unwrap().schema_version, 3);
        assert_eq!(list_protocol_profiles(&v3).unwrap().len(), 3);
        save_protocol_profile_with_legacy(&v3, &v2, "second", "ble", &gh()).unwrap();
        assert_eq!(read(&v3).unwrap().schema_version, 3);
        assert_eq!(
            load_protocol_profile(&v3, "native").unwrap().1.line,
            native.line
        );
        assert_eq!(fs::read(&v1).unwrap(), old1);
        assert_eq!(fs::read(&v2).unwrap(), old2);
        let mut wrong: serde_json::Value = serde_json::from_slice(&fs::read(&v3).unwrap()).unwrap();
        wrong["schemaVersion"] = serde_json::json!(2);
        fs::write(&v3, serde_json::to_vec(&wrong).unwrap()).unwrap();
        assert!(load_protocol_profile_with_legacy(&v3, &v2, "old").is_err());
        for p in [v1, v2, v3] {
            fs::remove_file(p).unwrap();
        }
    }
    #[test]
    fn native_frame_catalog_is_inert_and_roundtrips_without_touching_legacy() {
        let legacy = scratch("native-legacy");
        let previous = scratch("native-previous");
        let path = scratch("native-v1");
        save_protocol_profile(&legacy, "old", "ble", &gh()).unwrap();
        save_protocol_profile_with_legacy(&previous, &legacy, "second", "tcp", &gh()).unwrap();
        let old = fs::read(&legacy).unwrap();
        let prior = fs::read(&previous).unwrap();
        let native = |framing: &str, mapping: &str| ProtocolConfig {
            id: "native-frame".into(),
            version: 1,
            line: Some(LineRule::NativeFrame {
                framing: framing.into(),
                mapping: mapping.into(),
            }),
        };
        for (name, cfg, wire, expected) in [
            (
                "cobs",
                native("cobs", "msgpack;ax:x;ay:y;x>scaled:0.5:1"),
                &[0x0a, 0x82, 0xa2, b'a', b'x', 1, 0xa2, b'a', b'y', 2, 0][..],
                vec![("x".into(), 1.), ("y".into(), 2.), ("scaled".into(), 1.5)],
            ),
            (
                "slip",
                native("slip", "tlv-le;1/i16:temperature"),
                &[1, 2, 0xf6, 0xff, 0xc0][..],
                vec![("temperature".into(), -10.)],
            ),
            (
                "json-line",
                native(
                    "line",
                    r#"json;"/nested/0":x;"/volts":v;v>mv:unit:V:mV;x>avg:1:0:mean:3"#,
                ),
                &b"{\"nested\":[7],\"volts\":2}\r\n"[..],
                vec![("x".into(), 7.), ("v".into(), 2.), ("mv".into(), 2000.)],
            ),
        ] {
            save_protocol_profile(&path, name, "tcp/decode", &cfg).unwrap();
            let (route, loaded) = load_protocol_profile(&path, name).unwrap();
            assert_eq!(route, "tcp/decode");
            assert_eq!(loaded.id, cfg.id);
            assert_eq!(loaded.version, 1);
            assert_eq!(loaded.line, cfg.line);
            let snap = crate::preview_protocol(loaded, wire).unwrap();
            assert_eq!(snap.errors, 0);
            assert_eq!(snap.records.len(), 1);
            assert_eq!(snap.records[0].fields, expected);
        }
        let bytes = fs::read(&path).unwrap();
        let valid = native("cobs", "msgpack;ax:x;ay:y");
        for bad in [
            native("other", "msgpack;ax:x"),
            native("slip", ""),
            ProtocolConfig {
                version: 2,
                ..valid.clone()
            },
            ProtocolConfig {
                line: None,
                ..valid.clone()
            },
            ProtocolConfig {
                id: "wave-binary".into(),
                ..valid.clone()
            },
        ] {
            assert!(save_protocol_profile(&path, "cobs", "tcp/decode", &bad).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let mut edited: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        edited["profiles"][0]["line"]["commands"] = serde_json::json!(true);
        fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        assert!(load_protocol_profile(&path, "cobs").is_err());
        assert_eq!(fs::read(&legacy).unwrap(), old);
        assert_eq!(fs::read(&previous).unwrap(), prior);
        assert_eq!(list_protocol_profiles(&previous).unwrap().len(), 2);
        for p in [path, previous, legacy] {
            fs::remove_file(p).unwrap();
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
    fn prefixed_named_and_json_profiles_round_trip_without_changing_existing_profiles() {
        let path = scratch("log-drafts");
        save_protocol_profile(&path, "old", "ble", &gh()).unwrap();
        let cases = [
            (
                "fields",
                ProtocolConfig {
                    id: "line-delimited".into(),
                    version: 1,
                    line: Some(LineRule::LogDelimited {
                        selector: PayloadSelector::AfterLiteral("LOG ".into()),
                        format: DelimitedFormat::Named {
                            fields: vec![NamedField {
                                key: "GF".into(),
                                alias: "gain".into(),
                                count: 2,
                                kind: LineKind::Number,
                            }],
                        },
                    }),
                },
                b"LOG GF:ld,3\n".as_slice(),
                vec![("gain_ch1".into(), 3.)],
            ),
            (
                "json",
                ProtocolConfig {
                    id: "json-lines".into(),
                    version: 1,
                    line: Some(LineRule::TextPayload {
                        selector: PayloadSelector::RegexCapture("^DEBUG (?<payload>.+)$".into()),
                        base: TextPayloadBase::Json {
                            pointer: "/x".into(),
                            channel: "x".into(),
                        },
                    }),
                },
                b"not selected\nDEBUG {\x22x\x22:12}\n".as_slice(),
                vec![("x".into(), 12.)],
            ),
        ];
        for (name, config, input, points) in cases {
            save_protocol_profile(&path, name, "tcp", &config).unwrap();
            let (_, restored) = load_protocol_profile(&path, name).unwrap();
            assert_eq!(restored.line, config.line);
            let snap = crate::preview_protocol(restored, input).unwrap();
            assert_eq!(snap.records.len(), 1);
            assert_eq!(snap.records[0].fields, points);
            assert_eq!(snap.errors, 0);
        }
        assert_eq!(load_protocol_profile(&path, "old").unwrap().1.line, None);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn new_catalog_copies_legacy_on_first_save_and_never_overwrites_it() {
        let old = scratch("log-v1");
        let new = scratch("log-v2");
        save_protocol_profile(&old, "old", "ble", &gh()).unwrap();
        let original = fs::read(&old).unwrap();
        assert_eq!(
            load_protocol_profile_with_legacy(&new, &old, "old")
                .unwrap()
                .1
                .id,
            "gh-uprotocol"
        );
        assert!(!new.exists());
        let cfg = ProtocolConfig {
            id: "line-delimited".into(),
            version: 1,
            line: Some(LineRule::LogDelimited {
                selector: PayloadSelector::AfterLiteral("DATA ".into()),
                format: DelimitedFormat::Columns {
                    delimiter: ",".into(),
                    fields: vec![],
                },
            }),
        };
        save_protocol_profile_with_legacy(&new, &old, "log", "tcp", &cfg).unwrap();
        assert_eq!(fs::read(&old).unwrap(), original);
        assert_eq!(list_protocol_profiles(&new).unwrap().len(), 2);
        assert_eq!(load_protocol_profile(&new, "log").unwrap().1.line, cfg.line);
        assert!(
            fs::read_to_string(&new)
                .unwrap()
                .contains("\"schemaVersion\": 2")
        );
        fs::write(&new, "{bad json}").unwrap();
        assert!(load_protocol_profile_with_legacy(&new, &old, "old").is_err());
        assert!(save_protocol_profile_with_legacy(&new, &old, "log", "tcp", &cfg).is_err());
        assert_eq!(fs::read_to_string(&new).unwrap(), "{bad json}");
        fs::remove_file(old).unwrap();
        fs::remove_file(new).unwrap();
    }

    #[test]
    fn corrupt_unknown_duplicate_or_busy_files_are_not_overwritten() {
        let path = scratch("invalid");
        let draft = r#"{"name":"x","route":"ble","id":"gh-uprotocol","version":1}"#;
        for bad in [
            "{".into(),
            r#"{"schemaVersion":4,"profiles":[]}"#.into(),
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
