//! UI-only public contracts. No AppService, port enumeration or native input injection.
use janus_services::Language::{English, SimplifiedChinese};
use janus_ui::{
    Route,
    components::app_icon::IconId,
    pages::terminal::{TerminalPayload, TerminalSendFormat, parse_payload},
    state::navigation::{Rail, Tabs},
};

#[test]
fn module_entry_and_glyph_stay_paired_in_both_languages() {
    let starts = [
        (Route::Uart, "连接串口", "Connect serial"),
        (Route::Ble, "扫描与连接", "Scan and connect"),
        (Route::Tcp, "新建连接", "New connection"),
        (Route::Rtt, "新建连接", "New connection"),
        (Route::Mqtt, "连接代理", "Connect broker"),
        (Route::Plot, "打开数据源", "Open dataset"),
    ];
    for (route, zh, en) in starts {
        assert_eq!(route.pinned(SimplifiedChinese), zh);
        assert_eq!(route.pinned(English), en);
    }
    assert_eq!(Route::Dashboard.title(SimplifiedChinese), "仪表盘");
    assert_eq!(Route::Dashboard.title(English), "Dashboard");
    assert!(!Route::Dashboard.is_device());
    for route in [
        Route::Home,
        Route::Protocols,
        Route::Dashboard,
        Route::Tools,
        Route::Settings,
    ] {
        for lang in [English, SimplifiedChinese] {
            assert_eq!(route.pinned(lang), route.title(lang));
        }
    }
    assert_eq!(
        Route::ALL.map(Route::icon),
        [
            IconId::Home,
            IconId::Uart,
            IconId::Ble,
            IconId::Tcp,
            IconId::Terminal,
            IconId::Mqtt,
            IconId::Protocols,
            IconId::Dashboard,
            IconId::Plot,
            IconId::Tools,
            IconId::Settings,
        ]
    );
}

#[test]
fn stale_selection_and_duplicate_names_do_not_alias_the_pinned_entry() {
    let items = vec![(41, "Sensor A".to_string()), (92, "Sensor A".to_string())];
    let mut tabs = Tabs::from_items(items, Some(7));
    assert_eq!(tabs.selected, None);
    assert_ne!(tabs.label(41, "Sensor A"), tabs.label(92, "Sensor A"));
    for _ in 0..20 {
        for expected in [Some(41), Some(92), None] {
            tabs.selected = tabs.step(false);
            assert_eq!(tabs.selected, expected);
        }
        for expected in [Some(92), Some(41), None] {
            tabs.selected = tabs.step(true);
            assert_eq!(tabs.selected, expected);
        }
    }
    let empty = Tabs::from_items(vec![], Some(92));
    assert_eq!(empty.step(true), None);
    assert_eq!(empty.step(false), None);
}

#[test]
fn collapsed_rail_ignores_drag_and_preserves_custom_width() {
    let mut rail = Rail::default();
    let fitted = rail.intrinsic_width();
    assert_eq!(rail.width(), 56.);
    rail.toggle();
    assert_eq!(rail.width(), fitted);
    for (drag, expected) in [
        (0., fitted),
        (fitted * 1.5, fitted * 1.5),
        (990., fitted * 2.),
    ] {
        rail.resize(drag);
        rail.start_resize(rail.width() - 2., false);
        rail.toggle();
        assert!(!rail.resizing());
        rail.resize(300.);
        assert_eq!(rail.width(), 56.);
        rail.toggle();
        rail.resize(f32::NAN);
        assert_eq!(rail.width(), expected);
    }
}

#[test]
fn hex_input_filters_non_ascii_digits_and_pads_the_final_nibble() {
    let hex = |s| parse_payload(s, TerminalSendFormat::Hex);
    assert_eq!(hex("48 69"), TerminalPayload::Ready(b"Hi".to_vec()));
    let encoded = (0u8..=255)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(hex(&encoded), TerminalPayload::Ready((0u8..=255).collect()));
    for (input, expected) in [
        ("4G", vec![4]),
        ("A", vec![10]),
        ("48 6", vec![0x04, 0x86]),
        ("48 ６９", vec![0x48]),
        ("00 🛑", vec![0]),
    ] {
        assert_eq!(hex(input), TerminalPayload::Ready(expected));
    }
    assert_eq!(hex("🛑 GG"), TerminalPayload::Empty);
}
