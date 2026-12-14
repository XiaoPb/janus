use super::*;
use crate::{capabilities::preview, gh_rpc, gh3220, session::BinaryMessage};
const V2: &str = r#"version: "2.0"
chip: gh3220
protocol: {id: gh-uprotocol, version: 1}
unknown_function: observe_only
csv_profiles:
  legacy: {template: gh3220_v1, timestamp: device_or_empty}
  compact:
    info_row: 1
    info: "Version: GH3220"
    header_row: 0
    data_start_row: 3
    delimiter: ","
    encoding: utf-8
    columns:
      - {name: FRAME_ID, source: frame_id}
      - {name: HostRxMs, source: host_rx_ms}
      - {name: "CH{0-3}", source: "raw[{i}]"}
functions:
  - {id: 1, name: HR, label: 心率, csv: legacy}
  - {id: 6, name: SPO2, label: 血氧, csv: compact}
commands:
  - capability: gh3220.version
    group: 查询
    label: 读版本
    fields: [{id: kind, widget: select, options: [fw, protocol, chip, drv]}]
  - capability: gh3220.reg_read
    group: 寄存器
    fields: [{id: addr, widget: hex16}, {id: count, widget: integer, min: 1, max: 16}]
  - {capability: gh3220.reg_write, group: 寄存器}
  - {capability: gh3220.start, group: 采样}
  - {capability: gh3220.stop, group: 采样}
"#;

#[test]
fn attachments_preserve_interleaved_columns() {
    for (id, n, f, hr) in [("gh-uprotocol", 136, 20, 30), ("gh-rpc", 176, 17, 46)] {
        let p = builtin(id).unwrap();
        assert_eq!(p.functions.len(), f);
        let csv = &p.functions[0].csv;
        assert_eq!(csv.columns.len(), n);
        assert_eq!(csv.columns[hr - 1], "REF_RESULT0");
        assert_eq!(csv.columns[hr + 4], "REF_RESULT5");
        if n == 136 {
            for (idx, name) in [
                (21, "CH15"),
                (89, "CH16"),
                (105, "ALGO_RESULT8"),
                (113, "AGC_INFO_CH16"),
                (136, "TEMP_CH3"),
            ] {
                assert_eq!(csv.columns[idx - 1], name)
            }
            assert_eq!(p.warnings.len(), 2);
        } else {
            assert_eq!(csv.columns[77], "Rawdata0");
            assert_eq!(csv.columns[175], "GYRO_Z")
        }
    }
}
#[test]
fn reject_yaml_expansion_and_authority_changes() {
    for (source, old, new) in [
        (V2, "gh3220.version", "gh3220.sendRaw"),
        (V2, "gh3220.version", "gh3220.start"),
        (V2, "gh-uprotocol", "gh-rpc"),
        (V2, "device_or_empty", "host_time"),
        (V2, "CH{0-3}", "CH{0-65535}"),
        (V2, "CH{0-3}", "CH{5-2}"),
        (V2, "header_row: 0", "header_row: 1"),
        (V2, "max: 16", "max: 17"),
        (V2, "observe_only", "auto"),
        (V2, "chip: gh3220", "chip: gh3220\nchip: gh3220"),
        (V2, "group: 查询", "group: 查询\n    raw: AA"),
        (V2, "chip: gh3220", "chip: &x gh3220"),
        (V2, "chip: gh3220", "chip: !!str gh3220"),
        (
            Chip::Gh3220.template(),
            "REF_RESULT0: 30",
            "REF_RESULT0: 31",
        ),
        (
            Chip::Gh3220.template(),
            "led_cur rent_sum:",
            "led_current_sum: {}\n  led_cur rent_sum:",
        ),
    ] {
        assert!(parse(&source.replace(old, new)).is_err(), "{new}")
    }
    assert!(parse(&format!("{V2}---\n{V2}")).is_err());
    assert!(parse(&" ".repeat(262145)).is_err());
}
#[test]
fn project_rows_no_fabricated_time_or_zero() {
    let p = parse(V2).unwrap();
    let wire = gh3220::encode_command(
        11,
        &[
            6, 0, 0, 0, 0, 17, 0, 15, 7, 0, 0, 0, 0, 0, 0, 0, 2, 5, 2, 0, 0, 0, 0,
        ],
    )
    .unwrap();
    let d = gh3220::Decoder::default().push_decoded(&wire);
    let s = &d[0].records[0];
    let row = p.functions[1].csv.project_3220(s, 99).unwrap();
    assert_eq!(row.cells, [Some(7), Some(99), Some(0), Some(2), None, None]);
    assert_eq!(row.unmapped, 1);
    let row = p.functions[0].csv.project_3220(s, 99).unwrap();
    assert_eq!(
        (row.cells[0], row.cells[21], row.cells[23]),
        (None, None, Some(0))
    );
    let p = builtin("gh-rpc").unwrap();
    let plan = &p.functions[0].csv;
    let mut s = gh_rpc::Sample {
        frame_cnt: 20,
        timestamp: Some(u64::MAX),
        rawdata: vec![-7],
        ..Default::default()
    };
    assert!(plan.project_3036(&s, 23).is_err());
    s.id = Some(0);
    let row = plan.project_3036(&s, 23).unwrap();
    assert_eq!(row.cells[0], Some(i128::from(u64::MAX)));
    assert_eq!(row.cells[77], Some(-7));
}
#[test]
fn typed_command_query_and_allowlist() {
    let p = parse(V2).unwrap();
    let r = preview(&p, "gh3220.version", Some(1), 1).unwrap();
    assert_eq!(r.bytes, [170, 17, 25, 1, 1, 236]);
    for payload in [vec![1], vec![1, 2, 0], vec![2, 1, 0], vec![1, 0]] {
        assert!(
            r.matcher
                .matches(&BinaryMessage::UProtocol { cmd: 25, payload })
                .is_none()
        )
    }
    assert_eq!(
        r.matcher
            .matches(&BinaryMessage::UProtocol {
                cmd: 25,
                payload: vec![1, 1, 42]
            })
            .unwrap()
            .value,
        [42]
    );
    assert!(preview(&p, "gh3220.version", Some(10), 1).is_err());
    for id in ["gh-rpc", "gh-uprotocol"] {
        let p = builtin(id).unwrap();
        for c in &p.commands {
            let result = preview(&p, &c.id, c.options.first().copied(), 5);
            assert_eq!(result.is_ok(), c.disabled_reason.is_none(), "{}", c.id);
        }
    }
}
#[test]
fn typed_command_rpc_requires_secure_return_not_request() {
    let p = builtin("gh-rpc").unwrap();
    let r = preview(&p, "gh3036.version", Some(1), 5).unwrap();
    assert_eq!(
        r.bytes,
        [
            170, 17, 20, 222, 15, 71, 72, 51, 88, 95, 71, 101, 116, 86, 101, 114, 115, 105, 111,
            110, 5, 89, 1, 203
        ]
    );
    let response = |invoke| {
        BinaryMessage::Rpc(
            crate::rpc::RpcFrame::command(
                b"GH3X_GetVersion",
                None,
                None,
                &[25, 2, 25, invoke, 93, 2, 65, 66],
            )
            .unwrap(),
        )
    };
    assert_eq!(r.matcher.matches(&response(5)).unwrap().value, [65, 66]);
    assert!(r.matcher.matches(&response(6)).is_none());
}

#[test]
fn profile_legacy_repack_preserves_zero_and_high_timestamp() {
    let p = builtin("gh-rpc").unwrap();
    let s = gh_rpc::Sample {
        id: Some(1),
        timestamp: Some(u64::MAX),
        agc_info: vec![(0xff19_1234, 0x80), (0, 0)],
        ..Default::default()
    };
    let row = p.functions[1].csv.project_3036(&s, 99).unwrap();
    assert_eq!(row.cells[109], Some((375 << 16) | 0x1234));
    assert_eq!(row.cells[141], Some((125 << 12) | 250));
    assert_eq!(row.cells[142], Some(0));
    assert_eq!(row.cells[143], None);
    assert_eq!(row.cells[0], Some(i128::from(u64::MAX)));
}
