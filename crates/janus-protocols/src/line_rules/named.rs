use super::{
    LineEvent, LineKind, MAX_COLUMNS, MAX_NAME_BYTES, MAX_SCHEMA_BYTES, Mapping, NamedField,
};
use crate::CodecError;
use std::collections::{HashMap, HashSet};

pub(super) struct Named {
    lookup: HashMap<String, usize>,
    fields: Vec<Vec<Mapping>>,
}

fn key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')
}

fn key_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

impl Named {
    pub(super) fn new(fields: Vec<NamedField>) -> Result<Self, CodecError> {
        let invalid = CodecError::InvalidField;
        if fields.is_empty() || fields.len() > MAX_COLUMNS {
            return Err(invalid);
        }
        let mut lookup = HashMap::new();
        let mut known_aliases = HashSet::new();
        let mut byte_count = 0;
        let mut slot_count = 0;
        let mut projections = Vec::with_capacity(fields.len());
        for field in fields {
            let key = field.key.as_str();
            let alias = field.alias.trim();
            if key.len() > MAX_NAME_BYTES
                || !key.bytes().next().is_some_and(key_start)
                || !key.bytes().all(key_char)
                || alias.is_empty()
                || field.alias.len() > MAX_NAME_BYTES
                || alias.chars().any(char::is_control)
                || !(1..=MAX_COLUMNS).contains(&field.count)
                || lookup
                    .insert(field.key.clone(), projections.len())
                    .is_some()
            {
                return Err(invalid);
            }
            slot_count += field.count;
            byte_count += key.len();
            if slot_count > MAX_COLUMNS {
                return Err(invalid);
            }
            let mut field_projections = Vec::with_capacity(field.count);
            for index in 0..field.count {
                let alias = if field.count == 1 {
                    alias.to_owned()
                } else {
                    format!("{alias}_ch{index}")
                };
                byte_count += alias.len();
                if alias.len() > MAX_NAME_BYTES
                    || byte_count > MAX_SCHEMA_BYTES
                    || !known_aliases.insert(alias.clone())
                {
                    return Err(invalid);
                }
                field_projections.push(Mapping {
                    index,
                    alias,
                    kind: field.kind,
                });
            }
            projections.push(field_projections);
        }
        Ok(Self {
            lookup,
            fields: projections,
        })
    }

    pub(super) fn numeric_order(&self) -> Vec<String> {
        self.fields
            .iter()
            .flatten()
            .filter(|field| field.kind == LineKind::Number)
            .map(|field| field.alias.clone())
            .collect()
    }

    /// First find key boundaries without interpreting any unconfigured value.
    /// Then project in schema order, so source order and missing keys do not
    /// change channel identity.
    pub(super) fn decode(&self, line: &str) -> Result<Option<Vec<LineEvent>>, CodecError> {
        let mut boundaries = headers(line);
        let Some(first) = boundaries.next() else {
            return Ok(None);
        };
        if !line[..first.0].trim().is_empty() {
            return Ok(None);
        }
        let mut prev = first;
        let mut values = vec![None; self.fields.len()];
        for (i, next) in boundaries.map(Some).chain([None]).enumerate() {
            if i == MAX_COLUMNS {
                return Err(CodecError::InvalidField);
            }
            if let Some(&index) = self.lookup.get(prev.1) {
                let raw = line[prev.2..next.map_or(line.len(), |header| header.0)].trim();
                if values[index].replace(raw).is_some() {
                    return Err(CodecError::InvalidField);
                }
            }
            if let Some(header) = next {
                prev = header;
            }
        }
        if !values.iter().any(Option::is_some) {
            return Ok(None);
        }
        let mut result = Vec::new();
        for (slots, raw) in self.fields.iter().zip(values) {
            let Some(raw) = raw else { continue };
            // The last comma before a key or end-of-line is a separator.
            // A trailing empty slot is unambiguous with a second comma.
            let expected = slots.len();
            let parts = raw.strip_suffix(',').unwrap_or(raw).split(',');
            let parts = parts.take(expected + 1).collect::<Vec<_>>();
            if parts.len() != expected {
                return Err(CodecError::InvalidField);
            }
            result.extend(
                slots
                    .iter()
                    .zip(parts)
                    .filter_map(|(field, raw)| field.convert(Some(raw.trim()))),
            );
        }
        Ok(Some(result))
    }
}

fn headers(line: &str) -> impl Iterator<Item = (usize, &str, usize)> {
    let bytes = line.as_bytes();
    // Advance beyond each entire candidate token, even a non-key, so a long
    // ASCII word cannot repeatedly trigger a scan of its suffix.
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() {
            let start = i;
            i += 1;
            if start != 0 && !matches!(bytes[start - 1], b' ' | b'\t' | b',') {
                continue;
            }
            let bracket = bytes[start] == b'[';
            let key = start + usize::from(bracket);
            if !bytes.get(key).copied().is_some_and(key_start) {
                continue;
            }
            let end = key + bytes[key..].iter().take_while(|&&b| key_char(b)).count();
            i = end;
            if bracket && bytes.get(i) != Some(&b']') {
                continue;
            }
            i += usize::from(bracket);
            while bytes.get(i).is_some_and(|b| matches!(b, b' ' | b'\t')) {
                i += 1;
            }
            if bytes.get(i).is_some_and(|b| matches!(b, b':' | b'=')) {
                i += 1;
                return Some((start, &line[key..end], i));
            }
            // Do not consume a next key after whitespace.
        }
        None
    })
}
