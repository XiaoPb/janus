//! Display-only formatting of incoming MQTT payloads. The original bytes
//! remain the source for recording, export, and copy.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::Value;
use std::{fmt::Write, io::Cursor};

use super::TerminalEncoding;

const STRUCTURED_LIMIT: usize = 8 * 1024;
const DEPTH_LIMIT: usize = 32;
const PREVIEW_CHARS: usize = 320;
const PREVIEW_LINES: usize = 8;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Format {
    #[default]
    Plaintext,
    Json,
    Base64,
    Hex,
    Cbor,
    MsgPack,
}

impl Format {
    pub(super) const ALL: [Self; 6] = [
        Self::Plaintext,
        Self::Json,
        Self::Base64,
        Self::Hex,
        Self::Cbor,
        Self::MsgPack,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Plaintext => "Plaintext",
            Self::Json => "JSON",
            Self::Base64 => "Base64",
            Self::Hex => "Hex",
            Self::Cbor => "CBOR",
            Self::MsgPack => "MsgPack",
        }
    }

    pub(super) fn preview(self, bytes: &[u8], encoding: TerminalEncoding) -> String {
        if self == Self::Json {
            return full_json(bytes).unwrap_or_else(|| hex_preview(bytes));
        }
        let shown = &bytes[..bytes.len().min(STRUCTURED_LIMIT)];
        // Never parse or imply validity of truncated structured messages.
        let value = match self {
            Self::Plaintext => encoding
                .codec()
                .decode_without_bom_handling_and_without_replacement(shown)
                .map(|s| s.into_owned()),
            Self::Base64 => Some(STANDARD.encode(shown)),
            Self::Cbor | Self::MsgPack if shown.len() == bytes.len() => self
                .structured(shown)
                .and_then(|value| serde_json::to_string_pretty(&value).ok()),
            _ => None,
        };
        match value {
            Some(value) => truncate(&value, shown.len() != bytes.len()),
            None => hex_preview(bytes),
        }
    }

    fn structured(self, data: &[u8]) -> Option<Value> {
        match self {
            Self::Cbor => {
                let mut data = data;
                let value =
                    ciborium::de::from_reader_with_recursion_limit(&mut data, DEPTH_LIMIT).ok()?;
                data.is_empty().then_some(value)
            }
            Self::MsgPack => {
                let mut reader = Cursor::new(data);
                let mut decoder = rmp_serde::Deserializer::new(&mut reader);
                decoder.set_max_depth(DEPTH_LIMIT);
                let value = Value::deserialize(&mut decoder).ok()?;
                (reader.position() as usize == data.len()).then_some(value)
            }
            _ => None,
        }
    }
}

/// Format checked JSON without converting it to a map. Preserve field order,
/// repeated keys, number spelling, escapes and every byte inside strings.
pub(super) fn full_json(bytes: &[u8]) -> Option<String> {
    let input = std::str::from_utf8(bytes).ok()?;
    serde_json::from_str::<serde::de::IgnoredAny>(input).ok()?;
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut after_open = false;
    // For very large messages omit indentation, not values or line breaks:
    // a peer-controlled narrow array cannot multiply memory by nesting depth.
    let stride = if input.len() <= 16 * 1024 { 2 } else { 0 };
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', depth.min(24) * stride));
    };
    for c in input.chars() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        if matches!(c, ']' | '}') {
            depth -= 1; // Validated JSON has balanced containers.
            if !after_open {
                line(&mut out, depth);
            }
            after_open = false;
            out.push(c);
            continue;
        }
        if after_open {
            line(&mut out, depth);
            after_open = false;
        }
        out.push(c);
        match c {
            '"' => in_string = true,
            '[' | '{' => {
                depth += 1;
                after_open = true;
            }
            ',' => line(&mut out, depth),
            ':' => out.push(' '),
            _ => {}
        }
    }
    Some(out)
}

/// Soft-wrap enormous lines into short pieces without dropping characters.
/// Empty lines receive their own row; the original formatted text is retained.
pub(super) fn layout_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    const CHARS_PER_CHUNK: usize = 96;
    let mut ranges = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let mut piece = 0;
        for (count, (offset, _)) in content.char_indices().enumerate() {
            if count != 0 && count % CHARS_PER_CHUNK == 0 {
                ranges.push(start + piece..start + offset);
                piece = offset;
            }
        }
        ranges.push(start + piece..start + content.len());
        start += line.len();
    }
    ranges
}

fn truncate(value: &str, mut lost: bool) -> String {
    let mut out = String::with_capacity(PREVIEW_CHARS);
    let mut lines = 1;
    for (index, ch) in value.chars().enumerate() {
        if index == PREVIEW_CHARS || ch == '\n' && lines == PREVIEW_LINES {
            lost = true;
            break;
        }
        lines += usize::from(ch == '\n');
        out.push(ch);
    }
    if lost {
        out.push('…');
    }
    out
}

fn hex_preview(bytes: &[u8]) -> String {
    let max = PREVIEW_CHARS / 3;
    let mut out = String::with_capacity(PREVIEW_CHARS);
    for (i, b) in bytes.iter().take(max).enumerate() {
        if i != 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02X}");
    }
    if bytes.len() > max {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mqtt_received_formats_render_wire_bytes_without_changing_them() {
        let text = TerminalEncoding::default();
        let data = br#"{"ok":true,"rx":42}"#;
        let expected = "{\n  \"ok\": true,\n  \"rx\": 42\n}";
        assert_eq!(Format::Plaintext.preview(data, text).as_bytes(), data);
        assert_eq!(Format::Json.preview(data, text), expected);
        assert_eq!(full_json(data).as_deref(), Some(expected));
        assert_eq!(Format::Hex.preview(&[0xab, 0xcd], text), "AB CD");
        assert_eq!(Format::Base64.preview(b"test", text), "dGVzdA==");
        // Real wire fixtures, independent of serde_json's private Number
        // serialization when arbitrary_precision is enabled by another crate.
        let mut cbor = vec![0xa2, 0x62, b'o', b'k', 0xf5, 0x62, b'r', b'x', 0x18, 42];
        let msg_pack = vec![0x82, 0xa2, b'o', b'k', 0xc3, 0xa2, b'r', b'x', 42];
        assert_eq!(Format::Cbor.preview(&cbor, text), expected);
        assert_eq!(Format::MsgPack.preview(&msg_pack, text), expected);
        cbor.push(255);
        assert!(Format::Cbor.preview(&cbor, text).ends_with(" FF"));
        let mut msg_extra = msg_pack;
        msg_extra.push(0xc0);
        assert!(Format::MsgPack.preview(&msg_extra, text).ends_with(" C0"));
    }

    #[test]
    fn mqtt_binary_wire_numbers_remain_scalars() {
        let encoding = TerminalEncoding::default();
        // Three values: -33, 1.5 (IEEE754 f32), and u64::MAX.
        let cbor = [
            0x83, 0x38, 0x20, 0xfa, 0x3f, 0xc0, 0, 0, 0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff,
        ];
        let msg_pack = [
            0x93, 0xd0, 0xdf, 0xca, 0x3f, 0xc0, 0, 0, 0xcf, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff,
        ];
        let expected = "[\n  -33,\n  1.5,\n  18446744073709551615\n]";
        assert_eq!(Format::Cbor.preview(&cbor, encoding), expected);
        assert_eq!(Format::MsgPack.preview(&msg_pack, encoding), expected);
    }

    #[test]
    fn mqtt_json_keeps_complete_long_body_and_field_order() {
        let long = "波形🚦".repeat(1500);
        let wire = format!(
            r#"{{"z":[0,1,2,3,4,5,6,7,8,9,10,11],"same":1,"same":2,"long":"{long}","tail":"received"}} "#
        );
        let shown = Format::Json.preview(wire.as_bytes(), TerminalEncoding::default());
        assert!(shown.contains("\"tail\": \"received\""));
        assert!(shown.contains(&long));
        assert!(shown.starts_with("{\n  \"z\": ["));
        assert_eq!(shown.matches("\"same\"").count(), 2);
        assert!(shown.lines().count() > 12);
        assert!(!shown.ends_with('…'));
    }

    #[test]
    fn mqtt_large_json_layout_does_not_drop_unicode_or_tail() {
        let huge = format!("{}\n\nEND", "界🚦".repeat(600));
        let ranges = layout_ranges(&huge);
        assert_eq!(&huge[ranges.last().unwrap().clone()], "END");
        assert!(ranges.iter().any(|range| range.is_empty()));
        assert!(ranges.iter().all(|r| huge[r.clone()].chars().count() <= 96));
        assert_eq!(
            ranges.iter().map(|r| &huge[r.clone()]).collect::<String>(),
            huge.replace('\n', "")
        );
    }

    #[test]
    fn mqtt_received_preview_is_bounded_and_invalid_structures_use_hex() {
        let text = TerminalEncoding::default();
        assert_eq!(Format::Json.preview(b"x", text), "78");
        assert_eq!(Format::Cbor.preview(&[0xff], text), "FF");
        assert_eq!(Format::MsgPack.preview(&[0xc1], text), "C1");
        let too_large = vec![b'x'; STRUCTURED_LIMIT + 1];
        for format in Format::ALL {
            let output = format.preview(&too_large, text);
            assert!(output.ends_with('…'));
            assert!(output.chars().count() <= PREVIEW_CHARS + 1);
        }
        let nested_msg_pack = [vec![0x91; DEPTH_LIMIT + 1], vec![0xc0]].concat();
        assert!(
            Format::MsgPack
                .preview(&nested_msg_pack, text)
                .starts_with("91 91")
        );
        let nested_cbor = [vec![0x81; DEPTH_LIMIT + 1], vec![0xf6]].concat();
        assert!(
            Format::Cbor
                .preview(&nested_cbor, text)
                .starts_with("81 81")
        );
    }
}
