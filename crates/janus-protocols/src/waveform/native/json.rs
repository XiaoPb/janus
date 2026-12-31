//! Strict, one-document JSON mapping. The enclosing frame limits allocation
//! and serde's usual recursion limit is retained. Unmapped data is ignored,
//! but duplicate keys and a malformed document are never ambiguous samples.
use super::{
    LIMIT,
    payload::{Value, Values},
    schema::{Key, Kind, Schema},
};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Number, Value as JsonValue};
use std::fmt;

struct Unique(JsonValue);

// With arbitrary_precision, serde_json delivers decimal tokens as a
// single-entry map. A real JSON key can have exactly the same spelling,
// even after unescaping. Request an option so a real MapKey visits Some
// while the synthetic number key forwards directly to the string visitor.
enum Member {
    Key(String),
    Decimal,
}

impl<'de> Deserialize<'de> for Member {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct MemberVisitor;

        impl<'de> Visitor<'de> for MemberVisitor {
            type Value = Member;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object key or a decimal token")
            }

            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Member, D::Error> {
                String::deserialize(d).map(Member::Key)
            }

            fn visit_borrowed_str<E: de::Error>(self, key: &'de str) -> Result<Member, E> {
                match key {
                    "$serde_json::private::Number" => Ok(Member::Decimal),
                    _ => Err(E::custom("unexpected JSON token")),
                }
            }
        }

        d.deserialize_option(MemberVisitor)
    }
}

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value with unique object keys")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
        Ok(Unique(JsonValue::Null))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
        Ok(Unique(JsonValue::Bool(v)))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
        Ok(Unique(JsonValue::Number(v.into())))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
        Ok(Unique(JsonValue::Number(v.into())))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Unique, E> {
        let n = Number::from_f64(v).ok_or_else(|| E::custom("non-finite number"))?;
        Ok(Unique(JsonValue::Number(n)))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
        self.visit_string(v.to_owned())
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Unique, E> {
        Ok(Unique(JsonValue::String(v)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        let mut values = Vec::new();
        while let Some(Unique(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Unique(JsonValue::Array(values)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
        let mut values = Map::new();
        while let Some(member) = map.next_key::<Member>()? {
            let Member::Key(key) = member else {
                let token = map.next_value::<String>()?;
                if !values.is_empty() || map.next_key::<Member>()?.is_some() {
                    return Err(de::Error::custom("invalid decimal token"));
                }
                return self.visit_f64(token.parse().map_err(de::Error::custom)?);
            };
            let Unique(value) = map.next_value()?;
            if values.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate object key"));
            }
        }
        Ok(Unique(JsonValue::Object(values)))
    }
}

// serde_json can represent an integer token beyond u64/i64 as a rounded
// double. Reject such literals before deserializing, rather than confusing
// them with an explicit floating-point literal. serde handles the actual
// JSON grammar and the Unicode/string escapes; this scan only checks the
// range of unquoted integer tokens.
fn integer_lexemes_fit(input: &[u8]) -> bool {
    let mut i = 0;
    while i < input.len() {
        match input[i] {
            b'"' => {
                i += 1;
                while i < input.len() {
                    let byte = input[i];
                    i += 1;
                    if byte == b'"' {
                        break;
                    }
                    if byte == b'\\' && i < input.len() {
                        i += 1;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < input.len()
                    && matches!(input[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    i += 1;
                }
                let token = &input[start..i];
                if !token.iter().any(|b| matches!(*b, b'.' | b'e' | b'E')) {
                    let Ok(s) = std::str::from_utf8(token) else {
                        return false;
                    };
                    if s.parse::<i64>().is_err() && s.parse::<u64>().is_err() {
                        return false;
                    }
                }
            }
            _ => i += 1,
        }
    }
    true
}

pub(super) fn parse(input: &[u8]) -> Option<JsonValue> {
    if !integer_lexemes_fit(input) {
        return None;
    }
    serde_json::from_slice::<Unique>(input).ok().map(|v| v.0)
}

fn numeric(value: &JsonValue) -> Option<f64> {
    let JsonValue::Number(n) = value else {
        return None;
    };
    // Same exact-integer contract as the native MessagePack and TLV path.
    if let Some(i) = n
        .as_i64()
        .map(i128::from)
        .or_else(|| n.as_u64().map(i128::from))
    {
        let f = i as f64;
        return (f as i128 == i).then_some(f);
    }
    n.as_f64().filter(|v| v.is_finite())
}

pub(super) fn values<'a>(schema: &Schema, doc: &'a JsonValue) -> Option<Values<'a>> {
    let mut values = [Value::Missing; LIMIT];
    for (index, source) in schema.sources.iter().enumerate() {
        let Key::Pointer(pointer) = &source.key else {
            return None;
        };
        let Some(selected) = doc.pointer(pointer) else {
            continue;
        };
        if selected.is_null() {
            continue;
        }
        values[index] = match source.kind {
            Kind::Number => Value::Number(numeric(selected)?),
            Kind::Text => Value::Text(selected.as_str()?),
            _ => return None,
        };
    }
    Some(values)
}
