//! Flat, explicit mappings only. No recursive walk, implicit type coercion or
//! allocation from a wire length. Validate the whole packet before publishing.
use super::{
    LIMIT,
    schema::{Key, Kind, Payload, Schema},
};

#[derive(Clone, Copy)]
pub(super) enum Value<'a> {
    Missing,
    Number(f64),
    Text(&'a str),
    Bytes(&'a [u8]),
}

pub(super) type Values<'a> = [Value<'a>; LIMIT];

pub(super) fn decode<'a>(schema: &Schema, mut input: &'a [u8]) -> Option<Values<'a>> {
    let mut values = [Value::Missing; LIMIT];
    let mut seen = [false; LIMIT];
    match schema.payload {
        Payload::Json => return None,
        Payload::MessagePack => {
            let marker = input.split_off_first()?;
            let (array, count) = match marker {
                0x80..=0x8f => (false, usize::from(marker & 15)),
                0x90..=0x9f => (true, usize::from(marker & 15)),
                0xdc..=0xdf => (
                    *marker < 0xde,
                    length(&mut input, if marker & 1 == 0 { 2 } else { 4 })?,
                ),
                _ => return None,
            };
            if count > schema.sources.len()
                || array != matches!(schema.sources[0].key, Key::Index(_))
            {
                return None;
            }
            for i in 0..count {
                let slot = if array {
                    i
                } else {
                    let marker = *input.split_off_first()?;
                    let key = string(marker, &mut input)?;
                    schema
                        .sources
                        .iter()
                        .position(|s| matches!(&s.key, Key::Name(k) if k == key))?
                };
                // Duplicate nil keys are duplicates too.
                if std::mem::replace(&mut seen[slot], true) {
                    return None;
                }
                values[slot] = msgpack_value(&mut input, schema.sources[slot].kind)?;
            }
        }
        Payload::Tlv { little } => {
            if input.is_empty() {
                return None;
            }
            while !input.is_empty() {
                let tag = *input.split_off_first()?;
                let len = usize::from(*input.split_off_first()?);
                let slot = schema.sources.iter().position(|s| s.key == Key::Tag(tag))?;
                if std::mem::replace(&mut seen[slot], true) {
                    return None;
                }
                let bytes = input.split_off(..len)?;
                values[slot] = match schema.sources[slot].kind {
                    Kind::Text => Value::Text(std::str::from_utf8(bytes).ok()?),
                    Kind::Bytes => Value::Bytes(bytes),
                    kind => number(bytes, kind, little)?,
                };
            }
        }
    }
    input.is_empty().then_some(values)
}

fn length(input: &mut &[u8], width: usize) -> Option<usize> {
    let mut raw = [0; 4];
    raw[4 - width..].copy_from_slice(input.split_off(..width)?);
    usize::try_from(u32::from_be_bytes(raw)).ok()
}

fn string<'a>(marker: u8, input: &mut &'a [u8]) -> Option<&'a str> {
    let len = match marker {
        0xa0..=0xbf => usize::from(marker & 31),
        0xd9..=0xdb => length(input, 1 << (marker - 0xd9))?,
        _ => return None,
    };
    std::str::from_utf8(input.split_off(..len)?).ok()
}

fn msgpack_value<'a>(input: &mut &'a [u8], kind: Kind) -> Option<Value<'a>> {
    let marker = *input.split_off_first()?;
    if marker == 0xc0 {
        return Some(Value::Missing);
    }
    let (kind, width) = match (kind, marker) {
        (Kind::Text, _) => return Some(Value::Text(string(marker, input)?)),
        (Kind::Bytes, 0xc4..=0xc6) => {
            let len = length(input, 1 << (marker - 0xc4))?;
            return Some(Value::Bytes(input.split_off(..len)?));
        }
        (Kind::Number, 0x00..=0x7f | 0xe0..=0xff) => {
            return Some(Value::Number(f64::from(marker as i8)));
        }
        (Kind::Number, 0xca..=0xcb) => {
            let width = 4 << (marker - 0xca);
            (Kind::Float(width), width)
        }
        (Kind::Number, 0xcc..=0xcf) => {
            let width = 1 << (marker - 0xcc);
            (Kind::Unsigned(width), width)
        }
        (Kind::Number, 0xd0..=0xd3) => {
            let width = 1 << (marker - 0xd0);
            (Kind::Signed(width), width)
        }
        _ => return None,
    };
    number(input.split_off(..width)?, kind, false)
}

fn number(bytes: &[u8], kind: Kind, little: bool) -> Option<Value<'static>> {
    let width = match kind {
        Kind::Signed(n) | Kind::Unsigned(n) | Kind::Float(n) if n == bytes.len() => n,
        _ => return None,
    };
    let mut raw = [0; 8];
    raw[..width].copy_from_slice(bytes);
    if !little {
        raw[..width].reverse();
    }
    let bits = u64::from_le_bytes(raw);
    let v = match kind {
        Kind::Float(4) => f64::from(f32::from_bits(bits as u32)),
        Kind::Float(8) => f64::from_bits(bits),
        Kind::Signed(_) | Kind::Unsigned(_) => {
            let n = if matches!(kind, Kind::Signed(_)) {
                let shift = 64 - width * 8;
                i128::from(((bits << shift) as i64) >> shift)
            } else {
                i128::from(bits)
            };
            // Round-trip in a wider integer so saturating float casts cannot hide lost bits.
            let converted = n as f64;
            if converted as i128 != n {
                return None;
            }
            converted
        }
        _ => return None,
    };
    v.is_finite().then_some(Value::Number(v))
}
