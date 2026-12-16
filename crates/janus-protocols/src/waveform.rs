//! Explicit receive-only plot formats. One decoder and channel catalog per binding.
use crate::{CodecError, ProtocolDescriptor, session::StructuredEvent};
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;
mod binary;
#[cfg(test)]
mod tests;
use binary::Layout;

const LIMIT: usize = 32;
pub fn supported(id: &str) -> bool {
    matches!(id, "wave-text" | "wave-regex" | "justfloat" | "wave-binary")
}

const TEXT_MAX: usize = 4096;
const TAIL: [u8; 4] = [0, 0, 128, 127];
type Row = Vec<(String, f64)>;
const fn desc(id: &'static str, name: &'static str, max_frame_bytes: usize) -> ProtocolDescriptor {
    ProtocolDescriptor {
        id,
        version: 1,
        name,
        max_frame_bytes,
    }
}
pub const TEXT: ProtocolDescriptor = desc("wave-text", "Wave Text", TEXT_MAX);
pub const REGEX: ProtocolDescriptor = desc("wave-regex", "Wave Regex", TEXT_MAX);
pub const FLOAT: ProtocolDescriptor = desc("justfloat", "JustFloat", LIMIT * 4 + 4);
pub const BINARY: ProtocolDescriptor = desc("wave-binary", "Wave Binary", 272);
enum Format {
    Text(Option<Regex>),
    Float { synced: bool },
    Binary(Layout),
}
pub struct Decoder {
    format: Format,
    pending: Vec<u8>,
    overflow: bool,
    names: HashSet<String>,
    numeric_order: Vec<String>,
}
impl Decoder {
    pub fn new(id: &str, pattern: &str, mapping: &str) -> Result<Self, CodecError> {
        let bad = CodecError::InvalidField;
        let format = match id {
            "wave-text" if pattern.is_empty() && mapping.is_empty() => Format::Text(None),
            "justfloat" if pattern.is_empty() && mapping.is_empty() => {
                Format::Float { synced: false }
            }
            "wave-regex"
                if !pattern.is_empty() && pattern.len() <= TEXT_MAX && mapping.is_empty() =>
            {
                let re = RegexBuilder::new(pattern)
                    .size_limit(1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .build()
                    .map_err(|_| bad)?;
                if re.captures_len() > LIMIT + 1
                    || re.capture_names().flatten().any(|n| n.len() > 128)
                {
                    return Err(bad);
                }
                Format::Text(Some(re))
            }
            "wave-binary" => Format::Binary(Layout::new(pattern, mapping).ok_or(bad)?),
            _ => return Err(bad),
        };
        let numeric_order = match &format {
            Format::Text(None) => vec![],
            Format::Text(Some(re)) if re.captures_len() > 1 => re
                .capture_names()
                .skip(1)
                .enumerate()
                .map(|(i, name)| name.map_or_else(|| channel(i), str::to_owned))
                .collect(),
            _ => (0..LIMIT).map(channel).collect(),
        };
        Ok(Self {
            numeric_order,
            format,
            pending: vec![],
            overflow: false,
            names: HashSet::new(),
        })
    }
    pub fn numeric_source_order(&self) -> &[String] {
        &self.numeric_order
    }
    pub fn partial(&self) -> bool {
        match self.format {
            Format::Float { synced: false } => false,
            Format::Binary(_) => !self.pending.is_empty(),
            _ => !self.pending.is_empty() || self.overflow,
        }
    }
    pub fn finish(&mut self) -> Option<CodecError> {
        let incomplete = self.partial();
        self.pending.clear();
        self.overflow = false;
        self.names.clear();
        if let Format::Float { synced } = &mut self.format {
            *synced = false
        }
        incomplete.then_some(CodecError::IncompleteFrame)
    }
    pub fn feed_into(&mut self, bytes: &[u8], mut emit: impl FnMut(StructuredEvent)) {
        use StructuredEvent::*;
        for &b in bytes {
            let buf = &mut self.pending;
            let row = match &mut self.format {
                Format::Text(regex) => {
                    if !matches!(b, b'\r' | b'\n') {
                        if buf.len() < TEXT_MAX {
                            buf.push(b)
                        } else {
                            self.overflow = true
                        }
                        continue;
                    }
                    if std::mem::take(&mut self.overflow) {
                        buf.clear();
                        emit(Diagnostic(CodecError::InvalidFrame));
                        continue;
                    }
                    if buf.is_empty() {
                        continue;
                    }
                    let row = std::str::from_utf8(buf).ok().and_then(|s| match regex {
                        Some(re) => captures(re, s),
                        None => text(s.trim_start_matches('\u{feff}')),
                    });
                    buf.clear();
                    let Some(row) = row else {
                        emit(Unmatched);
                        continue;
                    };
                    row
                }
                Format::Float { synced } => {
                    buf.push(b);
                    if !buf.ends_with(&TAIL) {
                        if buf.len() >= FLOAT.max_frame_bytes {
                            buf.drain(..buf.len() - 3);
                            self.overflow = true;
                        }
                        continue;
                    }
                    let n = buf.len() - 4;
                    let over = std::mem::take(&mut self.overflow);
                    if !std::mem::replace(synced, true) {
                        buf.clear();
                        continue;
                    }
                    if over || n == 0 || !n.is_multiple_of(4) {
                        buf.clear();
                        emit(Diagnostic(CodecError::InvalidFrame));
                        continue;
                    }
                    let row = buf[..n]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (channel(i), f32::from_le_bytes(*v) as f64))
                        .collect();
                    buf.clear();
                    row
                }
                Format::Binary(layout) => {
                    buf.push(b);
                    if !layout.sync.is_empty()
                        && buf.len() <= layout.sync.len()
                        && !layout.sync.starts_with(buf)
                    {
                        while !layout.sync.starts_with(buf) {
                            buf.remove(0);
                        }
                        if !self.overflow {
                            emit(Diagnostic(CodecError::InvalidFrame));
                            self.overflow = true
                        }
                        continue;
                    }
                    if buf.len() < layout.size {
                        continue;
                    }
                    let row = layout.decode(buf);
                    buf.clear();
                    self.overflow = false;
                    row
                }
            };
            if row.is_empty()
                || row.iter().any(|(_, v)| !v.is_finite())
                || row.iter().map(|(k, _)| k).collect::<HashSet<_>>().len() != row.len()
                || self.names.len() + row.iter().filter(|(k, _)| !self.names.contains(k)).count()
                    > LIMIT
            {
                emit(Diagnostic(CodecError::InvalidFrame));
                continue;
            }
            for (k, _) in &row {
                if !self.names.contains(k) {
                    self.names.insert(k.clone());
                }
            }
            emit(Line {
                fields: row,
                text: vec![],
            });
        }
    }
}
fn channel(i: usize) -> String {
    format!("CH{}", i + 1)
}
fn number(s: &str) -> Option<f64> {
    let raw = s.strip_prefix(['+', '-']).unwrap_or(s);
    let radix = match raw.as_bytes() {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'b' | b'B', ..] => 2,
        _ => return s.parse::<f64>().ok().filter(|v| v.is_finite()),
    };
    let mag = u64::from_str_radix(&raw[2..], radix).ok()? as f64;
    Some(if s.starts_with('-') { -mag } else { mag })
}
fn text(mut s: &str) -> Option<Row> {
    let space = [' ', '\t'];
    let mut row = vec![];
    let mut labeled = 0;
    let mut prefix = false;
    s = s.trim_matches(space);
    while !s.is_empty() {
        if row.len() == LIMIT {
            return None;
        }
        let end = s.find([' ', '\t', ',', ';', ':', '=']).unwrap_or(s.len());
        let first = &s[..end];
        if first.is_empty() {
            return None;
        }
        let rest = s[end..].trim_start_matches(space);
        let (name, val) = if let Some(rest) = rest.strip_prefix([':', '=']) {
            if first.len() > 128
                || !first.starts_with(|c: char| c.is_alphabetic() || c == '_')
                || !first
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_.-".contains(c))
            {
                return None;
            }
            let rest = rest.trim_start_matches(space);
            let n = rest.find([' ', '\t', ',', ';']).unwrap_or(rest.len());
            s = &rest[n..];
            labeled += 1;
            prefix = row.is_empty();
            (first.to_owned(), number(&rest[..n])?)
        } else {
            s = &s[end..];
            (channel(row.len()), number(first)?)
        };
        row.push((name, val));
        s = s.trim_start_matches(space);
        if let Some(rest) = s.strip_prefix([',', ';']) {
            s = rest.trim_start_matches(space);
            if s.is_empty() {
                return None;
            }
        }
    }
    if labeled != 0 && labeled != row.len() {
        if labeled != 1 || !prefix {
            return None;
        }
        row[0].0 = channel(0);
    }
    Some(row)
}
fn captures(re: &Regex, s: &str) -> Option<Row> {
    let mut row = vec![];
    if re.captures_len() == 1 {
        for m in re.find_iter(s) {
            if row.len() == LIMIT {
                return None;
            }
            row.push((channel(row.len()), number(m.as_str())?))
        }
    } else {
        let caps = re.captures(s)?;
        for (i, name) in re.capture_names().skip(1).enumerate() {
            if let Some(m) = caps.get(i + 1) {
                row.push((
                    name.map_or_else(|| channel(i), str::to_owned),
                    number(m.as_str())?,
                ))
            }
        }
    }
    (!row.is_empty()).then_some(row)
}
