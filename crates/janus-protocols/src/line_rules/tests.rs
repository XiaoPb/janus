use super::*;
use LineEvent::*;
use LineSource::*;
fn field(source: LineSource, alias: &str, kind: LineKind) -> LineField {
    LineField {
        source,
        alias: alias.into(),
        kind,
    }
}
fn x() -> LineField {
    field(Column(0), "x", LineKind::Number)
}
fn num(value: f64) -> LineEvent {
    Number {
        channel: "x".into(),
        value,
    }
}
fn regex(pattern: &str, fields: Vec<LineField>) -> LineRule {
    LineRule::Regex {
        pattern: pattern.into(),
        fields,
    }
}
fn literal(delimiter: &str, fields: Vec<LineField>) -> LineRule {
    LineRule::Delimited {
        delimiter: delimiter.into(),
        fields,
    }
}

#[test]
fn byte_splits_and_empty_columns() {
    for separator in [",", ";", "\t", "分隔", "1234567890123456"] {
        let mut decoder = LineDecoder::new(literal(
            separator,
            vec![
                field(Column(0), "a", LineKind::Text),
                field(Column(1), "b", LineKind::Text),
                field(Column(2), "x", LineKind::Number),
                field(Column(3), "d", LineKind::Text),
            ],
        ))
        .unwrap();
        let input = ["温度", "", " 3 ", ""].join(separator) + "\r\n";
        let events: Vec<_> = input
            .as_bytes()
            .chunks(1)
            .flat_map(|b| decoder.feed(b))
            .collect();
        assert_eq!(
            events,
            [
                Text {
                    channel: "a".into(),
                    value: "温度".into()
                },
                Text {
                    channel: "b".into(),
                    value: "".into()
                },
                num(3.),
                Text {
                    channel: "d".into(),
                    value: "".into()
                }
            ]
        );
        assert_eq!(decoder.finish(), None);
    }
}

#[test]
fn malformed_fields_do_not_shift_or_drop_siblings() {
    let mut decoder = LineDecoder::new(LineRule::comma(vec![
        field(Column(1), "bad", LineKind::Number),
        x(),
    ]))
    .unwrap();
    for bad in ["NaN", "Inf", "-inf", "1e999", "not-a-number"] {
        assert_eq!(
            decoder.feed(format!("1,{bad}\n").as_bytes()),
            [Diagnostic(CodecError::InvalidNumber), num(1.)]
        );
    }
    assert_eq!(decoder.feed(b"1,\n"), [num(1.)]);
    assert_eq!(decoder.feed(b"1,ld\n"), [num(1.)]);
    assert_eq!(
        decoder.feed(b"1\n"),
        [Diagnostic(CodecError::InvalidField), num(1.)]
    );
    assert_eq!(
        decoder.feed(b"1,\"2,3\"\n"),
        [Diagnostic(CodecError::InvalidNumber), num(1.)]
    );
}

#[test]
fn recover_overflow_utf8_and_eof() {
    let mut d = LineDecoder::new(LineRule::comma(vec![x()])).unwrap();
    for n in [MAX_PENDING_BYTES - 1, MAX_PENDING_BYTES] {
        assert!(
            d.feed(format!("{}1\r", " ".repeat(n - 1)).as_bytes())
                .is_empty()
        );
        assert_eq!(d.feed(b"\n"), [num(1.)]);
    }
    assert_eq!(
        d.feed(&vec![b'x'; MAX_PENDING_BYTES + 1]),
        [Diagnostic(CodecError::FrameTooLong)]
    );
    assert_eq!(
        d.feed_rows(b"54\n\n\r\n\xff\n2\n3\n4"),
        [
            vec![Diagnostic(CodecError::InvalidUtf8)],
            vec![num(2.)],
            vec![num(3.)]
        ]
    );
    assert_eq!(d.finish(), Some(Diagnostic(CodecError::IncompleteFrame)));
    assert_eq!(d.finish(), None);
    assert_eq!(d.feed(b"5\n"), [num(5.)]);
    for n in [255, 256, 257] {
        let line = "1".to_owned() + &",".repeat(n - 1) + "\n";
        assert_eq!(
            d.feed(line.as_bytes()),
            [if n <= 256 {
                num(1.)
            } else {
                Diagnostic(CodecError::InvalidField)
            }]
        );
    }
}

#[test]
fn named_and_indexed_only_first_match() {
    let mut d = LineDecoder::new(regex(
        r"T=(?<t>-?[0-9.]+)(C)?",
        vec![
            field(Name("t".into()), "x", LineKind::Number),
            field(Group(2), "unit", LineKind::Text),
        ],
    ))
    .unwrap();
    assert_eq!(
        d.feed(b"ignored\nT=-1.5C T=4C\nT=2\n"),
        [
            Unmatched,
            num(-1.5),
            Text {
                channel: "unit".into(),
                value: "C".into()
            },
            num(2.),
            Diagnostic(CodecError::InvalidField)
        ]
    );
}

#[test]
fn configuration_bounds() {
    let group = || field(Group(1), "t", LineKind::Number);
    for rule in [
        literal("", vec![x()]),
        literal("\r", vec![x()]),
        literal("\n", vec![x()]),
        literal(&"字".repeat(6), vec![x()]),
        literal(",", vec![x(), x()]),
        literal(",", vec![field(Column(256), "x", LineKind::Text)]),
        literal(",", vec![group()]),
        regex("(", vec![group()]),
        regex("(a)(?=b)", vec![group()]),
        regex(r"(a)\1", vec![group()]),
        regex("(a)", vec![field(Group(0), "x", LineKind::Text)]),
        regex(
            "(a)",
            vec![field(Name("missing".into()), "x", LineKind::Text)],
        ),
        regex("(a)", vec![field(Group(2), "x", LineKind::Text)]),
        regex("(a)", vec![x()]),
        regex(r"(\w{10000})", vec![group()]),
    ] {
        assert!(matches!(
            LineDecoder::new(rule),
            Err(CodecError::InvalidField)
        ));
    }
    for n in [4095, 4096, 4097] {
        assert_eq!(
            LineDecoder::new(regex(&format!("({})", "a".repeat(n - 2)), vec![group()])).is_ok(),
            n <= 4096
        );
    }
    for n in [31, 32, 33] {
        let fields = (0..n)
            .map(|i| field(Group(1), &format!("x{i}"), LineKind::Text))
            .collect();
        assert_eq!(LineDecoder::new(regex("(a)", fields)).is_ok(), n <= 32);
    }
}

#[test]
fn name_and_total_schema_bytes_are_bounded_before_trimming() {
    for n in [128, 129] {
        assert_eq!(
            LineDecoder::new(LineRule::comma(vec![field(
                Column(0),
                &format!("a{}", " ".repeat(n - 1)),
                LineKind::Text
            )]))
            .is_ok(),
            n == 128
        );
    }
    for n in [127, 128] {
        let mut fields: Vec<_> = (0..63)
            .map(|i| field(Column(i), &format!("{i:0128}"), LineKind::Text))
            .collect();
        fields.push(field(Column(63), &"b".repeat(n), LineKind::Text));
        assert_eq!(LineDecoder::new(LineRule::comma(fields)).is_ok(), n == 127);
    }
}

#[test]
fn dense_rows_stop_atomically_and_recover() {
    let mut d = LineDecoder::new(LineRule::comma(
        (0..255)
            .map(|i| field(Column(0), &format!("a{i}"), LineKind::Number))
            .collect(),
    ))
    .unwrap();
    let rows = d.feed_rows(&b"1\n".repeat(32768));
    assert_eq!(rows.len(), MAX_EVENTS / 255 + 1);
    assert!(rows[..rows.len() - 1].iter().all(|r| r.len() == 255));
    assert_eq!(
        rows.last().unwrap(),
        &[Diagnostic(CodecError::FrameTooLong)]
    );
    assert_eq!(d.feed(b"2\n").len(), 255);
}

#[test]
fn projected_text_bytes_checked_before_copying() {
    let mut d = LineDecoder::new(regex(
        "(.+)",
        (0..32)
            .map(|i| field(Group(1), &format!("a{i}"), LineKind::Text))
            .collect(),
    ))
    .unwrap();
    assert_eq!(
        d.feed(format!("{}\n", "a".repeat(MAX_PENDING_BYTES)).as_bytes()),
        [Diagnostic(CodecError::FrameTooLong)]
    );
    assert_eq!(d.feed(b"ok\n").len(), 32);
}

#[test]
fn delimited_aliases_overlay_numeric_columns() {
    let mut d = LineDecoder::new(literal(
        ",",
        vec![field(Column(1), "temperature", LineKind::Number)],
    ))
    .unwrap();
    let values: Vec<_> = d
        .feed(b"label,temperature,humidity\n0,2,3\n4,5,,6\n")
        .into_iter()
        .filter_map(|event| match event {
            Number { channel, value } => Some((channel, value)),
            _ => None,
        })
        .collect();
    assert_eq!(
        values,
        [
            ("temperature".into(), 2.),
            ("ch0".into(), 0.),
            ("ch2".into(), 3.),
            ("temperature".into(), 5.),
            ("ch0".into(), 4.),
            ("ch3".into(), 6.)
        ]
    );
    let rule = crate::simple_schema::parse("line-delimited", ",", " \t ");
    assert!(rule.is_ok());
}

#[test]
fn aliases_and_automatic_names_never_share_a_channel() {
    let mut d = LineDecoder::new(literal(
        ",",
        vec![
            field(Column(1), "ch0", LineKind::Number),
            field(Column(2), "ch0_", LineKind::Text),
            field(Column(2), "same_column", LineKind::Number),
        ],
    ))
    .unwrap();
    assert_eq!(
        d.feed(b"0,1,2,3\n"),
        [
            Number {
                channel: "ch0".into(),
                value: 1.
            },
            Text {
                channel: "ch0_".into(),
                value: "2".into()
            },
            Number {
                channel: "same_column".into(),
                value: 2.
            },
            Number {
                channel: "ch0__".into(),
                value: 0.
            },
            Number {
                channel: "ch3".into(),
                value: 3.
            },
        ]
    );
}

#[test]
fn automatic_projection_bounds_entire_rows() {
    let mut d = LineDecoder::new(literal(",", vec![])).unwrap();
    let width = |n: usize| format!("{}\n", vec!["0"; n].join(","));
    let rows = d.feed_rows(
        width(MAX_COLUMNS)
            .repeat(MAX_EVENTS / MAX_COLUMNS + 1)
            .as_bytes(),
    );
    assert_eq!(
        rows.last().unwrap(),
        &[Diagnostic(CodecError::FrameTooLong)]
    );
    assert!(
        rows[..rows.len() - 1]
            .iter()
            .all(|r| r.len() == MAX_COLUMNS)
    );
    assert_eq!(
        d.feed(width(MAX_COLUMNS + 1).as_bytes()),
        [Diagnostic(CodecError::InvalidField)]
    );
    assert_eq!(
        d.feed(b"3\n"),
        [Number {
            channel: "ch0".into(),
            value: 3.
        }]
    );
}

#[test]
fn delimited_metadata_preserves_physical_order_without_changing_raw_events() {
    let mut d = LineDecoder::new(literal(
        ",",
        vec![
            field(Column(2), "last", LineKind::Number),
            field(Column(0), "first", LineKind::Number),
        ],
    ))
    .unwrap();
    assert_eq!(&d.numeric_source_order()[..3], ["first", "ch1", "last"]);
    assert_eq!(
        d.feed(b"1,2,3\n"),
        [
            Number {
                channel: "last".into(),
                value: 3.
            },
            Number {
                channel: "first".into(),
                value: 1.
            },
            Number {
                channel: "ch1".into(),
                value: 2.
            },
        ]
    );
}

#[test]
fn ordered_schema_keeps_late_and_aliased_columns() {
    let d = LineDecoder::new(literal(
        ",",
        vec![
            field(Column(3), "final", LineKind::Number),
            field(Column(2), "also", LineKind::Number),
            field(Column(2), "also_text", LineKind::Text),
            field(Column(2), "dual", LineKind::Number),
            field(Column(0), "earliest", LineKind::Number),
        ],
    ))
    .unwrap();
    assert_eq!(
        &d.numeric_source_order()[..5],
        ["earliest", "ch1", "also", "dual", "final"]
    );
    let d = LineDecoder::new(regex(
        r"(?<first>\d+)?x(\d+)",
        vec![
            field(Group(2), "later", LineKind::Number),
            field(Name("first".into()), "earlier", LineKind::Number),
        ],
    ))
    .unwrap();
    assert_eq!(d.numeric_source_order(), ["earlier", "later"]);
}
