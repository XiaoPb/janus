use janus_protocols::{
    Codec,
    CodecError::*,
    DecodeEvent::{self, *},
    PLAIN_TEXT_V1, Registry, TextCodec,
};

fn sample(name: &str, value: f64) -> DecodeEvent {
    Sample {
        channel: name.into(),
        value,
    }
}

#[test]
fn exact_versions_and_isolated_instances() {
    let mut catalog = Registry::default();
    assert_eq!(catalog.descriptors(), &[PLAIN_TEXT_V1]);
    assert!(matches!(
        catalog.create("plain-text", 2),
        Err(UnknownProtocol)
    ));
    let factory = || -> Box<dyn Codec> { Box::<TextCodec>::default() };
    assert_eq!(
        catalog.register(PLAIN_TEXT_V1, factory),
        Err(DuplicateProtocol)
    );
    catalog
        .register(
            janus_protocols::ProtocolDescriptor {
                version: 2,
                ..PLAIN_TEXT_V1
            },
            factory,
        )
        .unwrap();
    let mut a = catalog.create("plain-text", 1).unwrap();
    let mut b = catalog.create("plain-text", 2).unwrap();
    assert!(a.feed(b"x=1").is_empty());
    assert_eq!(b.feed(b"2\n"), [Text("2".into())]);
    assert_eq!(a.feed(b"2\n"), [sample("x", 12.)]);
}

#[test]
fn every_split_of_utf8_crlf_and_multiple_samples_is_equivalent() {
    let input = "温度=25.5\r\n hr = 72\nready\n".as_bytes();
    for cut in 0..=input.len() {
        let mut stream = TextCodec::default();
        let mut actual = stream.feed(&input[..cut]);
        actual.extend(stream.feed(&input[cut..]));
        assert_eq!(
            actual,
            [
                sample("温度", 25.5),
                sample("hr", 72.),
                Text("ready".into())
            ]
        );
        assert_eq!(stream.finish(), None);
    }
}

#[test]
fn damaged_frames_never_yield_numbers_or_join_across_gaps() {
    let mut stream = TextCodec::default();
    assert_eq!(
        stream.feed(b"x=NaN\n=9\nx=inf\n\xff=4\nx=7\n"),
        [
            Diagnostic(InvalidNumber),
            Diagnostic(InvalidField),
            Diagnostic(InvalidNumber),
            Diagnostic(InvalidUtf8),
            sample("x", 7.)
        ]
    );
    assert!(stream.feed(b"x=1").is_empty());
    assert_eq!(stream.finish(), Some(Diagnostic(IncompleteFrame)));
    assert_eq!(
        stream.feed(b"2\nx=3\n"),
        [Text("2".into()), sample("x", 3.)]
    );
}

#[test]
fn overflow_discards_until_delimiter_not_just_the_prefix() {
    let mut stream = TextCodec::default();
    let max = vec![b'a'; PLAIN_TEXT_V1.max_frame_bytes];
    assert!(stream.feed(&max).is_empty());
    assert!(stream.feed(b"\r").is_empty());
    assert_eq!(stream.feed(b"\n"), [Text("a".repeat(max.len()))]);
    assert!(stream.feed(&max).is_empty());
    assert_eq!(stream.feed(b"bx=4"), [Diagnostic(FrameTooLong)]);
    assert_eq!(stream.feed(b"\nx=5\n"), [sample("x", 5.)]);
}

#[test]
fn encoding_accepts_one_line_only() {
    let codec = TextCodec::default();
    for input in ["PING", "PING\n"] {
        assert_eq!(codec.encode(input).unwrap(), b"PING\n");
    }
    assert_eq!(codec.encode("PING\r\n").unwrap(), b"PING\r\n");
    assert_eq!(codec.encode(" \n"), Err(EmptyCommand));
    assert_eq!(codec.encode("PING\nSTOP"), Err(MultipleCommands));
    assert_eq!(
        codec.encode(&"a".repeat(PLAIN_TEXT_V1.max_frame_bytes + 1)),
        Err(FrameTooLong)
    );
}

#[test]
fn preframed_and_streamed_samples_agree_without_losing_channel_identity() {
    use janus_protocols::{decode_plain_line, parse_key_value};
    let raw = b" temp = 23.5\r\nhumidity=42\n";
    let expected = vec![sample("temp", 23.5), sample("humidity", 42.)];
    assert_eq!(TextCodec::default().feed(raw), expected);
    assert_eq!(
        raw.split_inclusive(|&b| b == b'\n')
            .map(decode_plain_line)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(decode_plain_line(b" temp = 23.5"), expected[0]);
    assert_eq!(parse_key_value(" temp = 23.5\r\n"), Some(("temp", 23.5)));
    assert_eq!(
        decode_plain_line(b"boot ready\r\n"),
        Text("boot ready".into())
    );
}

#[test]
fn malformed_preframed_input_never_injects_channels() {
    use janus_protocols::{decode_plain_line, parse_key_value};
    for line in [
        "temp=NaN",
        "temp=inf",
        "temp=1e900",
        "bad\ntemp=1",
        "temp=2\r\r\n",
        "=1",
        "bad\0key=3",
    ] {
        assert!(matches!(decode_plain_line(line.as_bytes()), Diagnostic(_)));
        assert_eq!(parse_key_value(line), None);
    }
    assert_eq!(decode_plain_line(b"\xff=3"), Diagnostic(InvalidUtf8));
    let limit = PLAIN_TEXT_V1.max_frame_bytes;
    let full = format!("{}=1\r\n", "a".repeat(limit - 2));
    assert_eq!(parse_key_value(&full).unwrap().0.len(), limit - 2);
    let oversized = format!("a{full}");
    assert_eq!(
        decode_plain_line(oversized.as_bytes()),
        Diagnostic(FrameTooLong)
    );
    assert_eq!(parse_key_value(&oversized), None);
}
