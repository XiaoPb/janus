use super::*;
#[test]
fn bytes_cover_encoding_eol_crc_and_escapes() {
    assert_eq!(
        compile_bytes("123456789", "text", "utf8", "", "crc16/modbus").unwrap(),
        b"123456789\x37\x4b"
    );
    assert_eq!(
        compile_bytes(r"A\x00\\\t", "escaped", "utf8", "CRLF", "").unwrap(),
        b"A\0\\\t\r\n"
    );
    assert_eq!(
        compile_bytes("0A FF", "HEX", "", "", "sum8").unwrap(),
        [10, 255, 9]
    );
    assert_eq!(
        compile_bytes("中文", "text", "gbk", "", "").unwrap(),
        [0xd6, 0xd0, 0xce, 0xc4]
    );
    assert!(compile_bytes("😀", "text", "GBK", "", "").is_err());
    assert!(compile_bytes("abc", "hex", "", "", "").is_err());
}
#[test]
fn earliest_end_then_rule_order_then_start() {
    let m = Matcher::new("regex", "ab+c|ab+|b").unwrap();
    assert_eq!(m.find(b"zabbbcx"), Some(1..3));
    let earlier = Matcher::new("hex", "?? 61").unwrap();
    assert_eq!(first_match(&[m.clone(), earlier], b"zab"), Some((1, 0..2)));
    assert_eq!(
        first_match(&[Matcher::new("text", "b").unwrap(), m], b"zab"),
        Some((0, 2..3))
    );
    assert_eq!(
        Matcher::new("wildcard", "a*b").unwrap().find(b"a\n\xffb"),
        Some(0..4)
    );
    for pattern in ["", "a*", "(a)\\1", "a$", "a{999999999}"] {
        assert!(Matcher::new("regex", pattern).is_err());
    }
}
#[test]
fn expanded_snapshot_is_bounded_and_rejects_crossing() {
    use Step::*;
    let mut steps = vec![
        Label("a".into()),
        Send(vec![1]),
        Label("b".into()),
        Wait(5),
        Repeat {
            label: "b".into(),
            total: 2,
        },
        Repeat {
            label: "a".into(),
            total: 2,
        },
    ];
    let frozen = compile_sequence(&steps).unwrap();
    steps[1] = Send(vec![2]);
    assert_eq!(
        frozen,
        [
            Send(vec![1]),
            Wait(5),
            Wait(5),
            Send(vec![1]),
            Wait(5),
            Wait(5)
        ]
    );
    steps.swap(4, 5);
    assert!(compile_sequence(&steps).is_err());
    assert!(
        compile_sequence(&[
            Label("a".into()),
            Wait(1),
            Repeat {
                label: "a".into(),
                total: u32::MAX
            }
        ])
        .is_err()
    );
    assert!(compile_sequence(&[Send(vec![3]), Wait(0)]).is_err());
}
#[test]
fn library_roundtrip_backup_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.json");
    let mut lib = Library::load(&path).unwrap();
    lib.save(&path).unwrap();
    let c = Command {
        id: "cmd".into(),
        revision: 1,
        body: "AT".into(),
        ..Default::default()
    };
    lib.commands.push(c.clone());
    lib.save(&path).unwrap();
    assert_eq!(Library::load(&path).unwrap(), lib);
    assert_eq!(
        Library::load(&dir.path().join("library.json.bak")).unwrap(),
        Library::default()
    );
    lib.commands.push(c);
    assert!(lib.save(&path).is_err());
    lib.commands.pop();
    assert_eq!(Library::load(&path).unwrap(), lib);
    std::fs::write(&path, b"bad").unwrap();
    assert!(lib.save(&path).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"bad");
}
