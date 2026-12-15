use super::*;

const MINI: &str = r#"
version: 1
protocol: gh-uprotocol
pages:
  - id: query
    title: 查询
    title_en: Queries
    rows:
      - id: version
        label: 读取版本
        label_en: Read version
        capability: gh3220.version
        wire: "0x19"
        state: query
        controls:
          - id: version_kind
            widget: select
            label: 类型
            label_en: Kind
            bind: kind
            options:
              - {value: 1, label: 固件, label_en: Firmware}
          - {id: value, widget: read_only, label: 版本, label_en: Version, bind: value, format: text, source: {offset: 0, encoding: utf8_or_hex}}
          - {id: request, widget: button, label: 查询, label_en: Query}
"#;

#[test]
fn every_catalog_command_has_a_builtin_row_and_all_controls_are_declared() {
    let mut widgets = Vec::new();
    for protocol in ["gh-uprotocol", "gh-rpc"] {
        let schema = builtin(protocol).unwrap();
        assert_eq!(schema.protocol, protocol);
        assert!(schema.pages.len() > 1);
        schema.validate_complete().unwrap();
        for r in schema.pages.iter().flat_map(|p| &p.rows) {
            widgets.extend(r.controls.iter().map(|c| c.widget));
            if r.state == RowState::Query {
                assert_eq!(protocol, "gh-uprotocol");
            }
        }
    }
    for widget in [
        Widget::Label,
        Widget::Input,
        Widget::ReadOnly,
        Widget::Button,
        Widget::Select,
        Widget::Combobox,
    ] {
        assert!(widgets.contains(&widget), "{widget:?} is never declared");
    }
    assert!(builtin("plain-text").is_err());
}

#[test]
fn layout_load_does_not_grant_missing_or_unverified_capabilities() {
    let declaration = parse(MINI).unwrap();
    assert!(declaration.validate_complete().is_err());
    for edited in [
        MINI.replace("gh3220.version", "gh3220.reg_write"),
        MINI.replace("gh3220.version", "anything.raw"),
        MINI.replace("gh3220.version", "gh3036.version"),
        MINI.replace("value: 1,", "value: 255,"),
        MINI.replace("0x19", "0x03"),
        MINI.replace("bind: kind", "bind: arbitrary"),
        MINI.replace("state: query", "state: receive"),
        MINI.replace("widget: select", "widget: button"),
        MINI.replace("widget: select", "widget: script"),
        MINI.replace("state: query", "state: query\n        payload: danger"),
    ] {
        assert!(
            parse(&edited).is_err(),
            "unexpected accepted layout: {edited}"
        );
    }
    let rpc_preview = MINI
        .replace("gh-uprotocol", "gh-rpc")
        .replace("gh3220.version", "gh3036.version")
        .replace("state: query", "state: preview")
        .replace("0x19", "GH3X_GetVersion");
    assert!(parse(&rpc_preview).is_ok());
    assert!(parse(&rpc_preview.replace("state: preview", "state: query")).is_err());
}

#[test]
fn version_limits_and_yaml_features_are_checked_before_loading() {
    assert!(parse(&"x".repeat(MAX_BYTES + 1)).is_err());
    for suffix in [
        "\n---\n{}",
        "\n%YAML 1.1",
        "\nother: &anchor x",
        "\nx: *anchor",
        "\nx: !Script x",
    ] {
        assert!(parse(&(MINI.to_owned() + suffix)).is_err());
    }
    for edited in [
        MINI.replace("version: 1", "version: 23"),
        MINI.replace("version: 1", "version: 1\nversion: 1"),
        MINI.replace("id: query", "id: ../query"),
        MINI.replace("id: request", "id: value"),
        MINI.replace("format: text", "format: command"),
        MINI.replace("offset: 0", "offset: 4096"),
        MINI.replace("encoding: utf8_or_hex", "length: 0, encoding: hex"),
        MINI.replace("encoding: utf8_or_hex", "length: 2, encoding: be_u32"),
        MINI.replace("widget: read_only", "widget: label"),
    ] {
        assert!(parse(&edited).is_err());
    }
    let mut duplicate = parse(MINI).unwrap();
    let mut page = duplicate.pages[0].clone();
    page.id = "other".into();
    duplicate.pages.push(page);
    assert!(duplicate.validate().is_err());
}

#[test]
fn editable_function_masks_can_only_come_from_the_semantic_catalog() {
    for (protocol, expected) in [("gh-uprotocol", 5), ("gh-rpc", 2)] {
        let schema = builtin(protocol).unwrap();
        let options = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .flat_map(|r| &r.controls)
            .filter(|c| c.options_from.as_deref() == Some("protocol_functions"))
            .collect::<Vec<_>>();
        assert_eq!(options.len(), expected);
        assert!(
            options
                .iter()
                .all(|c| c.widget == Widget::Combobox && c.options.is_empty())
        );
    }
    let field = "{id: value, widget: combobox, label: Functions, label_en: Functions, bind: function_mask, format: function_mask, options_from: protocol_functions}";
    let layout = MINI
        .replace("state: query", "state: unavailable")
        .replace("{id: value, widget: read_only, label: 版本, label_en: Version, bind: value, format: text, source: {offset: 0, encoding: utf8_or_hex}}", field);
    assert!(parse(&layout).is_ok());
    for invalid in [
        field.replace(
            "options_from: protocol_functions",
            "options_from: device_url",
        ),
        field.replace(", options_from: protocol_functions", ""),
        field.replace("widget: combobox", "widget: input"),
        field.replace("widget: combobox", "widget: select"),
        field.replace(
            "protocol_functions}",
            "protocol_functions, options: [{value: 16, label: Test, label_en: Test}]}",
        ),
    ] {
        assert!(parse(&layout.replace(field, &invalid)).is_err());
    }
}
