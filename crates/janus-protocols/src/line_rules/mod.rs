//! Literal delimited lines (not CSV) and bounded capture rules.
//! Transport chunks may split a UTF-8 character or CRLF. Share the text
//! framer, but never interpret a rule's input as a plain key=value sample.
use crate::{
    Codec, CodecError, DecodeEvent, ProtocolDescriptor, TextCodec, plain_text::MAX_PENDING_BYTES,
};
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;

mod named;
pub(crate) mod payload;
use named::Named;
use payload::{Selector, is_placeholder};

const MAX_NAME_BYTES: usize = 128;
const MAX_SCHEMA_BYTES: usize = 8192;
const MAX_EVENTS: usize = 4096;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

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
        fields: Vec<LineField>,
    },
    Regex {
        pattern: String,
        fields: Vec<LineField>,
    },
    LogDelimited {
        selector: PayloadSelector,
        format: DelimitedFormat,
    },
    TextPayload {
        selector: PayloadSelector,
        base: TextPayloadBase,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadSelector {
    Whole,
    AfterLiteral(String),
    /// Regex with a named capture called "payload".
    RegexCapture(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelimitedFormat {
    Columns {
        delimiter: String,
        fields: Vec<LineField>,
    },
    Named {
        fields: Vec<NamedField>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedField {
    pub key: String,
    pub alias: String,
    pub count: usize,
    pub kind: LineKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPayloadBase {
    Plain,
    WaveText,
    Json { pointer: String, channel: String },
}
impl LineRule {
    pub fn descriptor(&self) -> ProtocolDescriptor {
        match self {
            Self::WaveRegex { .. } => crate::waveform::REGEX,
            Self::WaveBinary { .. } => crate::waveform::BINARY,
            Self::NativeFrame { .. } => crate::waveform::NATIVE_FRAME,
            Self::Delimited { .. } | Self::LogDelimited { .. } => LINE_DELIMITED_V1,
            Self::TextPayload { base, .. } => match base {
                TextPayloadBase::Plain => crate::PLAIN_TEXT_V1,
                TextPayloadBase::WaveText => crate::waveform::TEXT,
                TextPayloadBase::Json { .. } => crate::json_lines::JSON_LINES_V1,
            },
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
    Number {
        channel: String,
        value: f64,
    },
    Text {
        channel: String,
        value: String,
    },
    Unmatched,
    /// A recognized sample with no scalar values; never an unmatched info line.
    MissingSample,
    Diagnostic(CodecError),
}

enum Extractor {
    Literal(String),
    Pattern(Regex),
    Named(Named),
}
struct Mapping {
    index: usize,
    alias: String,
    kind: LineKind,
}
pub struct LineDecoder {
    framer: TextCodec,
    extractor: Extractor,
    selector: Selector,
    mappings: Vec<Mapping>,
    automatic: Vec<Option<String>>,
    numeric_order: Vec<String>,
}
impl LineDecoder {
    /// Compile and validate the complete rule before replacing a live binding.
    pub fn new(rule: LineRule) -> Result<Self, CodecError> {
        let invalid = CodecError::InvalidField;
        let (rule, selector) = match rule {
            LineRule::LogDelimited { selector, format } => {
                let selector = Selector::new(selector)?;
                match format {
                    DelimitedFormat::Columns { delimiter, fields } => {
                        (LineRule::Delimited { delimiter, fields }, selector)
                    }
                    DelimitedFormat::Named { fields } => {
                        let named = Named::new(fields)?;
                        return Ok(Self {
                            framer: TextCodec::default(),
                            selector,
                            mappings: vec![],
                            automatic: vec![],
                            numeric_order: named.numeric_order(),
                            extractor: Extractor::Named(named),
                        });
                    }
                }
            }
            rule => (rule, Selector::Whole),
        };
        let (extractor, fields) = match rule {
            LineRule::WaveRegex { .. }
            | LineRule::WaveBinary { .. }
            | LineRule::NativeFrame { .. }
            | LineRule::TextPayload { .. }
            | LineRule::LogDelimited { .. } => return Err(invalid),
            LineRule::Delimited { delimiter, fields } => {
                if !(1..=16).contains(&delimiter.len())
                    || delimiter.contains(['\r', '\n', '\0'])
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
        if fields.is_empty() && matches!(extractor, Extractor::Pattern(_)) {
            return Err(invalid);
        }
        let mut schema_bytes = match &extractor {
            Extractor::Literal(s) => s.len(),
            Extractor::Pattern(r) => r.as_str().len(),
            Extractor::Named(_) => unreachable!(),
        };
        let mut aliases = HashSet::new();
        let mut mappings = Vec::with_capacity(fields.len());
        for field in fields {
            let name_len = match &field.source {
                LineSource::Name(s) => s.len(),
                _ => 0,
            };
            if field.alias.len() > MAX_NAME_BYTES || name_len > MAX_NAME_BYTES {
                return Err(invalid);
            }
            schema_bytes += field.alias.len() + name_len;
            if schema_bytes > MAX_SCHEMA_BYTES {
                return Err(invalid);
            }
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
        let mut automatic = Vec::new();
        if matches!(extractor, Extractor::Literal(_)) {
            let mapped: HashSet<_> = mappings.iter().map(|m| m.index).collect();
            for index in 0..MAX_COLUMNS {
                if mapped.contains(&index) {
                    automatic.push(None);
                    continue;
                }
                let mut name = format!("ch{index}");
                while aliases.contains(&name) {
                    name.push('_');
                }
                aliases.insert(name.clone());
                automatic.push(Some(name));
            }
        }
        let mut numbered = mappings
            .iter()
            .filter(|m| m.kind == LineKind::Number)
            .map(|m| (m.index, m.alias.clone()))
            .collect::<Vec<_>>();
        numbered.extend(
            automatic
                .iter()
                .enumerate()
                .filter_map(|(i, name)| Some((i, name.clone()?))),
        );
        numbered.sort_by_key(|(i, _)| *i);
        Ok(Self {
            numeric_order: numbered.into_iter().map(|(_, name)| name).collect(),
            automatic,
            framer: TextCodec::default(),
            selector,
            extractor,
            mappings,
        })
    }

    /// Possible numeric names in configured physical column / capture order.
    pub fn numeric_source_order(&self) -> &[String] {
        &self.numeric_order
    }
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LineEvent> {
        self.feed_rows(bytes).into_iter().flatten().collect()
    }
    /// Keep sibling fields together for L2 timestamp and sample grouping.
    pub fn feed_rows(&mut self, bytes: &[u8]) -> Vec<Vec<LineEvent>> {
        // Bound allocations even for dense one-byte records. Keep consuming
        // the input after overflow so no bytes leak into the next frame.
        let mut rows = Vec::new();
        let mut budget = Budget {
            events: MAX_EVENTS,
            bytes: MAX_OUTPUT_BYTES,
        };
        let mut exhausted = false;
        for chunk in bytes.chunks(1024) {
            let lines = self
                .framer
                .feed_lines(chunk, |body| match std::str::from_utf8(body) {
                    Ok(line) => DecodeEvent::Text(line.to_owned()),
                    Err(_) => DecodeEvent::Diagnostic(CodecError::InvalidUtf8),
                });
            for event in lines {
                if exhausted {
                    continue;
                }
                let mut out = Vec::new();
                match event {
                    DecodeEvent::Diagnostic(err) => out.push(LineEvent::Diagnostic(err)),
                    DecodeEvent::Text(line) if !line.is_empty() => {
                        if !self.extract(&line, &mut out, &mut budget) {
                            exhausted = true;
                        }
                    }
                    DecodeEvent::Text(_) => {}
                    DecodeEvent::Sample { .. } => {
                        unreachable!("the framer only returns raw lines or errors")
                    }
                }
                if out.len() > budget.events {
                    exhausted = true;
                }
                if exhausted {
                    rows.push(vec![LineEvent::Diagnostic(CodecError::FrameTooLong)]);
                } else if !out.is_empty() {
                    budget.events -= out.len();
                    rows.push(out);
                }
            }
        }
        rows
    }

    pub fn finish(&mut self) -> Option<LineEvent> {
        self.framer
            .finish()
            .map(|_| LineEvent::Diagnostic(CodecError::IncompleteFrame))
    }

    fn extract(&self, line: &str, out: &mut Vec<LineEvent>, budget: &mut Budget) -> bool {
        let Some(line) = self.selector.select(line) else {
            out.push(LineEvent::Unmatched);
            return true;
        };
        if let Extractor::Named(named) = &self.extractor {
            match named.decode(line) {
                Ok(Some(events)) => {
                    let cost = events
                        .iter()
                        .map(|event| match event {
                            LineEvent::Number { channel, .. } => channel.len(),
                            LineEvent::Text { channel, value } => channel.len() + value.len(),
                            _ => 0,
                        })
                        .sum::<usize>();
                    if cost > budget.bytes || events.len() > budget.events {
                        return false;
                    }
                    budget.bytes -= cost;
                    if events.is_empty() {
                        out.push(LineEvent::MissingSample);
                    } else {
                        out.extend(events);
                    }
                }
                Ok(None) => out.push(LineEvent::Unmatched),
                Err(err) => out.push(LineEvent::Diagnostic(err)),
            }
            return true;
        }
        if self.mappings.len() > budget.events {
            return false;
        }
        let mut values = Vec::with_capacity(self.mappings.len());
        let mut automatic = Vec::new();
        let positional_missing;
        match &self.extractor {
            Extractor::Literal(delim) => {
                let columns: Vec<_> = line.split(delim).take(MAX_COLUMNS + 1).collect();
                if columns.len() > MAX_COLUMNS {
                    out.push(LineEvent::Diagnostic(CodecError::InvalidField));
                    return true;
                }
                // Without a map, a bare info word is not evidence of a sample.
                // A delimited row consisting of placeholders is a missing sample.
                positional_missing = (columns.len() > 1
                    || !matches!(self.selector, Selector::Whole))
                    && columns.iter().all(|raw| is_placeholder(raw));
                for mapping in &self.mappings {
                    values.push(columns.get(mapping.index).copied());
                }
                // Unmapped columns are numeric only. Missing/text cells keep
                // their positions but do not emit points or diagnostics.
                for (raw, name) in columns.iter().zip(&self.automatic) {
                    if let Some(name) = name
                        && let Ok(value) = raw.trim().parse::<f64>()
                        && value.is_finite()
                    {
                        automatic.push((name, value));
                    }
                }
            }
            Extractor::Pattern(re) => {
                positional_missing = false;
                let Some(captures) = re.captures(line) else {
                    out.push(LineEvent::Unmatched);
                    return true;
                };
                for mapping in &self.mappings {
                    values.push(captures.get(mapping.index).map(|m| m.as_str()));
                }
            }
            Extractor::Named(_) => unreachable!(),
        }
        if self.mappings.len() + automatic.len() > budget.events {
            return false;
        }
        let auto_bytes = automatic.iter().map(|(name, _)| name.len()).sum::<usize>();
        if auto_bytes > budget.bytes {
            return false;
        }
        budget.bytes -= auto_bytes;
        // Different aliases may intentionally expose one source as text and
        // number. Charge every projected copy (even overlapping captures)
        // before allocating any owned output for this row.
        for (mapping, value) in self.mappings.iter().zip(&values) {
            let cost = mapping.alias.len()
                + if mapping.kind == LineKind::Text {
                    value.unwrap_or_default().len()
                } else {
                    0
                };
            if cost > budget.bytes {
                return false;
            }
            budget.bytes -= cost;
        }
        let has_mappings = !self.mappings.is_empty();
        out.extend(self.mappings.iter().zip(values).filter_map(|(m, v)| {
            // A physically absent mapped delimited column is still a schema
            // mismatch. An empty/placeholder cell or optional regex group is sparse.
            if v.is_none() && matches!(self.extractor, Extractor::Literal(_)) {
                Some(LineEvent::Diagnostic(CodecError::InvalidField))
            } else {
                m.convert(v)
            }
        }));
        out.extend(
            automatic
                .into_iter()
                .map(|(name, value)| LineEvent::Number {
                    channel: name.clone(),
                    value,
                }),
        );
        if out.is_empty() && (has_mappings || positional_missing) {
            out.push(LineEvent::MissingSample);
        }
        true
    }
}
struct Budget {
    events: usize,
    bytes: usize,
}
impl Mapping {
    fn convert(&self, raw: Option<&str>) -> Option<LineEvent> {
        let Some(raw) = raw else {
            return if self.kind == LineKind::Number {
                None
            } else {
                Some(LineEvent::Diagnostic(CodecError::InvalidField))
            };
        };
        Some(match self.kind {
            LineKind::Text => LineEvent::Text {
                channel: self.alias.clone(),
                value: raw.into(),
            },
            LineKind::Number => match raw.trim().parse::<f64>() {
                Ok(value) if value.is_finite() => LineEvent::Number {
                    channel: self.alias.clone(),
                    value,
                },
                _ if is_placeholder(raw) => return None,
                _ => LineEvent::Diagnostic(CodecError::InvalidNumber),
            },
        })
    }
}

#[cfg(test)]
mod tests;
