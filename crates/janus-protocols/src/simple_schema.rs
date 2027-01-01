//! Built-in receive-only form descriptors. No paths, scripts or TX templates.
use crate::{
    CodecError::{self, InvalidField, UnknownProtocol},
    json_lines::JsonLines,
    line_rules::{
        DelimitedFormat, LineDecoder, LineField, LineKind, LineRule, LineSource, NamedField,
        PayloadSelector, TextPayloadBase,
    },
    session::SessionRegistry,
};
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub id: String,
    pub version: u16,
    pub title: String,
    pub title_en: String,
    /// Trusted single directory component, never taken from a received channel.
    pub function: String,
    pub fields: Vec<Field>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub label_en: String,
    pub default: String,
    pub max_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Plain,
    Line(LineRule),
    Json { pointer: String, channel: String },
}

fn load(yaml: &str) -> Option<Vec<Form>> {
    let forms: Vec<Form> = serde_yaml::from_str(yaml).ok()?;
    let mut seen = std::collections::BTreeSet::new();
    for form in &forms {
        let (name, limits): (_, &[usize]) = match form.id.as_str() {
            "wave-text" => ("WaveText", &[]),
            "wave-regex" => ("WaveRegex", &[4096]),
            "justfloat" => ("JustFloat", &[]),
            "wave-binary" => ("WaveBinary", &[256, 64]),
            "native-frame" => ("NativeFrame", &[4, 4096]),
            "plain-text" => ("PlainText", &[]),
            "line-delimited" => ("Delimited", &[16, 4096]),
            "line-regex" => ("Regex", &[4096, 4096]),
            "json-lines" => ("JsonLines", &[1024, 128]),
            _ => return None,
        };
        SessionRegistry::descriptor(&form.id, form.version).ok()?;
        if form.version != 1
            || form.function != name
            || !seen.insert(&form.id)
            || form.fields.len() != limits.len()
            || form.title.trim().is_empty()
            || form.title_en.trim().is_empty()
        {
            return None;
        }
        for ((field, expected), limit) in form.fields.iter().zip(["pattern", "mapping"]).zip(limits)
        {
            if field.id != expected
                || field.max_bytes != *limit
                || field.default.len() > *limit
                || field.label.trim().is_empty()
                || field.label_en.trim().is_empty()
            {
                return None;
            }
        }
    }
    (forms.len() == 9).then_some(forms)
}
pub fn builtin(id: &str) -> Option<&'static Form> {
    // This metadata is for the receive-only form/CSV UI. Standard GATT
    // payloads can only be decoded with an actual characteristic route.
    if id == "ble-gatt" {
        static GATT: OnceLock<Form> = OnceLock::new();
        return Some(GATT.get_or_init(|| Form {
            id: "ble-gatt".into(),
            version: 1,
            title: "BLE 标准 GATT".into(),
            title_en: "BLE Standard GATT".into(),
            function: "Gatt".into(),
            fields: Vec::new(),
        }));
    }
    if id == "modbus-read" {
        static MODBUS: OnceLock<Form> = OnceLock::new();
        return Some(MODBUS.get_or_init(|| Form {
            id: "modbus-read".into(),
            version: 1,
            title: "Modbus 读取".into(),
            title_en: "Modbus Read".into(),
            function: "Modbus".into(),
            fields: Vec::new(),
        }));
    }
    static CACHE: OnceLock<Option<Vec<Form>>> = OnceLock::new();
    CACHE
        .get_or_init(|| load(include_str!("simple_schema.yaml")))
        .as_ref()?
        .iter()
        .find(|f| f.id == id)
}

/// The two draft fields are interpreted only in the selected schema. UI columns
/// and regex groups start at one. Plain text has no draft fields.
pub fn parse(id: &str, pattern: &str, mapping: &str) -> Result<Rule, CodecError> {
    let form = builtin(id).ok_or(UnknownProtocol)?;
    if id == "native-frame" {
        crate::waveform::Decoder::new(id, pattern, mapping)?;
        return Ok(Rule::Line(LineRule::NativeFrame {
            framing: pattern.into(),
            mapping: mapping.into(),
        }));
    }
    if matches!(id, "wave-regex" | "wave-binary") {
        crate::waveform::Decoder::new(id, pattern, mapping)?;
        return Ok(Rule::Line(if id == "wave-regex" {
            LineRule::WaveRegex {
                pattern: pattern.into(),
            }
        } else {
            LineRule::WaveBinary {
                layout: pattern.into(),
                sync: mapping.into(),
            }
        }));
    }
    if form.fields.is_empty() {
        return if pattern.is_empty() && mapping.is_empty() {
            Ok(Rule::Plain)
        } else {
            Err(InvalidField)
        };
    }
    if pattern.len() > form.fields[0].max_bytes
        || mapping.len() > form.fields[1].max_bytes
        || pattern.contains(['\r', '\n', '\0'])
    {
        return Err(InvalidField);
    }
    if id == "json-lines" {
        let channel = mapping.trim();
        JsonLines::new(pattern, channel)?;
        return Ok(Rule::Json {
            pointer: pattern.into(),
            channel: channel.into(),
        });
    }
    let regex = id == "line-regex";
    let mut fields = Vec::new();
    for item in mapping
        .split(',')
        .filter(|_| regex || !mapping.trim().is_empty())
    {
        if fields.len() >= 32 {
            return Err(InvalidField);
        }
        let mut parts = item.split(':').map(str::trim);
        let key = parts.next().filter(|k| !k.is_empty()).ok_or(InvalidField)?;
        let alias = parts.next().ok_or(InvalidField)?.to_owned();
        let kind = match parts.next() {
            Some("text") => LineKind::Text,
            Some("number") | None => LineKind::Number,
            _ => return Err(InvalidField),
        };
        if parts.next().is_some() {
            return Err(InvalidField);
        }
        let source = if regex && !key.bytes().all(|b| b.is_ascii_digit()) {
            LineSource::Name(key.into())
        } else {
            let n = key
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(InvalidField)?;
            if regex {
                LineSource::Group(n)
            } else {
                LineSource::Column(n - 1)
            }
        };
        fields.push(LineField {
            source,
            alias,
            kind,
        });
    }
    let line = if regex {
        LineRule::Regex {
            pattern: pattern.into(),
            fields,
        }
    } else {
        LineRule::Delimited {
            delimiter: if pattern == r"\t" { "\t" } else { pattern }.into(),
            fields,
        }
    };
    LineDecoder::new(line.clone())?;
    Ok(Rule::Line(line))
}

/// Additional opt-in editor choices for delimited logs. Legacy draft syntax
/// and form identity remain unchanged.
pub fn parse_log_delimited(
    selector: PayloadSelector,
    delimiter: &str,
    mapping: &str,
    named: bool,
) -> Result<Rule, CodecError> {
    let format = if named {
        if mapping.len() > 4096 || mapping.contains(['\r', '\n', '\0']) {
            return Err(InvalidField);
        }
        let fields = mapping
            .split(',')
            .map(|item| {
                let mut parts = item.split(':').map(str::trim);
                let key = parts.next().ok_or(InvalidField)?.into();
                let alias = parts.next().ok_or(InvalidField)?.into();
                let (count, kind) = match parts.next() {
                    None => (1, LineKind::Number),
                    Some("text") => (1, LineKind::Text),
                    Some("number") => (1, LineKind::Number),
                    Some(count) => {
                        let count = count.parse().map_err(|_| InvalidField)?;
                        let kind = match parts.next() {
                            None | Some("number") => LineKind::Number,
                            Some("text") => LineKind::Text,
                            _ => return Err(InvalidField),
                        };
                        (count, kind)
                    }
                };
                if parts.next().is_some() {
                    return Err(InvalidField);
                }
                Ok(NamedField {
                    key,
                    alias,
                    count,
                    kind,
                })
            })
            .collect::<Result<_, _>>()?;
        DelimitedFormat::Named { fields }
    } else {
        let Rule::Line(LineRule::Delimited { delimiter, fields }) =
            parse("line-delimited", delimiter, mapping)?
        else {
            return Err(InvalidField);
        };
        DelimitedFormat::Columns { delimiter, fields }
    };
    let line = LineRule::LogDelimited { selector, format };
    LineDecoder::new(line.clone())?;
    Ok(Rule::Line(line))
}

/// Add payload selection to a text-like codec without changing its grammar.
pub fn parse_text_payload(
    id: &str,
    selector: PayloadSelector,
    pattern: &str,
    mapping: &str,
) -> Result<Rule, CodecError> {
    let base = match (id, parse(id, pattern, mapping)?) {
        ("plain-text", Rule::Plain) => TextPayloadBase::Plain,
        ("wave-text", Rule::Plain) => TextPayloadBase::WaveText,
        ("json-lines", Rule::Json { pointer, channel }) => {
            TextPayloadBase::Json { pointer, channel }
        }
        _ => return Err(InvalidField),
    };
    let line = LineRule::TextPayload { selector, base };
    SessionRegistry::open_config(id, 1, Some(line.clone()))?;
    Ok(Rule::Line(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_forms_open_registered_decoders() {
        for id in [
            "wave-text",
            "wave-regex",
            "justfloat",
            "wave-binary",
            "native-frame",
            "plain-text",
            "line-delimited",
            "line-regex",
            "json-lines",
        ] {
            let form = builtin(id).unwrap();
            let draft = |idx: usize| form.fields.get(idx).map_or("", |f| f.default.as_str());
            match parse(id, draft(0), draft(1)).unwrap() {
                Rule::Plain => {
                    SessionRegistry::open(id, 1, None).unwrap();
                }
                Rule::Line(line) => {
                    SessionRegistry::open_config(id, 1, Some(line)).unwrap();
                }
                Rule::Json { pointer, channel } => {
                    SessionRegistry::open(
                        id,
                        1,
                        Some(crate::session::NumericMapping {
                            pointer: &pointer,
                            channel: &channel,
                        }),
                    )
                    .unwrap();
                }
            }
        }
        for id in ["rpc", "gh-rpc", "gh-uprotocol", "raw"] {
            assert!(builtin(id).is_none());
        }
    }
    #[test]
    fn rejects_changes_to_closed_contract() {
        let y = include_str!("simple_schema.yaml");
        for (from, to) in [
            ("PlainText", "../dir"),
            ("version: 1", "version: 2"),
            ("max_bytes: 16", "max_bytes: 200"),
            ("pattern,", "script,"),
            ("title: 纯文本", "send: raw"),
        ] {
            assert!(load(&y.replace(from, to)).is_none());
        }
    }
    #[test]
    fn strict_drafts_and_one_based_columns() {
        let Rule::Line(LineRule::Delimited { delimiter, fields }) =
            parse("line-delimited", r"\t", "1:x,3:z:text").unwrap()
        else {
            panic!()
        };
        assert_eq!(delimiter, "\t");
        assert_eq!(fields[1].source, LineSource::Column(2));
        assert_eq!(fields[1].kind, LineKind::Text);
        assert!(parse("line-regex", "(?<n>.+)", "n:v").is_ok());
        assert!(parse("json-lines", "", "v").is_ok());
        for (id, p, m) in [
            ("line-regex", "(.)", "2:x"),
            ("line-delimited", ",", "1:x,2:x"),
            ("line-delimited", ",", "257:x"),
            ("line-delimited", ",", "0:x"),
            ("json-lines", "/a~2", "v"),
            ("plain-text", "x", ""),
        ] {
            assert!(parse(id, p, m).is_err());
        }
    }
}
