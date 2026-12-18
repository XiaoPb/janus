use super::*;
fn decode(id: &str, p: &str, m: &str, bytes: &[u8]) -> Vec<Row> {
    let mut d = Decoder::new(id, p, m).unwrap();
    let mut rows = vec![];
    for chunk in bytes.chunks(1) {
        d.feed_into(chunk, |event| {
            if let StructuredEvent::Line { fields, .. } = event {
                rows.push(fields)
            }
        });
        assert!(d.pending.len() <= TEXT_MAX);
    }
    rows
}
#[test]
fn text_styles_reject_mixed_or_diagnostic_lines() {
    let rows=decode("wave-text","","",b"12:30\r\nx==5\nboot ok\n1,2,3\npid:1; 2\t3\rADC=0x3FF temp = -0b101\r\nx : 2 , y : 5\ry:3\nx:1,x:2\nx:1,2,b:3\n1,y:5\n1,,3\nNaN\ninf\n");
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0], rows[1]);
    assert_eq!(rows[1][2], ("CH3".into(), 3.));
    assert_eq!(rows[2], [("ADC".into(), 1023.), ("temp".into(), -5.)]);
    assert_eq!(rows[3], [("x".into(), 2.), ("y".into(), 5.)]);
    assert_eq!(rows[4], [("y".into(), 3.)]);
    assert_eq!(rows[5], [("CH1".into(), 1.), ("CH3".into(), 3.)]);
    let mut long = vec![b'1'; 8192];
    long.extend(b"\r2\n");
    assert_eq!(decode("wave-text", "", "", &long).len(), 1);
}
#[test]
fn regex_modes() {
    assert_eq!(
        decode(
            "wave-regex",
            r"T=(?<T>[-\d.]+).*H=(\d+)",
            "",
            b"T=23.5C H=45%\n"
        )[0],
        [("T".into(), 23.5), ("CH2".into(), 45.)]
    );
    assert_eq!(
        decode("wave-regex", r"0x\w+|-?\d+", "", b"ADC=0xFF y=-5\n")[0],
        [("CH1".into(), 255.), ("CH2".into(), -5.)]
    );
    assert!(Decoder::new("wave-regex", "[", "").is_err());
}
#[test]
fn float_sync_drops_first_segment_and_recovers() {
    let mut b = vec![];
    for part in [
        1f32.to_le_bytes().to_vec(),
        vec![1, 2],
        f32::NAN.to_le_bytes().to_vec(),
        vec![4; 512],
        (-2.5f32).to_le_bytes().to_vec(),
    ] {
        b.extend(part);
        b.extend(TAIL);
    }
    assert_eq!(
        decode("justfloat", "", "", &b),
        [vec![("CH1".into(), -2.5)]]
    );
}
#[test]
fn packed_layouts() {
    let b = [
        0, 0xaa, 0xaa, 0x55, 0xff, 0xfe, 0, 1, 2, 0, 0, 0, 0x80, 0x3f,
    ];
    let rows = decode("wave-binary", ">2h<xBf", "AA 55", &b);
    assert_eq!(
        rows[0].iter().map(|p| p.1).collect::<Vec<_>>(),
        [-2., 1., 0., 1.]
    );
    assert_eq!(decode("wave-binary", "bB", "", &[255; 4]).len(), 2);
    assert_eq!(
        decode("wave-binary", "bB", "", &[255; 2])[0],
        [("CH1".into(), -1.), ("CH2".into(), 255.)]
    );
    for spec in ["", "0b", "257xB", "33B", "255xh", "x", "P", "2", "2<B"] {
        assert!(Layout::new(spec, "").is_none())
    }
    assert!(Layout::new("32Q", &"AA".repeat(16)).is_some());
    assert!(Layout::new("B", &"AA".repeat(17)).is_none());
    assert!(Layout::new("B", "A").is_none());
}
#[test]
fn channel_budget_is_per_session_and_does_not_renumber() {
    let mut input = (0..33).map(|n| format!("a{n}:{n}\n")).collect::<String>();
    input.push_str("a0:10\n");
    let rows = decode("wave-text", "", "", input.as_bytes());
    assert_eq!(rows.len(), 33);
    assert_eq!(rows[32], [("a0".into(), 10.)]);
    assert_eq!(decode("wave-text", "", "", b"a32:1\n").len(), 1);
}

#[test]
fn source_order_of_optional_wave_regex_and_numbered_formats() {
    let d = Decoder::new("wave-regex", r"(?<zz>-?\d+)?x(?<aa>\d+)", "").unwrap();
    assert_eq!(d.numeric_source_order(), ["zz", "aa"]);
    assert_eq!(
        decode("wave-regex", r"(?<zz>-?\d+)?x(?<aa>\d+)", "", b"x2\n1x3\n"),
        [
            vec![("aa".into(), 2.)],
            vec![("zz".into(), 1.), ("aa".into(), 3.)]
        ]
    );
    for (id, layout) in [
        ("justfloat", ""),
        ("wave-binary", "16B"),
        ("wave-regex", "-?\\d+"),
    ] {
        let d = Decoder::new(id, layout, "").unwrap();
        assert_eq!(d.numeric_source_order()[9], "CH10");
    }
    assert!(
        Decoder::new("wave-text", "", "")
            .unwrap()
            .numeric_source_order()
            .is_empty()
    );
}
