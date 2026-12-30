use super::*;
use crate::{
    line_rules::LineRule,
    session::{Command, Session, SessionRegistry, preview_command},
    simple_schema::{self, Rule},
    waveform::{self, Decoder as Wave},
};
use StructuredEvent::{Diagnostic, Line};

const ID: &str = "native-frame";
const DEFAULT: &str = "msgpack;ax:x;ay:y";
const SAMPLE: &[u8] = b"\x0a\x82\xa2ax\x01\xa2ay\x02\x00";
const BAD: StructuredEvent = Diagnostic(CodecError::InvalidFrame);

fn row(items: &[(&str, f64)]) -> StructuredEvent {
    Line {
        fields: items.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        text: vec![],
    }
}

fn feed(d: &mut Wave, bytes: &[u8]) -> Vec<StructuredEvent> {
    let mut result = vec![];
    d.feed_into(bytes, |ev| result.push(ev));
    result
}

#[test]
fn form_requires_explicit_mapping_and_opens_receive_only_wave() {
    assert!(waveform::supported(ID));
    let form = simple_schema::builtin(ID).unwrap();
    assert_eq!(form.fields[1].default, DEFAULT);
    let Rule::Line(rule) = simple_schema::parse(ID, &form.fields[0].default, DEFAULT).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        rule,
        LineRule::NativeFrame {
            framing: "cobs".into(),
            mapping: DEFAULT.into()
        }
    );
    assert!(SessionRegistry::open_config(ID, 1, None).is_err());
    assert!(SessionRegistry::open_config("wave-binary", 1, Some(rule.clone())).is_err());
    assert!(
        SessionRegistry::open_config(
            ID,
            1,
            Some(LineRule::WaveBinary {
                layout: "B".into(),
                sync: String::new()
            })
        )
        .is_err()
    );
    assert!(preview_command(ID, 1, Command::Line("x")).is_err());
    let Session::Structured(mut decoder) = SessionRegistry::open_config(ID, 1, Some(rule)).unwrap()
    else {
        panic!()
    };
    assert_eq!(decoder.numeric_source_order(), ["x", "y"]);
    for b in &SAMPLE[..SAMPLE.len() - 1] {
        assert!(decoder.feed(&[*b]).is_empty());
    }
    assert_eq!(decoder.feed(&[0]), [row(&[("x", 1.), ("y", 2.)])]);
    assert!(decoder.finish().is_none());
}

#[test]
fn invalid_mapping_rejected_before_binding() {
    for mapping in [
        "",
        "msgpack",
        "msgpack;",
        "garbage;ax:x",
        "tlv;1/i8:x",
        "tlv-le;1:x",
        "tlv-be;256/i8:x",
        "tlv-le;1/i8:x;01/f32:y",
        "msgpack;ax:x;ax:y",
        "msgpack;ax:x;ay:x",
        "msgpack;ax:x;",
        "msgpack;[1]:x",
        "msgpack;[0]:x;y:y",
        "msgpack;ax:x;[1]:y",
        "msgpack;a:x\n",
        "msgpack;ax:u;x>z:1:0",
        "msgpack;ax:x;x>y:1:0;y>z:1:0",
        "msgpack;ax:x;x>x:1:0",
        "msgpack;ax:x;x>d:1:0;ay:y",
        "msgpack;ax:x;x>d:NaN:0",
        "msgpack;ax:x;x>d:1:inf",
        "msgpack;ax:x;x>d:1:0:diff:diff",
        "msgpack;ax:x;x>d:1:0:foo",
        "msgpack;a/text:x;x>d:1:0",
    ] {
        assert!(
            simple_schema::parse(ID, "cobs", mapping).is_err(),
            "{mapping}"
        );
    }
    let long = (0..33).fold("msgpack".to_owned(), |s, i| format!("{s};x{i}:x{i}"));
    assert!(simple_schema::parse(ID, "cobs", &long).is_err());
    assert!(simple_schema::parse(ID, "cobs", &format!("msgpack;{}:x", "a".repeat(4096))).is_err());
    assert!(simple_schema::parse(ID, "raw", DEFAULT).is_err());
}

#[test]
fn partial_frame_isolation_overflow_and_recovery() {
    let mut d = Wave::new(ID, "cobs", DEFAULT).unwrap();
    let mut other = Wave::new(ID, "cobs", DEFAULT).unwrap();
    assert!(feed(&mut d, &SAMPLE[..5]).is_empty());
    assert!(d.partial());
    let sample = row(&[("x", 1.), ("y", 2.)]);
    assert_eq!(feed(&mut other, SAMPLE), [sample.clone()]);
    assert_eq!(d.finish(), Some(CodecError::IncompleteFrame));
    assert!(!d.partial());
    assert_eq!(
        feed(&mut d, &[&[0, 0, 5, 1, 0][..], SAMPLE, SAMPLE].concat()),
        [BAD, sample.clone(), sample.clone()]
    );
    assert!(feed(&mut d, &vec![1; NATIVE_FRAME.max_frame_bytes * 2]).is_empty());
    assert!(d.partial() && d.pending.len() < NATIVE_FRAME.max_frame_bytes);
    assert_eq!(
        feed(&mut d, &[&[0][..], SAMPLE].concat()),
        [Diagnostic(CodecError::FrameTooLong), sample]
    );
    assert!(!d.partial());
}

#[test]
fn cobs_zeroes_and_full_blocks_round_trip() {
    let mut d = Wave::new(ID, "cobs", "tlv-le;1/i16:x;2/f32:y").unwrap();
    // 01 02 FE FF 02 04 00 00 80 3F
    assert_eq!(
        feed(&mut d, &[7, 1, 2, 0xfe, 0xff, 2, 4, 1, 3, 0x80, 0x3f, 0]),
        [row(&[("x", -2.), ("y", 1.)])]
    );
    let mut full = vec![255];
    full.extend([7; 254]);
    full.extend([2, 9, 1]);
    let result = cobs(&mut full).unwrap();
    assert_eq!(result.len(), 256);
    assert_eq!(&result[253..], &[7, 9, 0]);
}

#[test]
fn slip_escape_split_and_bad_sequences_resync_once() {
    let mut d = Wave::new(ID, "slip", "tlv-be;1/u16:x").unwrap();
    assert!(feed(&mut d, &[0xc0, 0xc0, 1, 2, 0xdb]).is_empty());
    assert!(d.partial());
    assert_eq!(
        feed(&mut d, &[0xdc, 0xdb, 0xdd, 0xc0]),
        [row(&[("x", 0xc0db as f64)])]
    );
    assert_eq!(
        feed(
            &mut d,
            &[1, 2, 0xdb, 1, 0xc0, 1, 2, 0xdb, 0xc0, 1, 2, 0, 10, 0xc0]
        ),
        [BAD, BAD, row(&[("x", 10.)])]
    );
    assert!(!d.partial());
    assert!(feed(&mut d, &[0xdb]).is_empty());
    assert_eq!(d.finish(), Some(CodecError::IncompleteFrame));
}

#[test]
fn tlv_strict_length_tag_types_and_endian() {
    let mut d = Wave::new(ID, "slip", "tlv-be;1/i16:x;2/u16:y;3/f32:z").unwrap();
    assert_eq!(
        feed(
            &mut d,
            &[2, 2, 1, 2, 3, 4, 0x3f, 0x80, 0, 0, 1, 2, 0xff, 0xff, 0xc0]
        ),
        [row(&[("x", -1.), ("y", 258.), ("z", 1.)])]
    );
    for bytes in [
        &[1, 1, 1][..],
        &[1, 2, 1],
        &[1, 2, 0, 1, 9],
        &[1, 2, 0, 1, 1, 2, 0, 2],
        &[4, 1, 1],
        &[3, 4, 0x7f, 0x80, 0, 0],
    ] {
        assert_eq!(feed(&mut d, &[bytes, &[0xc0]].concat()), [BAD]);
    }
    let mut d = Wave::new(ID, "slip", "tlv-le;1/u64:x").unwrap();
    assert_eq!(
        feed(&mut d, &[1, 8, 1, 0, 0, 0, 0, 0, 0x20, 0, 0xc0]),
        [BAD]
    );
}

#[test]
fn msgpack_unordered_map_and_nil_keep_alias_positions_and_types() {
    let mut d = Wave::new(ID, "slip", "msgpack;ax:x;ay:y;s/text:state;d/bin:raw").unwrap();
    assert_eq!(d.numeric_source_order(), ["x", "y"]);
    assert_eq!(
        feed(
            &mut d,
            b"\x84\xa2ay\xfb\xa1s\xa2ok\xa1d\xc4\x02\x00\xff\xa2ax\xdb\xdc\xc0"
        ),
        [Line {
            fields: vec![("y".into(), -5.)],
            text: vec![("state".into(), "ok".into()), ("raw".into(), "00FF".into())]
        }]
    );
    assert_eq!(
        feed(&mut d, b"\x82\xa2ay\x01\xa2ax\x02\xc0"),
        [row(&[("x", 2.), ("y", 1.)])]
    );
    assert_eq!(feed(&mut d, b"\x81\xa2ax\xdb\xdc\xc0"), [row(&[])]);
    assert_eq!(
        feed(&mut d, b"\xde\x00\x01\xd9\x02ay\xca\x3f\x80\x00\x00\xc0"),
        [row(&[("y", 1.)])]
    );
    for bytes in [
        &b"\x81\xa1z\x01"[..],
        b"\x82\xa2ax\xdb\xdc\xa2ax\x02",
        b"\x81\xa2ax\xa11",
        b"\x81\xa1s\xa1\xff",
        b"\x81\xa1d\xa1x",
        b"\x81\xa2ax\x91\x01",
        b"\x81\xa2ax\x01\x00",
        b"\x81\xa2ax\x01\x80",
        b"\x81\xa2ax\xc3",
        b"\x81\xa1d\xc6\xff\xff\xff\xff",
        b"\xdf\xff\xff\xff\xff",
        b"\x91\x01",
    ] {
        assert_eq!(feed(&mut d, &[bytes, &[0xc0]].concat()), [BAD], "{bytes:?}");
    }
}

#[test]
fn msgpack_exact_integer_projection_and_finite_floats_only() {
    let mut d = Wave::new(ID, "slip", "msgpack;[0]:x").unwrap();
    for value in [0x20_0000_0000_0001u64, u64::MAX, i64::MAX as u64] {
        let bytes = [&[0x91, 0xcf][..], &value.to_be_bytes(), &[0xc0]].concat();
        assert_eq!(feed(&mut d, &bytes), [BAD]);
    }
    let exact = 1u64 << 63;
    let bytes = [&[0x91, 0xcf][..], &exact.to_be_bytes(), &[0xc0]].concat();
    assert_eq!(feed(&mut d, &bytes), [row(&[("x", exact as f64)])]);
    let bytes = [&[0x91, 0xd3][..], &i64::MAX.to_be_bytes(), &[0xc0]].concat();
    assert_eq!(feed(&mut d, &bytes), [BAD]);
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let bytes = [&[0x91, 0xcb][..], &value.to_be_bytes(), &[0xc0]].concat();
        assert_eq!(feed(&mut d, &bytes), [BAD]);
    }
}

#[test]
fn raw_transform_diff_and_gap_are_per_binding_and_per_source() {
    let rule = "msgpack;[0]:x;[1]:y;x>g:0.5:1;x>dx:0.5:1:diff;y>dy:1:0:diff";
    let mut d = Wave::new(ID, "slip", rule).unwrap();
    let mut other = Wave::new(ID, "slip", rule).unwrap();
    assert_eq!(d.numeric_source_order(), ["x", "y", "g", "dx", "dy"]);
    let start = row(&[("x", 2.), ("y", 5.), ("g", 2.)]);
    let bytes = [0x92, 2, 5, 0xc0];
    assert_eq!(feed(&mut d, &bytes), [start.clone()]);
    assert_eq!(
        feed(&mut d, &[0x92, 6, 4, 0xc0]),
        [row(&[
            ("x", 6.),
            ("y", 4.),
            ("g", 4.),
            ("dx", 2.),
            ("dy", -1.)
        ])]
    );
    assert_eq!(feed(&mut other, &bytes), [start.clone()]);
    assert_eq!(
        feed(&mut d, &[0x92, 0xdb, 0xdc, 8, 0xc0]),
        [row(&[("y", 8.), ("dy", 4.)])]
    );
    assert_eq!(
        feed(&mut d, &bytes),
        [row(&[("x", 2.), ("y", 5.), ("g", 2.), ("dy", -3.)])]
    );
    assert_eq!(feed(&mut d, &[0x93, 1, 2, 3, 0xc0]), [BAD]);
    assert_eq!(feed(&mut d, &bytes), [start.clone()]);
    assert_eq!(d.finish(), None);
    assert_eq!(feed(&mut d, &bytes), [start]);
    let mut d = Wave::new(ID, "slip", "msgpack;[0]:x;x>g:1e308:1").unwrap();
    assert_eq!(feed(&mut d, &[0x91, 2, 0xc0]), [row(&[("x", 2.)])]);
}

#[test]
fn signed_integer_boundaries_and_tlv_exact_projection() {
    // Shared numeric event uses f64: representable 64-bit values are accepted,
    // but a non-exact integer must invalidate the whole frame.
    let exact = [i64::MIN, -(1_i64 << 53), 1_i64 << 53, (1_i64 << 53) + 2];
    let inexact = [
        i64::MIN + 1,
        -(1_i64 << 53) - 1,
        (1_i64 << 53) + 1,
        i64::MAX,
    ];
    let mut msgpack = Wave::new(ID, "slip", "msgpack;[0]:x").unwrap();
    let mut tlv = Wave::new(ID, "slip", "tlv-be;1/i64:x").unwrap();
    let slip = |raw: &[u8]| {
        let mut result = Vec::new();
        for b in raw {
            match b {
                0xc0 => result.extend_from_slice(&[0xdb, 0xdc]),
                0xdb => result.extend_from_slice(&[0xdb, 0xdd]),
                _ => result.push(*b),
            }
        }
        result.push(0xc0);
        result
    };
    for (values, valid) in [(exact, true), (inexact, false)] {
        for n in values {
            let expected = if valid { row(&[("x", n as f64)]) } else { BAD };
            let mp = [&[0x91, 0xd3][..], &n.to_be_bytes()].concat();
            let bytes = [&[1, 8][..], &n.to_be_bytes()].concat();
            assert_eq!(feed(&mut msgpack, &slip(&mp)), [expected.clone()]);
            assert_eq!(feed(&mut tlv, &slip(&bytes)), [expected]);
        }
    }
}
