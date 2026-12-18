use crate::{
    Codec, CodecError, DecodeEvent, ProtocolDescriptor, TextCodec, plain_text::MAX_PENDING_BYTES,
};
use serde_json::Value;

pub const JSON_LINES_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "json-lines",
    version: 1,
    name: "JSON Lines",
    max_frame_bytes: MAX_PENDING_BYTES,
};

/// One numeric channel per binding. Use RFC 6901 pointers, not JSONPath expressions.
/// A missing path or malformed document is InvalidField; numbers in strings are rejected.
pub struct JsonLines {
    lines: TextCodec,
    pointer: String,
    channel: String,
}

impl JsonLines {
    pub fn new(pointer: &str, channel: &str) -> Result<Self, CodecError> {
        if pointer.len() > 1024
            || (!pointer.is_empty() && !pointer.starts_with('/'))
            || pointer
                .split('~')
                .skip(1)
                .any(|tail| !tail.starts_with(['0', '1']))
            || channel.len() > 128
            || channel.trim().is_empty()
            || channel.chars().any(char::is_control)
        {
            return Err(CodecError::InvalidField);
        }
        Ok(Self {
            lines: TextCodec::default(),
            pointer: pointer.into(),
            channel: channel.into(),
        })
    }
}

fn parse(bytes: &[u8]) -> Result<Value, CodecError> {
    let line = std::str::from_utf8(bytes).map_err(|_| CodecError::InvalidUtf8)?;
    if line.contains('\r') {
        return Err(CodecError::InvalidField);
    }
    serde_json::from_str(line).map_err(|_| CodecError::InvalidField)
}

pub(crate) fn decode_body(body: &[u8], pointer: &str, channel: &str) -> DecodeEvent {
    let doc = match parse(body) {
        Ok(value) => value,
        Err(err) => return DecodeEvent::Diagnostic(err),
    };
    let Some(field) = doc.pointer(pointer) else {
        return DecodeEvent::Diagnostic(CodecError::InvalidField);
    };
    match field.as_f64().filter(|v| v.is_finite()) {
        Some(value) => DecodeEvent::Sample {
            channel: channel.to_owned(),
            value,
        },
        None => DecodeEvent::Diagnostic(CodecError::InvalidNumber),
    }
}

impl Codec for JsonLines {
    fn feed(&mut self, bytes: &[u8]) -> Vec<DecodeEvent> {
        let (pointer, channel) = (&self.pointer, &self.channel);
        self.lines
            .feed_lines(bytes, |body| decode_body(body, pointer, channel))
    }

    fn finish(&mut self) -> Option<DecodeEvent> {
        self.lines.finish()
    }

    fn encode(&self, command: &str) -> Result<Vec<u8>, CodecError> {
        let bytes = self.lines.encode(command)?;
        parse(command.trim_end_matches(['\r', '\n']).as_bytes())?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CodecError::*;
    use DecodeEvent::{Diagnostic, Sample};

    #[test]
    fn fragmented_json_and_recovery() {
        let mut stream = JsonLines::new("/a~1b/0/~0", "temp").unwrap();
        let valid = b"{\"a/b\":[{\"~\":-1.5}]}\r\n";
        let sample = Sample {
            channel: "temp".into(),
            value: -1.5,
        };
        for split in 0..valid.len() {
            assert!(stream.feed(&valid[..split]).is_empty());
            assert_eq!(stream.feed(&valid[split..]), std::slice::from_ref(&sample));
        }
        assert_eq!(
            stream.feed(b"\xff\n{\n{}\n{\"a/b\":[{\"~\":\"2\"}]}\n"),
            [
                Diagnostic(InvalidUtf8),
                Diagnostic(InvalidField),
                Diagnostic(InvalidField),
                Diagnostic(InvalidNumber)
            ]
        );
        assert_eq!(
            stream.feed(&vec![b' '; MAX_PENDING_BYTES + 1]),
            [Diagnostic(FrameTooLong)]
        );
        assert!(stream.feed(valid).is_empty());
        assert_eq!(stream.feed(valid), [sample]);
        assert!(stream.feed(b"{").is_empty());
        assert_eq!(stream.finish(), Some(Diagnostic(IncompleteFrame)));
        assert_eq!(stream.finish(), None);
    }

    #[test]
    fn validate_mapping_and_commands() {
        for path in ["key", "/~", "/~2"] {
            assert!(JsonLines::new(path, "v").is_err());
        }
        assert!(JsonLines::new("/x", " ").is_err());
        let mut root = JsonLines::new("", "v").unwrap();
        assert_eq!(root.encode("{}").unwrap(), b"{}\n");
        assert_eq!(root.encode("not json"), Err(InvalidField));
        assert_eq!(root.encode("{}\n[]"), Err(MultipleCommands));
        assert_eq!(
            root.feed(b"42\n"),
            [Sample {
                channel: "v".into(),
                value: 42.0
            }]
        );
    }
}
