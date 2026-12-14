//! Literal delimited lines (not CSV) and bounded capture rules.
//! Transport chunks may split a UTF-8 character or CRLF. Share the text
//! framer, but never interpret a rule's input as a plain key=value sample.
use crate::{
    Codec, CodecError, DecodeEvent, ProtocolDescriptor, TextCodec, plain_text::MAX_PENDING_BYTES,
};
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;

const MAX_COLUMNS: usize = 256;
const MAX_PATTERN: usize = 4096;
const ENGINE_LIMIT: usize = 2 * 1024 * 1024;

pub const LINE_DELIMITED_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "line-delimited",
    version: 1,
    name: "Delimited lines",
    max_frame_bytes: MAX_PENDING_BYTES,
};
pub const LINE_REGEX_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "line-regex",
    version: 1,
    name: "Regex lines",
    max_frame_bytes: MAX_PENDING_BYTES,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineRule {
    Delimited {
        delimiter: String,
        fields: Vec<LineField>,
    },
    Regex {
        pattern: String,
        fields: Vec<LineField>,
    },
}
impl LineRule {
    pub fn descriptor(&self) -> ProtocolDescriptor {
        match self {
            Self::Delimited { .. } => LINE_DELIMITED_V1,
            Self::Regex { .. } => LINE_REGEX_V1,
        }
    }
    pub fn comma(fields: Vec<LineField>) -> Self {
        Self::Delimited {
            delimiter: ",".into(),
            fields,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineField {
    pub source: LineSource,
    pub alias: String,
    pub kind: LineKind,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineSource {
    /// Zero-based column. Empty columns consume a position.
    Column(usize),
    /// One-based capture group, never the whole match.
    Group(usize),
    Name(String),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Text,
    Number,
}
#[derive(Debug, Clone, PartialEq)]
pub enum LineEvent {
    Number { channel: String, value: f64 },
    Text { channel: String, value: String },
    Unmatched,
    Diagnostic(CodecError),
}

enum Extractor {
    Literal(String),
    Pattern(Regex),
}
struct Mapping {
    index: usize,
    alias: String,
    kind: LineKind,
}
pub struct LineDecoder {
    framer: TextCodec,
    extractor: Extractor,
    mappings: Vec<Mapping>,
}
impl LineDecoder {
    /// Compile and validate the complete rule before replacing a live binding.
    pub fn new(rule: LineRule) -> Result<Self, CodecError> {
        let invalid = CodecError::InvalidField;
        let (extractor, fields) = match rule {
            LineRule::Delimited { delimiter, fields } => {
                if !(1..=16).contains(&delimiter.len())
                    || delimiter.contains(['\r', '\n'])
                    || fields.len() > MAX_COLUMNS
                {
                    return Err(invalid);
                }
                (Extractor::Literal(delimiter), fields)
            }
            LineRule::Regex { pattern, fields } => {
                if pattern.len() > MAX_PATTERN || fields.len() > 32 {
                    return Err(invalid);
                }
                let regex = RegexBuilder::new(&pattern)
                    .size_limit(ENGINE_LIMIT)
                    .dfa_size_limit(ENGINE_LIMIT)
                    .build()
                    .map_err(|_| invalid)?;
                (Extractor::Pattern(regex), fields)
            }
        };
        if fields.is_empty() {
            return Err(invalid);
        }
        let mut aliases = HashSet::new();
        let mut mappings = Vec::with_capacity(fields.len());
        for field in fields {
            let index = match (&extractor, field.source) {
                (Extractor::Literal(_), LineSource::Column(i)) if i < MAX_COLUMNS => i,
                (Extractor::Pattern(re), LineSource::Group(i))
                    if (1..re.captures_len()).contains(&i) =>
                {
                    i
                }
                (Extractor::Pattern(re), LineSource::Name(name)) => re
                    .capture_names()
                    .position(|n| n == Some(name.as_str()))
                    .ok_or(invalid)?,
                _ => return Err(invalid),
            };
            let alias = field.alias.trim();
            if alias.is_empty()
                || alias.chars().any(char::is_control)
                || !aliases.insert(alias.to_owned())
            {
                return Err(invalid);
            }
            mappings.push(Mapping {
                index,
                alias: alias.to_owned(),
                kind: field.kind,
            });
        }
        Ok(Self {
            framer: TextCodec::default(),
            extractor,
            mappings,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LineEvent> {
        self.feed_rows(bytes).into_iter().flatten().collect()
    }
    /// Keep sibling fields together for L2 timestamp and sample grouping.
    pub fn feed_rows(&mut self, bytes: &[u8]) -> Vec<Vec<LineEvent>> {
        let lines = self
            .framer
            .feed_lines(bytes, |body| match std::str::from_utf8(body) {
                Ok(line) => DecodeEvent::Text(line.to_owned()),
                Err(_) => DecodeEvent::Diagnostic(CodecError::InvalidUtf8),
            });
        let mut rows = Vec::new();
        for event in lines {
            let mut out = Vec::new();
            match event {
                DecodeEvent::Diagnostic(err) => out.push(LineEvent::Diagnostic(err)),
                DecodeEvent::Text(line) if !line.is_empty() => self.extract(&line, &mut out),
                DecodeEvent::Text(_) => {}
                DecodeEvent::Sample { .. } => {
                    unreachable!("the framer only returns raw lines or errors")
                }
            }
            if !out.is_empty() {
                rows.push(out);
            }
        }
        rows
    }

    pub fn finish(&mut self) -> Option<LineEvent> {
        self.framer
            .finish()
            .map(|_| LineEvent::Diagnostic(CodecError::IncompleteFrame))
    }

    fn extract(&self, line: &str, out: &mut Vec<LineEvent>) {
        match &self.extractor {
            Extractor::Literal(delim) => {
                let columns: Vec<_> = line.split(delim).take(MAX_COLUMNS + 1).collect();
                if columns.len() > MAX_COLUMNS {
                    out.push(LineEvent::Diagnostic(CodecError::InvalidField));
                    return;
                }
                for mapping in &self.mappings {
                    out.push(mapping.convert(columns.get(mapping.index).copied()));
                }
            }
            Extractor::Pattern(re) => {
                let Some(captures) = re.captures(line) else {
                    out.push(LineEvent::Unmatched);
                    return;
                };
                for mapping in &self.mappings {
                    out.push(mapping.convert(captures.get(mapping.index).map(|m| m.as_str())));
                }
            }
        }
    }
}
impl Mapping {
    fn convert(&self, raw: Option<&str>) -> LineEvent {
        let Some(raw) = raw else {
            return LineEvent::Diagnostic(CodecError::InvalidField);
        };
        match self.kind {
            LineKind::Text => LineEvent::Text {
                channel: self.alias.clone(),
                value: raw.into(),
            },
            LineKind::Number => match raw.trim().parse::<f64>() {
                Ok(value) if value.is_finite() => LineEvent::Number {
                    channel: self.alias.clone(),
                    value,
                },
                _ => LineEvent::Diagnostic(CodecError::InvalidNumber),
            },
        }
    }
}

#[cfg(test)]
mod tests;
