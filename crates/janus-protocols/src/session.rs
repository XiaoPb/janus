//! Stateless built-in catalog for L2. Open one session per binding revision;
//! finish and discard it at EOF, a transport gap, or a configuration change.
//! Binary RPC never enters the text codec or numeric sample pipeline.
use crate::{
    Codec, CodecError, PLAIN_TEXT_V1, ProtocolDescriptor, TextCodec,
    json_lines::{JSON_LINES_V1, JsonLines},
    rpc::RpcDecoder,
};

pub const RPC_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "rpc",
    version: 1,
    name: "RPC framing",
    // Two header bytes, length byte, body, checksum. TX has a separate limit.
    max_frame_bytes: u8::MAX as usize + 4,
};

pub struct NumericMapping<'a> {
    pub pointer: &'a str,
    pub channel: &'a str,
}

pub enum Session {
    Lines(Box<dyn Codec>),
    Rpc(RpcDecoder),
}

pub struct SessionRegistry;

impl SessionRegistry {
    pub const DESCRIPTORS: &'static [ProtocolDescriptor] = &[PLAIN_TEXT_V1, JSON_LINES_V1, RPC_V1];

    /// No implicit version downgrade or guessed channel. A mapping is required
    /// for JSON Lines and rejected by the two codecs without field selection.
    pub fn open(
        id: &str,
        version: u16,
        mapping: Option<NumericMapping<'_>>,
    ) -> Result<Session, CodecError> {
        let descriptor = Self::DESCRIPTORS
            .iter()
            .find(|d| d.id == id && d.version == version)
            .ok_or(CodecError::UnknownProtocol)?;
        match (*descriptor, mapping) {
            (PLAIN_TEXT_V1, None) => Ok(Session::Lines(Box::<TextCodec>::default())),
            (JSON_LINES_V1, Some(m)) => Ok(Session::Lines(Box::new(JsonLines::new(
                m.pointer, m.channel,
            )?))),
            (RPC_V1, None) => Ok(Session::Rpc(RpcDecoder::default())),
            _ => Err(CodecError::InvalidField),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodeEvent::Sample, rpc::RpcFrame};

    #[test]
    fn bindings_never_share_partial_bytes_or_paths() {
        let open = |pointer, channel| {
            let Session::Lines(codec) =
                SessionRegistry::open("json-lines", 1, Some(NumericMapping { pointer, channel }))
                    .unwrap()
            else {
                panic!()
            };
            codec
        };
        let mut a = open("/x", "left");
        let mut b = open("/y", "right");
        assert!(a.feed(b"{\"x\":").is_empty());
        assert_eq!(
            b.feed(b"{\"x\":0,\"y\":2}\n"),
            [Sample {
                channel: "right".into(),
                value: 2.0
            }]
        );
        assert_eq!(
            a.feed(b"1}\n"),
            [Sample {
                channel: "left".into(),
                value: 1.0
            }]
        );
    }

    #[test]
    fn exact_identity_and_typed_rpc() {
        assert!(matches!(
            SessionRegistry::open("rpc", 2, None),
            Err(CodecError::UnknownProtocol)
        ));
        assert!(matches!(
            SessionRegistry::open("json-lines", 1, None),
            Err(CodecError::InvalidField)
        ));
        assert!(matches!(
            SessionRegistry::open(
                "plain-text",
                1,
                Some(NumericMapping {
                    pointer: "",
                    channel: "v"
                })
            ),
            Err(CodecError::InvalidField)
        ));
        let Session::Lines(mut text) = SessionRegistry::open("plain-text", 1, None).unwrap() else {
            panic!()
        };
        assert_eq!(
            text.feed(b"x=1\n"),
            [Sample {
                channel: "x".into(),
                value: 1.0
            }]
        );
        let Session::Rpc(mut rpc) = SessionRegistry::open("rpc", 1, None).unwrap() else {
            panic!()
        };
        let frame = RpcFrame::command(b"k", None, None, b"\xff\n").unwrap();
        assert_eq!(rpc.feed(&frame.encode().unwrap()), [Ok(frame)]);
    }
}
