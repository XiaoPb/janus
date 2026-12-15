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
