//! Examples: msgpack;ax:x;ay:y;x>g:0.5:0;x>dx:1:0:diff
//!           msgpack;[0]:x;[1]/text:label
//!           tlv-le;1/i16:x;2/f32:y
//!           json;"/sensor/x":x;"/state":label:text;x>avg:1:0:mean:8
//!           json;"/millivolts":mv;mv>volts:unit:mV:V
//! Derived outputs can reference only raw numeric aliases. This also forbids cycles.
use super::{
    LIMIT,
    transform::{self, Operation},
};

#[derive(Clone, Copy)]
pub(super) enum Payload {
    MessagePack,
    Tlv { little: bool },
    Json,
}

#[derive(PartialEq)]
pub(super) enum Key {
    Name(String),
    Index(usize),
    Tag(u8),
    Pointer(String),
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Number,
    Signed(usize),
    Unsigned(usize),
    Float(usize),
    Text,
    Bytes,
}

impl Kind {
    pub(super) fn numeric(self) -> bool {
        !matches!(self, Self::Text | Self::Bytes)
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "i8" => Self::Signed(1),
            "i16" => Self::Signed(2),
            "i32" => Self::Signed(4),
            "i64" => Self::Signed(8),
            "u8" => Self::Unsigned(1),
            "u16" => Self::Unsigned(2),
            "u32" => Self::Unsigned(4),
            "u64" => Self::Unsigned(8),
            "f32" => Self::Float(4),
            "f64" => Self::Float(8),
            "text" => Self::Text,
            "bin" => Self::Bytes,
            _ => return None,
        })
    }
}

pub(super) struct Source {
    pub key: Key,
    pub kind: Kind,
    pub name: String,
}

pub(super) struct Derived {
    pub source: usize,
    pub name: String,
    pub gain: f64,
    pub offset: f64,
    pub operation: Operation,
}

pub(super) struct Schema {
    pub payload: Payload,
    pub sources: Vec<Source>,
    pub derived: Vec<Derived>,
}

fn name(s: &str) -> Option<&str> {
    let s = s.trim();
    (!s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
    .then_some(s)
}

fn decimal(s: &str) -> Option<u8> {
    s.bytes()
        .all(|c| c.is_ascii_digit())
        .then(|| s.parse().ok())?
}

fn finite(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

// A quoted JSON pointer can itself contain semicolons and delimiters. Split
// only outside JSON string quotes; the serde parser below validates escapes.
fn json_entries(spec: &str) -> Option<Vec<&str>> {
    let mut result = Vec::new();
    let (mut start, mut quoted, mut escape) = (0, false, false);
    for (i, ch) in spec.char_indices() {
        if escape {
            escape = false;
        } else if quoted && ch == '\\' {
            escape = true;
        } else if ch == '"' {
            quoted = !quoted;
        } else if !quoted && ch == ';' {
            result.push(&spec[start..i]);
            start = i + 1;
        }
    }
    if quoted || escape {
        return None;
    }
    result.push(&spec[start..]);
    Some(result)
}

fn json_source(entry: &str) -> Option<(Key, Kind, &str)> {
    let mut escape = false;
    let end = entry.char_indices().skip(1).find_map(|(index, ch)| {
        if escape {
            escape = false;
        } else if ch == '\\' {
            escape = true;
        } else if ch == '"' {
            return Some(index + 1);
        }
        None
    })?;
    let (quoted, tail) = entry.split_at(end);
    let pointer: String = serde_json::from_str(quoted).ok()?;
    let suffix = tail.strip_prefix(':')?;
    let (output, kind) = match suffix.split_once(':') {
        None => (suffix, Kind::Number),
        Some((output, "text")) => (output, Kind::Text),
        _ => return None,
    };
    if pointer.len() > 1024
        || pointer.chars().any(char::is_control)
        || (!pointer.is_empty() && !pointer.starts_with('/'))
        || pointer
            .split('~')
            .skip(1)
            .any(|tail| !tail.starts_with(['0', '1']))
    {
        return None;
    }
    Some((Key::Pointer(pointer), kind, output))
}

impl Schema {
    pub(super) fn parse(spec: &str) -> Option<Self> {
        if spec.len() > 4096 || spec.chars().any(char::is_control) {
            return None;
        }
        let (format, entries) = spec.split_once(';')?;
        let payload = match format.trim() {
            "msgpack" => Payload::MessagePack,
            "tlv-le" => Payload::Tlv { little: true },
            "tlv-be" => Payload::Tlv { little: false },
            "json" => Payload::Json,
            _ => return None,
        };
        let entries = if matches!(payload, Payload::Json) {
            json_entries(entries)?
        } else {
            entries.split(';').collect()
        };
        let mut schema = Self {
            payload,
            sources: Vec::new(),
            derived: Vec::new(),
        };
        for entry in entries.into_iter().map(str::trim) {
            if schema.sources.len() + schema.derived.len() >= LIMIT {
                return None;
            }
            if matches!(schema.payload, Payload::Json) && entry.starts_with('"') {
                let (key, kind, output) = json_source(entry)?;
                schema.add_source(key, kind, output)?;
            } else if let Some((input, expr)) = entry.split_once('>') {
                let mut parts = expr.split(':');
                let output = schema.unique(parts.next()?)?;
                let source = schema
                    .sources
                    .iter()
                    .position(|s| s.kind.numeric() && s.name == input.trim())?;
                let first = parts.next()?;
                let (gain, offset, operation) = if first == "unit" {
                    let (gain, offset) = transform::conversion(parts.next()?, parts.next()?)?;
                    if parts.next().is_some() {
                        return None;
                    }
                    (gain, offset, Operation::Affine)
                } else {
                    let gain = finite(first)?;
                    let offset = finite(parts.next()?)?;
                    let operation = match parts.next() {
                        None => Operation::Affine,
                        Some("diff") if parts.next().is_none() => Operation::Difference,
                        Some("mean") => {
                            let size = parts.next()?;
                            if size.is_empty() || !size.bytes().all(|b| b.is_ascii_digit()) {
                                return None;
                            }
                            let size: usize = size.parse().ok()?;
                            if !(2..=transform::MAX_MEAN_WINDOW).contains(&size)
                                || parts.next().is_some()
                            {
                                return None;
                            }
                            Operation::Mean(size)
                        }
                        _ => return None,
                    };
                    (gain, offset, operation)
                };
                schema.derived.push(Derived {
                    source,
                    name: output,
                    gain,
                    offset,
                    operation,
                });
            } else if matches!(schema.payload, Payload::Json) {
                // JSON inputs must be explicit quoted RFC 6901 pointers.
                return None;
            } else {
                let (key, output) = entry.split_once(':')?;
                let (key, kind) = schema.source(key.trim())?;
                schema.add_source(key, kind, output)?;
            }
        }
        (!schema.sources.is_empty()).then_some(schema)
    }

    fn add_source(&mut self, key: Key, kind: Kind, output: &str) -> Option<()> {
        if !self.derived.is_empty() || self.sources.iter().any(|s| s.key == key) {
            return None;
        }
        let name = self.unique(output)?;
        self.sources.push(Source { key, kind, name });
        Some(())
    }

    fn unique(&self, s: &str) -> Option<String> {
        let s = name(s)?;
        if self.sources.iter().any(|f| f.name == s) || self.derived.iter().any(|f| f.name == s) {
            return None;
        }
        Some(s.to_owned())
    }

    fn source(&self, spec: &str) -> Option<(Key, Kind)> {
        if matches!(self.payload, Payload::Tlv { .. }) {
            let (tag, kind) = spec.split_once('/')?;
            return Some((Key::Tag(decimal(tag)?), Kind::parse(kind)?));
        }
        let (key, kind) = match spec.split_once('/') {
            None => (spec, Kind::Number),
            Some((key, "text")) => (key, Kind::Text),
            Some((key, "bin")) => (key, Kind::Bytes),
            _ => return None,
        };
        let key = if let Some(index) = key.strip_prefix('[') {
            let index = usize::from(decimal(index.strip_suffix(']')?)?);
            if index != self.sources.len() {
                return None;
            }
            Key::Index(index)
        } else {
            Key::Name(name(key)?.to_owned())
        };
        if let Some(first) = self.sources.first()
            && matches!(first.key, Key::Index(_)) != matches!(key, Key::Index(_))
        {
            return None;
        }
        Some((key, kind))
    }
}
