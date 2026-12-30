//! One COBS/SLIP frame carries exactly one MessagePack container or a TLV list.
//! Buffers belong to the enclosing Wave decoder so CSV cutover sees partial frames.
use super::{CodecError, LIMIT, NATIVE_FRAME, StructuredEvent};
use payload::Value;
use schema::Schema;

mod payload;
mod schema;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum Framing {
    Cobs,
    Slip,
}

pub(super) struct Decoder {
    framing: Framing,
    schema: Schema,
    // Indexed by derived output. Only a successfully decoded frame advances history.
    previous: [Option<f64>; LIMIT],
}

impl Decoder {
    pub(super) fn new(framing: &str, mapping: &str) -> Result<Self, CodecError> {
        Ok(Self {
            framing: match framing {
                "cobs" => Framing::Cobs,
                "slip" => Framing::Slip,
                _ => return Err(CodecError::InvalidField),
            },
            schema: Schema::parse(mapping).ok_or(CodecError::InvalidField)?,
            previous: [None; LIMIT],
        })
    }

    pub(super) fn numeric_order(&self) -> Vec<String> {
        self.schema
            .sources
            .iter()
            .filter(|field| field.kind.numeric())
            .map(|field| field.name.clone())
            .chain(self.schema.derived.iter().map(|field| field.name.clone()))
            .collect()
    }

    pub(super) fn reset(&mut self) {
        self.previous.fill(None);
    }

    pub(super) fn push(
        &mut self,
        b: u8,
        pending: &mut Vec<u8>,
        overflow: &mut bool,
    ) -> Option<StructuredEvent> {
        let end = match self.framing {
            Framing::Cobs => 0,
            Framing::Slip => 0xc0,
        };
        if b != end {
            if pending.len() < NATIVE_FRAME.max_frame_bytes - 1 {
                pending.push(b);
            } else {
                *overflow = true;
            }
            return None;
        }
        // Idle separators (including SLIP's optional leading END) are not samples.
        if pending.is_empty() {
            return None;
        }
        let event = if std::mem::take(overflow) {
            Err(CodecError::FrameTooLong)
        } else {
            let decoded = match self.framing {
                Framing::Cobs => cobs(pending),
                Framing::Slip => slip(pending),
            };
            decoded
                .and_then(|bytes| self.decode(bytes))
                .ok_or(CodecError::InvalidFrame)
        };
        pending.clear();
        Some(event.unwrap_or_else(|err| {
            self.reset();
            StructuredEvent::Diagnostic(err)
        }))
    }

    fn decode(&mut self, bytes: &[u8]) -> Option<StructuredEvent> {
        let values = payload::decode(&self.schema, bytes)?;
        let mut fields = Vec::new();
        let mut text = Vec::new();
        for (source, value) in self.schema.sources.iter().zip(values.iter()) {
            match value {
                Value::Missing => {}
                Value::Number(v) => fields.push((source.name.clone(), *v)),
                Value::Text(v) => text.push((source.name.clone(), (*v).to_owned())),
                Value::Bytes(v) => {
                    use std::fmt::Write;
                    let mut hex = String::with_capacity(v.len() * 2);
                    for b in *v {
                        write!(hex, "{b:02X}").ok()?;
                    }
                    text.push((source.name.clone(), hex));
                }
            }
        }
        for (index, output) in self.schema.derived.iter().enumerate() {
            let current = match values[output.source] {
                Value::Number(v) => Some(v * output.gain + output.offset).filter(|v| v.is_finite()),
                _ => None,
            };
            // Missing/overflowed inputs break the difference chain without losing raw fields.
            let previous = std::mem::replace(&mut self.previous[index], current);
            let value = if output.diff {
                current.zip(previous).map(|(a, b)| a - b)
            } else {
                current
            };
            if let Some(value) = value.filter(|v| v.is_finite()) {
                fields.push((output.name.clone(), value));
            }
        }
        Some(StructuredEvent::Line { fields, text })
    }
}

// The output cursor never overtakes the unread encoded bytes.
fn cobs(data: &mut [u8]) -> Option<&[u8]> {
    let (mut read, mut written) = (0, 0);
    while read < data.len() {
        let code = data[read];
        read += 1;
        let end = read + usize::from(code.checked_sub(1)?);
        if end > data.len() {
            return None;
        }
        data.copy_within(read..end, written);
        written += end - read;
        read = end;
        if code != 0xff && read < data.len() {
            data[written] = 0;
            written += 1;
        }
    }
    Some(&data[..written])
}

fn slip(data: &mut [u8]) -> Option<&[u8]> {
    let (mut read, mut written) = (0, 0);
    while read < data.len() {
        let b = data[read];
        read += 1;
        data[written] = if b == 0xdb {
            let escape = *data.get(read)?;
            read += 1;
            match escape {
                0xdc => 0xc0,
                0xdd => 0xdb,
                _ => return None,
            }
        } else {
            b
        };
        written += 1;
    }
    Some(&data[..written])
}
