use super::*;
#[test]
fn column_numbers_start_at_one_and_preserve_empty_cells() {
    let cfg = config("line-delimited", ",", "1:a,3:c,4:note:text").unwrap();
    let result = janus_services::preview_protocol(cfg, b"1,,3,hi\r\n").unwrap();
    assert_eq!(
        result.records[0].fields,
        [("a".to_owned(), 1.), ("c".to_owned(), 3.)]
    );
    assert_eq!(
        result.records[0].text,
        [("note".to_owned(), "hi".to_owned())]
    );
    assert_eq!(
        preview_lines(&result, Language::English),
        ["a = 1 · c = 3 · note = hi"]
    );
    assert!(config("line-delimited", ",", "0:bad").is_err());
}
#[test]
fn regexp_supports_names_and_numeric_captures() {
    let cfg = config(
        "line-regex",
        r"^T=(?<t>-?[0-9.]+),(.+)$",
        "t:temperature,2:note:text",
    )
    .unwrap();
    let result = janus_services::preview_protocol(cfg, b"T=-3.5,test\n").unwrap();
    assert_eq!(result.records[0].fields, [("temperature".to_owned(), -3.5)]);
    assert!(config("line-regex", "(.)", "0:bad").is_err());
    assert!(config("line-regex", "(.)", "1:value:float").is_err());
}

#[test]
fn mixed_log_preview_matches_the_configured_parser_and_preserves_column_positions() {
    let opts = Options {
        prefix: Prefix::Literal,
        parameter: "] ".into(),
        ..Options::default()
    };
    let sample = "2026-12-17 11:07:51.313] 31,2002/3/2 23:0:15,-166,ld,477";
    let mapping = "1:id,2:date:text,3:x,4:missing,5:z";
    let preview = preview_with_options("line-delimited", ",", mapping, sample, &opts).unwrap();
    let line = format!("{sample}\n");
    let cfg = config_with_options("line-delimited", ",", mapping, &opts).unwrap();
    let bound = janus_services::preview_protocol(cfg, line.as_bytes()).unwrap();
    let expected = [("id".into(), 31.), ("x".into(), -166.), ("z".into(), 477.)];
    assert_eq!(preview.records[0].fields, expected);
    assert_eq!(bound.records[0].fields, expected);
    assert_eq!(
        preview.records[0].text,
        [("date".into(), "2002/3/2 23:0:15".into())]
    );
}

#[test]
fn named_vector_preview_preserves_field_order_and_skips_only_missing_slots() {
    let opts = Options {
        named: true,
        prefix: Prefix::Regex,
        parameter: r"(?P<payload>hrv_fi=.*)".into(),
    };
    let sample =
        "[11:28:55.177] [GH][D][12]hrv_fi=302,gs=0,ld,3,CF:0,3,GF=ld,7,raw:3493064,1738303,";
    let mapping = "hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2";
    let preview = preview_with_options("line-delimited", "", mapping, sample, &opts).unwrap();
    assert_eq!(
        preview.records[0].fields,
        [
            ("hrv_fi".into(), 302.),
            ("gs_ch0".into(), 0.),
            ("gs_ch2".into(), 3.),
            ("GF_ch1".into(), 7.),
            ("raw_ch0".into(), 3493064.),
            ("raw_ch1".into(), 1738303.),
        ],
    );
    let invalid = Options {
        parameter: r"(no_named_capture)".into(),
        ..opts
    };
    assert_eq!(
        preview_with_options("line-delimited", "", mapping, sample, &invalid).unwrap_err(),
        Notice::InvalidRule
    );
}

#[test]
fn prefixed_json_preview_keeps_literal_escape_sequences() {
    let opts = Options {
        prefix: Prefix::Literal,
        parameter: "[INFO] ".into(),
        ..Options::default()
    };
    let snap = preview_with_options(
        "json-lines",
        "/a/b",
        "speed",
        r#"[INFO] {"a":{"b":3},"note":"\n"}"#,
        &opts,
    )
    .unwrap();
    assert_eq!(snap.records[0].fields, [("speed".into(), 3.)]);
}
