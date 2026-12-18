use super::*;
use crate::line_rules::{LineField, LineKind, LineSource, PayloadSelector::*};
use crate::simple_schema::{Rule, parse_log_delimited, parse_text_payload};

fn open(id: &str, rule: Rule) -> Box<StructuredDecoder> {
    let Rule::Line(line) = rule else { panic!() };
    let Session::Structured(d) = SessionRegistry::open_config(id, 1, Some(line)).unwrap() else {
        panic!()
    };
    d
}

fn row(fields: &[(&str, f64)]) -> StructuredEvent {
    StructuredEvent::Line {
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).into(), *value))
            .collect(),
        text: vec![],
    }
}

#[test]
fn mapped_missing_sample_is_not_a_global_error_or_a_dropped_frame() {
    let rule = LineRule::comma(vec![LineField {
        source: LineSource::Column(0),
        alias: "value".into(),
        kind: LineKind::Number,
    }]);
    let Session::Structured(mut d) =
        SessionRegistry::open_config("line-delimited", 1, Some(rule)).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        d.feed(b"ld,0\nld,ld\n-1.2e3,2\n"),
        [
            StructuredEvent::Line {
                fields: vec![("ch1".into(), 0.)],
                text: vec![]
            },
            StructuredEvent::Line {
                fields: vec![],
                text: vec![]
            },
            StructuredEvent::Line {
                fields: vec![("value".into(), -1200.), ("ch1".into(), 2.)],
                text: vec![]
            },
        ]
    );
}

#[test]
fn prefixed_columns_keep_original_physical_positions() {
    let input = b"some startup diagnostic\r\n2026-12-17 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31\r\n";
    let mut d = open(
        "line-delimited",
        parse_log_delimited(
            AfterLiteral("] ".into()),
            ",",
            "10:ppg,11:missing,12:next",
            false,
        )
        .unwrap(),
    );
    let mut rows = Vec::new();
    for chunk in input.chunks(1) {
        d.feed_into(chunk, |e| rows.push(e));
    }
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], StructuredEvent::Unmatched);
    let StructuredEvent::Line { fields, text } = &rows[1] else {
        panic!()
    };
    assert!(text.is_empty() && fields.len() == 14);
    assert!(fields.contains(&("ch0".into(), 31.)));
    assert!(
        !fields
            .iter()
            .any(|(name, _)| matches!(name.as_str(), "ch1" | "missing"))
    );
    assert!(fields.contains(&("ppg".into(), 9110632.)));
    assert!(fields.contains(&("next".into(), 8760262.)));
    assert!(fields.contains(&("ch2".into(), -166.)));
    assert!(fields.contains(&("ch8".into(), 0.)));
    assert_eq!(d.finish(), None);

    let mut re = open(
        "line-delimited",
        parse_log_delimited(
            RegexCapture(r"\[HRV\]\s*(?P<payload>.+)$".into()),
            ",",
            "",
            false,
        )
        .unwrap(),
    );
    assert_eq!(re.feed(b"00> [00:00:43.490,339] <dbg> gh3036_hal: gh_hal_log_user: [GH][D][HRV] 440, 338, ld, 0, 25, 2\n"),
        [row(&[("ch0",440.),("ch1",338.),("ch3",0.),("ch4",25.),("ch5",2.)])]);
    assert_eq!(
        re.feed(b"[HRV] AlphabeticalPlaceholderLongerThanThirtyTwoCharacters,,MISSING\n"),
        [row(&[])]
    );
    assert_eq!(re.feed(b"[HRV] \n"), [StructuredEvent::Unmatched]);
}

#[test]
fn named_fields_skip_unknown_and_keep_stable_tuple_positions() {
    let mapping = "hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2";
    let mut d = open(
        "line-delimited",
        parse_log_delimited(AfterLiteral("[GH][D][12]".into()), ",", mapping, true).unwrap(),
    );
    let input =
        b"[11:28:55.177] [GH][D][12]hrv_fi=302,gs=0,0,0,CF:0,3,GF=ld,ld,raw:3493064,1738303,\n";
    assert_eq!(
        d.feed(input),
        [row(&[
            ("hrv_fi", 302.),
            ("gs_ch0", 0.),
            ("gs_ch1", 0.),
            ("gs_ch2", 0.),
            ("raw_ch0", 3493064.),
            ("raw_ch1", 1738303.)
        ])]
    );
    assert_eq!(
        d.feed(b"[GH][D][12][raw]=ld,3.5e1 GF=4,NA gs=1,,0 hrv_fi=-7\n"),
        [row(&[
            ("hrv_fi", -7.),
            ("gs_ch0", 1.),
            ("gs_ch2", 0.),
            ("GF_ch0", 4.),
            ("raw_ch1", 35.)
        ])]
    );
    assert_eq!(d.feed(b"[GH][D][12][hrv_fi]:ld raw:ld,NA,\n"), [row(&[])]);
    assert_eq!(
        d.feed(b"[GH][D][12]CF:0,3\nstartup\n"),
        [StructuredEvent::Unmatched, StructuredEvent::Unmatched]
    );
    for malformed in ["raw=1,", "raw=1,2,3", "raw=1,2 raw=3,4"] {
        assert_eq!(
            d.feed(format!("[GH][D][12]{malformed}\n").as_bytes()),
            [StructuredEvent::Diagnostic(CodecError::InvalidField)]
        );
    }
    assert_eq!(&d.numeric_source_order()[4..6], ["GF_ch0", "GF_ch1"]);

    let mut brackets = open("line-delimited", parse_log_delimited(AfterLiteral("#".into()), ",",
        "ch_num:ch_num,all_num:all_num,ch_id:ch_id,rawdata:rawdata,ipd_pa:ipd_pa,agc_info:agc_info", true).unwrap());
    assert_eq!(brackets.feed(b"[2026:10:12:09:43:01:731]#[ch_num]:1, [all_num]:3, [ch_id]:6, [rawdata]:344075, [ipd_pa]:3691520 [agc_info]:2621440\n"),
        [row(&[("ch_num",1.),("all_num",3.),("ch_id",6.),("rawdata",344075.),("ipd_pa",3691520.),("agc_info",2621440.)])]);
}

#[test]
fn selected_codec_grammars_remain_distinct_and_binary_rules_rejected() {
    let select = || AfterLiteral("DATA: ".into());
    let mut wave = open(
        "wave-text",
        parse_text_payload("wave-text", select(), "", "").unwrap(),
    );
    assert_eq!(
        wave.feed(b"boot 123\nDATA: ld,2e2,0\nDATA: ld;MISSING\n"),
        [
            StructuredEvent::Unmatched,
            row(&[("CH2", 200.), ("CH3", 0.)]),
            row(&[])
        ]
    );
    assert_eq!(&wave.numeric_source_order()[..3], ["CH1", "CH2", "CH3"]);

    let mut plain = open(
        "plain-text",
        parse_text_payload("plain-text", select(), "", "").unwrap(),
    );
    assert_eq!(
        plain.feed(b"uptime=10\nDATA: x=ld\nDATA: x=0\n"),
        [StructuredEvent::Unmatched, row(&[]), row(&[("x", 0.)])]
    );

    let mut json = open(
        "json-lines",
        parse_text_payload("json-lines", select(), "/x", "val").unwrap(),
    );
    assert_eq!(
        json.feed(b"boot {\"x\":3}\nDATA: {\"x\":0}\nDATA: {\"x\":\"ld\"}\n"),
        [
            StructuredEvent::Unmatched,
            row(&[("val", 0.)]),
            StructuredEvent::Diagnostic(CodecError::InvalidNumber)
        ]
    );
    for id in ["wave-binary", "justfloat", "gh-uprotocol", "gh-rpc", "rpc"] {
        let rule = LineRule::TextPayload {
            selector: select(),
            base: TextPayloadBase::WaveText,
        };
        assert!(SessionRegistry::open_config(id, 1, Some(rule)).is_err());
    }
    assert!(parse_text_payload("wave-text", RegexCapture("(.+)".into()), "", "").is_err());
    assert!(parse_text_payload("wave-text", AfterLiteral(" ".into()), "", "").is_err());
}

#[test]
fn regex_missing_is_sparse_and_explicit_text_is_not_filtered() {
    let Rule::Line(rule) = crate::simple_schema::parse(
        "line-regex",
        r"TAG (?P<x>[0-9]+|[a-z]+),(?P<y>[0-9]+|[a-z]+)(?:,(?P<z>[0-9]+))?$",
        "x:x,y:label:text,z:z",
    )
    .unwrap() else {
        panic!()
    };
    let mut d = open("line-regex", Rule::Line(rule));
    assert_eq!(
        d.feed(b"info TAG ld,ld,9\ninfo TAG 0,ld\nunmatched\n"),
        [
            StructuredEvent::Line {
                fields: vec![("z".into(), 9.)],
                text: vec![("label".into(), "ld".into())]
            },
            StructuredEvent::Line {
                fields: vec![("x".into(), 0.)],
                text: vec![("label".into(), "ld".into())]
            },
            StructuredEvent::Unmatched,
        ]
    );
    let mut regex = open(
        "wave-regex",
        Rule::Line(LineRule::WaveRegex {
            pattern: r"^TAG ([a-z]+|\d+),([a-z]+|\d+)$".into(),
        }),
    );
    assert_eq!(
        regex.feed(b"junk\nTAG ld,1\nTAG ld,missing\nTAG 0,2\n"),
        [
            StructuredEvent::Unmatched,
            row(&[("CH2", 1.)]),
            row(&[]),
            row(&[("CH1", 0.), ("CH2", 2.)])
        ]
    );
    let Session::Structured(mut plain_wave) =
        SessionRegistry::open_config("wave-text", 1, None).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        plain_wave.feed(b"boot ready\nboot 123\nld 1 2\n1 ld 2\n1 NA 2\n"),
        [
            StructuredEvent::Unmatched,
            StructuredEvent::Unmatched,
            StructuredEvent::Unmatched,
            row(&[("CH1", 1.), ("CH3", 2.)]),
            row(&[("CH1", 1.), ("CH3", 2.)])
        ]
    );
}

#[test]
fn malformed_selectors_and_named_schema_do_not_open_and_token_scans_are_bounded() {
    for bad_mapping in [
        "",
        "x:x:0",
        "x:x:257",
        "x:x:2,y:x_ch1",
        "x:a,x:b",
        "19x:x",
        "x:x:bogus",
        "x:x:text:2",
        "x:x,y:   ",
    ] {
        assert!(
            parse_log_delimited(Whole, ",", bad_mapping, true).is_err(),
            "{bad_mapping}"
        );
    }
    for bad_selector in [
        AfterLiteral("a".repeat(129)),
        RegexCapture("(?P<wrong>.+)".into()),
        RegexCapture(format!("(?P<payload>{})", "a".repeat(4096))),
    ] {
        assert!(parse_log_delimited(bad_selector, ",", "", false).is_err());
    }
    let mut decoder = open(
        "line-delimited",
        parse_log_delimited(Whole, ",", "x:x", true).unwrap(),
    );
    let mut many_keys = "x:1".to_owned();
    for _ in 0..256 {
        many_keys.push_str(",extra=0");
    }
    many_keys.push('\n');
    assert_eq!(
        decoder.feed(many_keys.as_bytes()),
        [StructuredEvent::Diagnostic(CodecError::InvalidField)]
    );
    assert_eq!(decoder.feed(b"x:3\n"), [row(&[("x", 3.)])]);
}
