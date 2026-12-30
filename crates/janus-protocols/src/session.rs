//! Stateless built-in catalog for L2. Open one session per binding revision;
//! finish and discard it at EOF, a transport gap, or a configuration change.
//! Only explicitly selected structured protocols project binary records into numeric fields.
use crate::{
    Codec, CodecError, DecodeEvent, PLAIN_TEXT_V1, ProtocolDescriptor, TextCodec,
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

use crate::line_rules::{
    LINE_DELIMITED_V1, LINE_REGEX_V1, LineDecoder, LineEvent, LineRule, TextPayloadBase,
    payload::{Selector, is_placeholder},
};
use crate::{gh_rpc, gh3220, rpc::RpcFrame};

pub const GH_UPROTOCOL_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "gh-uprotocol",
    version: 1,
    name: "GH µProtocol",
    max_frame_bytes: 238,
};
pub const GH_RPC_V1: ProtocolDescriptor = ProtocolDescriptor {
    id: "gh-rpc",
    version: 1,
    name: "GH RPC",
    max_frame_bytes: RPC_V1.max_frame_bytes,
};

#[derive(Debug, Clone, PartialEq)]
pub enum BinaryMessage {
    UProtocol { cmd: u8, payload: Vec<u8> },
    Rpc(RpcFrame),
}

/// Passive 0x2C: keep the original bytes even for an unknown firmware layout.
/// gh_uprotocol.c:1387 and gh_drv.h:644 (Cortex-M natural alignment):
/// id + {u16, u16, u32, count:u8, slots:u8, pad[2]} + map[count].
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionInfo {
    pub payload: Vec<u8>,
}
impl FunctionInfo {
    pub fn summary(&self) -> Option<(&'static str, u8)> {
        let count = *self.payload.get(9)?;
        if self.payload.len() != 13 + usize::from(count) {
            return None;
        }
        Some((gh3220::function_name(self.payload[0])?, count))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StructuredEvent {
    Line {
        fields: Vec<(String, f64)>,
        text: Vec<(String, String)>,
    },
    Record(Vec<(String, f64)>),
    /// One complete µProtocol sample, not one plot point per channel.
    GhSample(gh3220::Sample),
    GhFunctionInfo(FunctionInfo),
    RpcSample(gh_rpc::Sample),
    /// A recognized control frame, not proof of a matched request. L2 checks correlation.
    Reply(BinaryMessage),
    Unknown(BinaryMessage),
    Unmatched,
    Diagnostic(CodecError),
}

pub enum Command<'a> {
    VersionQuery,
    Rpc(&'a RpcFrame),
    Line(&'a str),
}

/// Encoding never performs I/O, enqueues requests or changes binding state.
pub fn preview_command(
    id: &str,
    version: u16,
    command: Command<'_>,
) -> Result<Vec<u8>, CodecError> {
    match (SessionRegistry::descriptor(id, version)?, command) {
        (GH_UPROTOCOL_V1, Command::VersionQuery) => gh3220::encode_query(0x19, Some(1)),
        (GH_RPC_V1 | RPC_V1, Command::Rpc(frame)) => {
            frame.encode().map_err(|_| CodecError::InvalidField)
        }
        (PLAIN_TEXT_V1 | LINE_REGEX_V1 | LINE_DELIMITED_V1, Command::Line(text)) => {
            TextCodec::default().encode(text)
        }
        _ => Err(CodecError::InvalidField),
    }
}

pub struct TextPayloadDecoder {
    framer: TextCodec,
    selector: Selector,
    json: Option<(String, String)>,
    numeric_order: Vec<String>,
}

impl TextPayloadDecoder {
    fn feed_into(&mut self, bytes: &[u8], mut emit: impl FnMut(StructuredEvent)) {
        use StructuredEvent::*;
        for event in self
            .framer
            .feed_lines(bytes, |raw| match std::str::from_utf8(raw) {
                Ok(line) => DecodeEvent::Text(line.to_owned()),
                Err(_) => DecodeEvent::Diagnostic(CodecError::InvalidUtf8),
            })
        {
            let raw = match event {
                DecodeEvent::Text(raw) if raw.is_empty() => continue,
                DecodeEvent::Text(raw) => raw,
                DecodeEvent::Diagnostic(err) => {
                    emit(Diagnostic(err));
                    continue;
                }
                DecodeEvent::Sample { .. } => unreachable!(),
            };
            let Some(body) = self.selector.select(&raw) else {
                emit(Unmatched);
                continue;
            };
            let decoded = if let Some((pointer, channel)) = &self.json {
                crate::json_lines::decode_body(body.as_bytes(), pointer, channel)
            } else {
                match crate::decode_plain_line(body.as_bytes()) {
                    DecodeEvent::Diagnostic(CodecError::InvalidNumber)
                        if body
                            .split_once('=')
                            .is_some_and(|(_, value)| is_placeholder(value)) =>
                    {
                        emit(Line {
                            fields: vec![],
                            text: vec![],
                        });
                        continue;
                    }
                    decoded => decoded,
                }
            };
            emit(match decoded {
                DecodeEvent::Sample { channel, value } => Line {
                    fields: vec![(channel, value)],
                    text: vec![],
                },
                DecodeEvent::Text(_) => Unmatched,
                DecodeEvent::Diagnostic(err) => Diagnostic(err),
            });
        }
    }
}

pub enum StructuredDecoder {
    Wave(crate::waveform::Decoder),
    Lines(LineDecoder),
    TextPayload(TextPayloadDecoder),
    UProtocol(gh3220::Decoder),
    GhRpc(gh_rpc::GhRpcDecoder),
}

impl StructuredDecoder {
    pub fn numeric_source_order(&self) -> &[String] {
        match self {
            Self::Lines(d) => d.numeric_source_order(),
            Self::Wave(d) => d.numeric_source_order(),
            Self::TextPayload(d) => &d.numeric_order,
            _ => &[],
        }
    }
    /// Callers with large chunks should consume feed_into directly.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<StructuredEvent> {
        let mut out = Vec::new();
        self.feed_into(bytes, |event| out.push(event));
        out
    }

    pub fn feed_into(&mut self, bytes: &[u8], mut emit: impl FnMut(StructuredEvent)) {
        use StructuredEvent::*;
        // LineDecoder chunks internally and owns one output budget per call.
        let chunk_size = if matches!(self, Self::Lines(_)) {
            bytes.len().max(1)
        } else {
            1024
        };
        for chunk in bytes.chunks(chunk_size) {
            match self {
                Self::Wave(d) => d.feed_into(chunk, &mut emit),
                Self::TextPayload(d) => d.feed_into(chunk, &mut emit),
                Self::Lines(d) => {
                    for row in d.feed_rows(chunk) {
                        let mut fields = Vec::new();
                        let mut text = Vec::new();
                        let mut missing_sample = false;
                        for event in row {
                            match event {
                                LineEvent::Number { channel, value } => {
                                    fields.push((channel, value))
                                }
                                LineEvent::Text { channel, value } => text.push((channel, value)),
                                LineEvent::Diagnostic(err) => emit(Diagnostic(err)),
                                LineEvent::Unmatched => emit(Unmatched),
                                LineEvent::MissingSample => missing_sample = true,
                            }
                        }
                        if missing_sample || !fields.is_empty() || !text.is_empty() {
                            emit(Line { fields, text });
                        }
                    }
                }
                Self::UProtocol(d) => {
                    use gh3220::FrameKind::*;
                    for result in d.push_results(chunk) {
                        let frame = match result {
                            Ok(f) => f,
                            Err(e) => {
                                emit(Diagnostic(e));
                                continue;
                            }
                        };
                        if matches!(frame.kind, Other(0x2c)) {
                            emit(GhFunctionInfo(FunctionInfo {
                                payload: frame.payload,
                            }));
                            continue;
                        }
                        let msg = |cmd| BinaryMessage::UProtocol {
                            cmd,
                            payload: frame.payload,
                        };
                        match frame.kind {
                            Data => {
                                for sample in frame.records {
                                    emit(GhSample(sample));
                                }
                            }
                            Version { .. } => emit(Reply(msg(0x19))),
                            Event => emit(Reply(msg(0x16))),
                            // Forward CRC-valid envelopes for registered command
                            // families. The active transaction still verifies
                            // direction, address/count, form and status.
                            Other(
                                cmd @ (0x03
                                | 0x05
                                | 0x0c
                                | 0x10
                                | 0x12
                                | 0x13
                                | 0x17
                                | 0x1a
                                | 0x1c
                                | 0x25
                                | 0x80..=0x83
                                | 0xa0..=0xa2),
                            ) => emit(Reply(msg(cmd))),
                            Other(cmd) => emit(Unknown(msg(cmd))),
                            Malformed(_) => emit(Diagnostic(CodecError::InvalidFrame)),
                        }
                    }
                }
                Self::GhRpc(d) => {
                    for result in d.feed(chunk) {
                        match result {
                            Err(_) => emit(Diagnostic(CodecError::InvalidFrame)),
                            Ok(m) if m.is_unknown() => emit(Unknown(BinaryMessage::Rpc(m.frame))),
                            Ok(m) if m.samples.is_empty() => {
                                emit(Reply(BinaryMessage::Rpc(m.frame)))
                            }
                            Ok(m) => {
                                for sample in m.samples {
                                    emit(RpcSample(sample));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn finish(&mut self) -> Option<StructuredEvent> {
        let err = match self {
            Self::Wave(d) => d.finish()?,
            Self::TextPayload(d) => d.framer.finish().map(|_| CodecError::IncompleteFrame)?,
            Self::Lines(d) => match d.finish()? {
                LineEvent::Diagnostic(err) => err,
                _ => CodecError::IncompleteFrame,
            },
            Self::UProtocol(d) => d.finish().err()?,
            Self::GhRpc(d) => d.finish().err().map(|_| CodecError::IncompleteFrame)?,
        };
        Some(StructuredEvent::Diagnostic(err))
    }
}

pub enum Session {
    Structured(Box<StructuredDecoder>),
    Lines(Box<dyn Codec>),
    Rpc(RpcDecoder),
}

impl Session {
    pub fn numeric_source_order(&self) -> &[String] {
        match self {
            Self::Structured(decoder) => decoder.numeric_source_order(),
            _ => &[],
        }
    }
}
pub struct SessionRegistry;

impl SessionRegistry {
    pub const DESCRIPTORS: &'static [ProtocolDescriptor] = &[
        PLAIN_TEXT_V1,
        JSON_LINES_V1,
        RPC_V1,
        GH_UPROTOCOL_V1,
        GH_RPC_V1,
        LINE_DELIMITED_V1,
        LINE_REGEX_V1,
        crate::waveform::TEXT,
        crate::waveform::FLOAT,
        crate::waveform::REGEX,
        crate::waveform::BINARY,
        crate::waveform::NATIVE_FRAME,
    ];
    pub fn descriptor(id: &str, version: u16) -> Result<ProtocolDescriptor, CodecError> {
        Self::DESCRIPTORS
            .iter()
            .copied()
            .find(|d| d.id == id && d.version == version)
            .ok_or(CodecError::UnknownProtocol)
    }
    /// Explicit typed rule for configurable lines. JSON Pointer mappings retain the legacy open API.
    pub fn open_config(
        id: &str,
        version: u16,
        config: Option<LineRule>,
    ) -> Result<Session, CodecError> {
        let descriptor = Self::descriptor(id, version)?;
        match config {
            Some(LineRule::WaveRegex { pattern }) if descriptor == crate::waveform::REGEX => {
                Self::wave(id, &pattern, "")
            }
            Some(LineRule::WaveBinary { layout, sync })
                if descriptor == crate::waveform::BINARY =>
            {
                Self::wave(id, &layout, &sync)
            }
            Some(LineRule::NativeFrame { framing, mapping })
                if descriptor == crate::waveform::NATIVE_FRAME =>
            {
                Self::wave(id, &framing, &mapping)
            }
            Some(rule @ LineRule::TextPayload { .. }) if rule.descriptor() == descriptor => {
                let LineRule::TextPayload { selector, base } = rule else {
                    unreachable!()
                };
                let decoder = match base {
                    TextPayloadBase::WaveText => {
                        StructuredDecoder::Wave(crate::waveform::Decoder::with_selector(selector)?)
                    }
                    other => {
                        let json = match other {
                            TextPayloadBase::Plain => None,
                            TextPayloadBase::Json { pointer, channel } => {
                                JsonLines::new(&pointer, &channel)?;
                                Some((pointer, channel))
                            }
                            TextPayloadBase::WaveText => unreachable!(),
                        };
                        let numeric_order =
                            json.iter().map(|(_, channel)| channel.clone()).collect();
                        StructuredDecoder::TextPayload(TextPayloadDecoder {
                            framer: TextCodec::default(),
                            selector: Selector::new(selector)?,
                            json,
                            numeric_order,
                        })
                    }
                };
                Ok(Session::Structured(Box::new(decoder)))
            }
            Some(rule) if rule.descriptor() == descriptor => Ok(Session::Structured(Box::new(
                StructuredDecoder::Lines(LineDecoder::new(rule)?),
            ))),
            Some(_) => Err(CodecError::InvalidField),
            None => Self::open(id, version, None),
        }
    }

    fn wave(id: &str, pattern: &str, mapping: &str) -> Result<Session, CodecError> {
        Ok(Session::Structured(Box::new(StructuredDecoder::Wave(
            crate::waveform::Decoder::new(id, pattern, mapping)?,
        ))))
    }
    /// No implicit version downgrade or guessed channel. A mapping is required
    /// for JSON Lines and rejected by codecs without pointer selection.
    pub fn open(
        id: &str,
        version: u16,
        mapping: Option<NumericMapping<'_>>,
    ) -> Result<Session, CodecError> {
        let descriptor = Self::descriptor(id, version)?;
        match (descriptor, mapping) {
            (crate::waveform::TEXT | crate::waveform::FLOAT, None) => Self::wave(id, "", ""),
            (PLAIN_TEXT_V1, None) => Ok(Session::Lines(Box::<TextCodec>::default())),
            (JSON_LINES_V1, Some(m)) => Ok(Session::Lines(Box::new(JsonLines::new(
                m.pointer, m.channel,
            )?))),
            (GH_UPROTOCOL_V1, None) => Ok(Session::Structured(Box::new(
                StructuredDecoder::UProtocol(Default::default()),
            ))),
            (GH_RPC_V1, None) => Ok(Session::Structured(Box::new(StructuredDecoder::GhRpc(
                Default::default(),
            )))),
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

#[cfg(test)]
mod structured_tests {
    use super::*;
    use crate::line_rules::{LineField, LineKind, LineRule, LineSource};
    fn binary(id: &str) -> Box<StructuredDecoder> {
        let Session::Structured(d) = SessionRegistry::open_config(id, 1, None).unwrap() else {
            panic!()
        };
        d
    }
    #[test]
    fn gh_samples_keep_function_order_sparse_channels_and_missing_values() {
        // 150 source records, interleaved 2:1. The same frame ID can appear
        // on either function; two rows may share one notification timestamp.
        let mut bytes = vec![];
        for i in 0..50u8 {
            let a = i.wrapping_mul(2).wrapping_add(254);
            let b = a.wrapping_add(1);
            bytes.extend(
                gh3220::encode_command(
                    11,
                    &[
                        1, 2, 0, 0, 0, 0x11, 0, 25, a, 0, 0, 0, i, 0, 0, 0, 10, 5, 0x83, 15, 0, 0,
                        0, b, 0, 0, 0, 0, 0, 0, 0, 20, 0,
                    ],
                )
                .unwrap(),
            );
            bytes.extend(
                gh3220::encode_command(
                    11,
                    &[
                        6, 0, 0, 0, 0, 0x33, 0, 18, i, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0,
                        4, 0,
                    ],
                )
                .unwrap(),
            );
        }
        let mut d = binary("gh-uprotocol");
        let rows = bytes
            .chunks(13)
            .flat_map(|chunk| d.feed(chunk))
            .map(|e| match e {
                StructuredEvent::GhSample(row) => row,
                _ => panic!("unexpected event"),
            })
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 150);
        for (i, group) in rows.as_chunks::<3>().0.iter().enumerate() {
            assert_eq!(
                (
                    group[0].function_id,
                    group[1].function_id,
                    group[2].function_id
                ),
                (1, 1, 6)
            );
            assert_eq!(group[0].frame_id, (i * 2 + 254) as u8);
            assert_eq!(group[1].frame_id, group[0].frame_id.wrapping_add(1));
            assert_eq!(group[2].frame_id, i as u8);
            assert_eq!(group[0].header.channel_mask, 0x11);
            assert_eq!(group[2].header.channel_mask, 0x33);
            assert_eq!(group[0].fields[2], ("f1.algo[3]".to_string(), 15.));
            assert_eq!(group[1].fields.len(), 2);
            assert_eq!(group[1].fields[0].1, 0.);
            assert_eq!(
                group[2].signal_fields().map(|f| f.1).collect::<Vec<_>>(),
                [1., 2., 3., 4.]
            );
        }
        assert_eq!(d.finish(), None);
    }
    #[test]
    fn binary_commands_preserve_identity_and_partial_state() {
        let mut u = binary("gh-uprotocol");
        let mut r = binary("gh-rpc");
        let v = gh3220::encode_command(0x19, &[1, 1, b'v']).unwrap();
        let rpc = RpcFrame::command(b"unknown", Some(17), None, b"opaque").unwrap();
        let bytes = preview_command("gh-rpc", 1, Command::Rpc(&rpc)).unwrap();
        assert!(u.feed(&v[..2]).is_empty());
        assert!(r.feed(&bytes[..2]).is_empty());
        assert_eq!(
            r.feed(&bytes[2..]),
            [StructuredEvent::Unknown(BinaryMessage::Rpc(rpc))]
        );
        assert_eq!(
            u.feed(&v[2..]),
            [StructuredEvent::Reply(BinaryMessage::UProtocol {
                cmd: 0x19,
                payload: vec![1, 1, b'v']
            })]
        );
        for d in [u, r] {
            let mut d = d;
            assert!(d.feed(&[0xaa, 0x11]).is_empty());
            assert_eq!(
                d.finish(),
                Some(StructuredEvent::Diagnostic(CodecError::IncompleteFrame))
            );
            assert_eq!(d.finish(), None);
        }
    }
    #[test]
    fn line_budget_spans_all_internal_chunks() {
        let Session::Structured(mut d) =
            SessionRegistry::open_config("line-delimited", 1, Some(rule())).unwrap()
        else {
            panic!()
        };
        let rows = d.feed(&b"1,2,test\n".repeat(5000));
        // Three mapped fields per row, then a single overflow diagnostic.
        assert_eq!(rows.len(), 4096 / 3 + 1);
        assert!(
            rows[..rows.len() - 1]
                .iter()
                .all(|event| matches!(event, StructuredEvent::Line { .. }))
        );
        assert_eq!(
            rows.last(),
            Some(&StructuredEvent::Diagnostic(CodecError::FrameTooLong))
        );
        assert!(matches!(
            d.feed(b"3,4,next\n").as_slice(),
            [StructuredEvent::Line { .. }]
        ));
    }
    #[test]
    fn streaming_chunks_preserve_all_rows() {
        let Session::Structured(mut d) =
            SessionRegistry::open_config("line-delimited", 1, Some(rule())).unwrap()
        else {
            panic!()
        };
        let mut count = 0;
        d.feed_into(&b"1,2,test\r\n".repeat(1000), |row| {
            assert!(matches!(row, StructuredEvent::Line { .. }));
            count += 1;
        });
        assert_eq!(count, 1000);
        assert_eq!(d.finish(), None);
    }
    #[test]
    fn gh_function_info_is_not_a_reply_or_sample() {
        let mut d = binary("gh-uprotocol");
        let payload = [1, 25, 0, 0, 0, 3, 0, 0, 0, 2, 1, 0, 0, 6, 7];
        let frame = gh3220::encode_command(0x2c, &payload).unwrap();
        assert!(d.feed(&frame[..5]).is_empty());
        let events = d.feed(&frame[5..]);
        let [StructuredEvent::GhFunctionInfo(info)] = &events[..] else {
            panic!("expected passive function information")
        };
        assert_eq!(info.summary(), Some(("HR", 2)));
        assert_eq!(info.payload, payload);
        for n in [1, 10, 13, 14] {
            let raw = gh3220::encode_command(0x2c, &payload[..n]).unwrap();
            let items = d.feed(&raw);
            let [StructuredEvent::GhFunctionInfo(info)] = &items[..] else {
                panic!()
            };
            assert_eq!(info.summary(), None);
            assert_eq!(info.payload, &payload[..n]);
        }
    }
    #[test]
    fn binary_faults_are_ordered_and_do_not_hide_next_frame() {
        let mut d = binary("gh-uprotocol");
        let frame = gh3220::encode_command(0x7e, &[42]).unwrap();
        let mut bad = frame.clone();
        *bad.last_mut().unwrap() ^= 1;
        let events = d.feed(&[&frame[..], &bad, &bad, &frame].concat());
        assert!(matches!(
            &events[..],
            [
                StructuredEvent::Unknown(_),
                StructuredEvent::Diagnostic(CodecError::InvalidFrame),
                StructuredEvent::Diagnostic(CodecError::InvalidFrame),
                StructuredEvent::Unknown(_)
            ]
        ));
    }
    fn rule() -> LineRule {
        LineRule::comma(
            ["x", "y", "name"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| LineField {
                    source: LineSource::Column(index),
                    alias: name.into(),
                    kind: if index == 2 {
                        LineKind::Text
                    } else {
                        LineKind::Number
                    },
                })
                .collect(),
        )
    }
    #[test]
    fn exact_config_and_version() {
        for id in [
            "line-regex",
            "plain-text",
            "json-lines",
            "gh-rpc",
            "gh-uprotocol",
            "rpc",
        ] {
            assert!(SessionRegistry::open_config(id, 1, Some(rule())).is_err());
        }
        for id in ["line-delimited", "line-regex"] {
            assert!(SessionRegistry::open_config(id, 1, None).is_err());
        }
        for id in ["line-delimited", "line-regex", "gh-rpc", "gh-uprotocol"] {
            assert!(matches!(
                SessionRegistry::open_config(id, 2, None),
                Err(CodecError::UnknownProtocol)
            ));
        }
    }
    #[test]
    fn rows_retain_mixed_fields_and_do_not_cross_streams() {
        let open = || {
            let Session::Structured(d) =
                SessionRegistry::open_config("line-delimited", 1, Some(rule())).unwrap()
            else {
                panic!()
            };
            d
        };
        let mut a = open();
        let mut b = open();
        assert!(a.feed(b"1,2").is_empty());
        assert_eq!(
            b.feed(b"3,4,b\n"),
            [StructuredEvent::Line {
                fields: vec![("x".into(), 3.), ("y".into(), 4.)],
                text: vec![("name".into(), "b".into())]
            }]
        );
        assert_eq!(
            a.feed(b",a\r\n"),
            [StructuredEvent::Line {
                fields: vec![("x".into(), 1.), ("y".into(), 2.)],
                text: vec![("name".into(), "a".into())]
            }]
        );
    }
    #[test]
    fn previews_cannot_cross_protocols() {
        assert_eq!(
            preview_command("gh-uprotocol", 1, Command::VersionQuery).unwrap(),
            [0xaa, 0x11, 0x19, 1, 1, 0xec]
        );
        assert!(preview_command("gh-rpc", 1, Command::VersionQuery).is_err());
        assert!(preview_command("line-regex", 1, Command::Line("a\nb")).is_err());
        assert!(preview_command("gh-uprotocol", 2, Command::VersionQuery).is_err());
    }
}

#[cfg(test)]
mod mixed_log_tests;
