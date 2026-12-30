//! Examples: msgpack;ax:x;ay:y;x>g:0.5:0;x>dx:1:0:diff
//!           msgpack;[0]:x;[1]/text:label
//!           tlv-le;1/i16:x;2/f32:y
//! Derived outputs can reference only raw numeric aliases. This also forbids cycles.
use super::LIMIT;

#[derive(Clone, Copy)]
pub(super) enum Payload {
    MessagePack,
    Tlv { little: bool },
}

#[derive(PartialEq)]
pub(super) enum Key {
    Name(String),
    Index(usize),
    Tag(u8),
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
    pub diff: bool,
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

impl Schema {
    pub(super) fn parse(spec: &str) -> Option<Self> {
        if spec.len() > 4096 || spec.chars().any(char::is_control) {
            return None;
        }
        let mut entries = spec.split(';').map(str::trim);
        let payload = match entries.next()? {
            "msgpack" => Payload::MessagePack,
            "tlv-le" => Payload::Tlv { little: true },
            "tlv-be" => Payload::Tlv { little: false },
            _ => return None,
        };
        let mut schema = Self {
            payload,
            sources: Vec::new(),
            derived: Vec::new(),
        };
        for entry in entries {
            if schema.sources.len() + schema.derived.len() >= LIMIT {
                return None;
            }
            if let Some((input, expr)) = entry.split_once('>') {
                let mut parts = expr.split(':');
                let output = schema.unique(parts.next()?)?;
                let source = schema
                    .sources
                    .iter()
                    .position(|s| s.kind.numeric() && s.name == input.trim())?;
                let gain = finite(parts.next()?)?;
                let offset = finite(parts.next()?)?;
                let diff = match parts.next() {
                    None => false,
                    Some("diff") if parts.next().is_none() => true,
                    _ => return None,
                };
                schema.derived.push(Derived {
                    source,
                    name: output,
                    gain,
                    offset,
                    diff,
                });
            } else {
                if !schema.derived.is_empty() {
                    return None;
                }
                let (key, output) = entry.split_once(':')?;
                let (key, kind) = schema.source(key.trim())?;
                if schema.sources.iter().any(|s| s.key == key) {
                    return None;
                }
                let name = schema.unique(output)?;
                schema.sources.push(Source { key, kind, name });
            }
        }
        (!schema.sources.is_empty()).then_some(schema)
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
