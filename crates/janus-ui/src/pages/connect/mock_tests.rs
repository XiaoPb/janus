use super::device_mock::*;
use super::recording::Phase;
#[test]
fn open_cancel_late_success() {
    for k in ["uart", "ble", "tcp", "mqtt"] {
        let mut m = Mock::default();
        let late = m.begin(k).unwrap();
        assert_eq!(m.begin(k), None);
        m.land.get_mut(k).unwrap().pending = None;
        let req = m.begin(k).unwrap();
        m.complete(k, late);
        assert!(m.sessions.is_empty());
        assert_eq!(m.released, 1);
        m.complete(k, req);
        assert_eq!(m.begin(k), None);
        assert_eq!(m.sessions.len(), 1);
        m.land.get_mut(k).unwrap().selected =
            targets(k).iter().position(|t| t.failure.is_some()).unwrap();
        let bad = m.begin(k).unwrap();
        m.complete(k, bad);
        assert!(!m.land[k].message.is_empty());
        assert!(m.close(k, req));
        assert!(m.sessions.is_empty());
    }
}
#[test]
fn recording_partial_and_reconnect() {
    let mut m = Mock::default();
    let a = m.begin("uart").unwrap();
    m.complete("uart", a);
    let mut b = Session::new(44, "uart", 1);
    b.recording.sinks[0].selected = false;
    assert!(b.recording.start(true).is_err());
    b.recording.sinks[1].selected = true;
    b.recording.start(true).unwrap();
    b.tick(10);
    let s = m.sessions.get_mut(&a).unwrap();
    s.recording.sinks[1].selected = true;
    s.recording.start(true).unwrap();
    s.pause();
    s.clear();
    s.tick(100);
    assert!(s.paused.as_ref().unwrap().is_empty());
    assert!(s.recording.sinks[0].bytes > 0);
    let pos = s.recording.sinks[0].synced;
    s.recording.fail(Some(0), "队列满");
    s.tick(200);
    assert_eq!(s.recording.sinks[0].synced, pos);
    let latest = s.recording.sinks[1].synced;
    assert!(latest > pos);
    s.lost();
    s.tick(300);
    assert_eq!(s.recording.sinks[1].synced, latest);
    assert_eq!(s.recording.phase, Phase::Waiting);
    s.reconnect();
    s.tick(400);
    assert_eq!(s.recording.sinks[1].segment, 2);
    assert_eq!(s.recording.sinks[0].segment, 1);
    assert!(!m.close("uart", a));
    let s = m.sessions.get_mut(&a).unwrap();
    s.recording.stop();
    s.recording.flush(false);
    assert!(!m.close("uart", a));
    let s = m.sessions.get_mut(&a).unwrap();
    s.recording.stop();
    s.tick(500);
    assert!(s.online);
    assert!(m.close("uart", a));
    assert_eq!(b.recording.sinks[0].bytes, 0);
    b.recording.fail(None, "磁盘满");
    assert_eq!(b.recording.phase, Phase::Failed);
}
#[test]
fn live_hex_validation_recovers_without_changing_text_or_appending_eol() {
    for kind in ["uart", "mqtt", "tcp"] {
        let mut s = Session::new(1, kind, 0);
        s.send_hex = true;
        s.eol = 3;
        for draft in ["", " ", "GG", &"A".repeat(4098)] {
            let reason = s.hex_error(draft).unwrap();
            assert_eq!(s.send(s.epoch, draft, 1), Err(reason));
            assert_eq!(s.tx, 0);
            assert!(s.history.is_empty() && s.lines.is_empty());
        }
        assert_eq!(s.hex_error("41 42"), None);
        s.send(s.epoch, "41 42", 2).unwrap();
        assert_eq!(s.lines.back().unwrap().data, b"AB");
        assert_eq!(s.tx, 2);
        s.send(s.epoch, "41 54 0", 3).unwrap();
        assert_eq!(s.lines.back().unwrap().data, [0x04, 0x15, 0x40]);
        s.send_hex = false;
        assert_eq!(s.hex_error("GG"), None);
        s.send(s.epoch, "GG", 3).unwrap();
        assert_eq!(s.lines.back().unwrap().data, b"GG\r\n");
    }
}

#[test]
fn send_format_epoch_and_isolation() {
    let mut a = Session::new(1, "uart", 0);
    let b = Session::new(2, "uart", 1);
    a.send_hex = true;
    for v in ["", "G", " "] {
        assert!(a.send(1, v, 0).is_err())
    }
    a.send(1, "48 69", 10).unwrap();
    assert_eq!(a.lines.back().unwrap().data, b"Hi");
    a.send_hex = false;
    a.eol = 3;
    a.send(1, "OK", 11).unwrap();
    assert_eq!(a.tx, 6);
    a.lost();
    a.reconnect();
    assert!(a.send(1, "old", 12).is_err());
    assert_eq!(a.tx, 6);
    for n in 0..2010 {
        a.send(2, &n.to_string(), 20).unwrap()
    }
    assert_eq!(a.history.len(), 10);
    assert_eq!(a.lines.len(), 2000);
    assert_eq!(a.dropped, 12);
    assert_eq!(b.lines.len(), 0);
}
#[test]
fn route_constraints_and_config_generation() {
    let mut tcp = Session::new(1, "tcp", 1);
    assert!(!tcp.can_send());
    tcp.route = 1;
    assert!(tcp.can_send());
    assert!(tcp.apply("65536").is_err());
    let mut ble = Session::new(2, "ble", 0);
    assert!(!ble.can_send());
    ble.route = 1;
    ble.lost();
    ble.reconnect();
    assert!(!ble.can_send());
    assert!(ble.apply("10").is_err());
    let mut mqtt = Session::new(3, "mqtt", 0);
    assert!(mqtt.apply("lab/+/temp").is_err());
    assert!(mqtt.apply("lab/a/cmd").is_ok());
}

#[test]
fn mock_serial_config_accepts_nonzero_u32_but_other_limits_stay() {
    let mut uart = Session::new(1, "uart", 0);
    for rate in ["4000001", "12000000", "4294967295"] {
        assert!(uart.apply(rate).is_ok());
    }
    for rate in ["0", "4294967296", "-1", "1.5"] {
        assert!(uart.apply(rate).is_err());
    }
    let mut tcp = Session::new(2, "tcp", 0);
    assert!(tcp.apply("65536").is_err());
    let mut ble = Session::new(3, "ble", 0);
    assert!(ble.apply("121").is_err());
}

#[test]
fn discovery_filter_matches_endpoint_metadata() {
    for (k, q, n) in [
        ("uart", "com7 cp210X", 1),
        ("ble", "uart 38:93", 1),
        ("tcp", "127.0.0.1 9001", 2),
        ("mqtt", "QA.EXAMPLE", 1),
    ] {
        let results = targets(k)
            .iter()
            .enumerate()
            .filter(|(_, t)| matches_query(t, q))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert_eq!(results, [n]);
        assert!(targets(k).iter().all(|t| matches_query(t, " ")));
        assert!(
            !targets(k)
                .iter()
                .any(|t| matches_query(t, "absent-endpoint"))
        );
    }
}
#[test]
fn compose_gestures_do_not_submit_newlines_or_ime() {
    assert!(should_send(false, false));
    assert!(!should_send(true, false));
    assert!(!should_send(false, true));
    assert!(!should_send(true, true));
    let mut s = Session::new(2, "tcp", 0);
    s.eol = 0;
    s.send(1, "first\nsecond", 10).unwrap();
    assert_eq!(s.lines[0].data, b"first\nsecond");
}
#[test]
fn frozen_log_is_stable_during_eviction() {
    let mut s = Session::new(1, "uart", 0);
    s.tick(10);
    s.pause();
    for i in 1..=2002 {
        s.tick(10 + i)
    }
    assert_eq!(s.lines.len(), 2000);
    assert_eq!(s.paused.as_ref().unwrap()[0].seq, 1);
    let rx = s.rx;
    s.clear();
    assert_eq!(s.rx, rx);
    s.pause();
    s.tick(5000);
    assert_eq!(s.lines.len(), 1);
}

// UI-07 / UART-01, BLE-01, TCP-01 and MQTT-01.
#[test]
fn profiles_are_validated_before_open_and_scans_have_leases() {
    use super::profiles::{OptionKey, Profile};
    let mut m = Mock::default();
    let mut p = Profile::sample("uart", 0);
    p.stop = 2;
    assert_eq!(m.begin_profile("uart", &p), None);
    p.bits = 5;
    p.rts = true;
    p.select(OptionKey::Flow, 1);
    assert!(!p.rts);
    let id = m.begin_profile("uart", &p).unwrap();
    m.complete("uart", id);
    assert_eq!(m.sessions[&id].profile, p);
    assert!(m.close("uart", id));
    let id = m.begin_profile("uart", &p).unwrap();
    m.complete("uart", id);
    assert_eq!(m.land["uart"].recent.len(), 1);
    let mut ble = Landing::default();
    ble.toggle_scan();
    let generation = ble.scan_gen;
    assert!(ble.discovered(generation));
    ble.toggle_scan();
    assert!(!ble.discovered(generation));
    ble.toggle_scan();
    assert!(!ble.discovered(generation));
    assert_eq!(ble.results, 1); // Resume retains the previous discovery.
    let mut tcp = Profile::sample("tcp", 0);
    tcp.port = "65536".into();
    assert_eq!(m.begin_profile("tcp", &tcp), None);
    tcp.port = "65535".into();
    let first = m.begin_profile("tcp", &tcp).unwrap();
    m.complete("tcp", first);
    tcp.host = "192.0.2.91".into();
    let other = m.begin_profile("tcp", &tcp).unwrap();
    m.complete("tcp", other);
    assert_ne!(first, other);
    let mut mqtt = Profile::sample("mqtt", 1);
    mqtt.tls = false;
    assert!(mqtt.verify("mqtt", 1).is_err());
    mqtt.auth = false;
    mqtt.host = "user:password@localhost".into();
    assert!(mqtt.verify("mqtt", 1).is_err());
}
// UI-08 / DBG-02 and U5 staged defaults.
#[test]
fn each_session_enforces_both_display_budgets_independently() {
    let mut a = Session::new(1, "uart", 0);
    let b = Session::new(2, "uart", 1);
    a.max_bytes = 6;
    a.max_lines = 2;
    for n in [3, 4, 1, 2] {
        a.ingest(1, false, vec![1; n], 0, "stream".into());
    }
    assert_eq!((a.rx, a.buffered, a.lines.len(), a.dropped), (10, 3, 2, 2));
    assert_eq!(b.max_lines, 2000);
    a.clear();
    assert_eq!(a.buffered, 0);
}

// UI-07/08 · BLE-01, MQTT-01, DBG-04
#[test]
fn subscriptions_and_characteristics_follow_the_current_epoch() {
    let mut s = Session::new(1, "ble", 0);
    s.route = 3;
    assert!(!s.can_send());
    s.route = 1;
    assert!(s.send(1, &"x".repeat(185), 0).is_err());
    s.command = true;
    s.send(1, "hello", 1).unwrap();
    assert!(s.lines[0].route.ends_with("Command"));
    s.notify = true;
    s.lost();
    s.reconnect();
    assert!(!s.notify && !s.can_send());
    s.route = 2;
    assert!(s.route_label().ends_with("#2"));
    let mut a = Session::new(2, "mqtt", 0);
    let mut b = Session::new(3, "mqtt", 1);
    for bad in ["", "bad#/x", "x/#/a", "lab/t+", "bad\0"] {
        assert!(a.subscribe_filter(bad, 1).is_err())
    }
    a.publish_qos = 2;
    a.subscribe_filter("lab/+/temp", 2).unwrap();
    assert_eq!(a.subscriptions[0].granted, Some(1));
    assert!(a.lines[0].route.contains("保留"));
    assert!(a.subscribe_filter("test/#", 3).is_err());
    assert!(a.online);
    a.tick(4);
    b.tick(4);
    assert!(a.lines[1].route.contains("新消息"));
    assert!(b.lines.is_empty());
    a.send(1, "query", 5).unwrap();
    assert!(a.receipt.contains("PUBCOMP"));
    a.simulate_timeout = true;
    a.send(1, "query", 6).unwrap();
    let tx = a.tx;
    a.lost();
    a.reconnect();
    a.tick(8);
    assert_eq!(a.tx, tx);
    assert!(!a.notify);
}
// DBG-03 / DBG-07
#[test]
fn history_restores_unsent_draft_without_resending() {
    let mut a = Session::new(4, "uart", 0);
    a.send(1, "first", 0).unwrap();
    a.send(1, "second", 1).unwrap();
    assert_eq!(a.recall(true, "draft".into()).unwrap(), "second");
    assert_eq!(a.recall(true, "second".into()).unwrap(), "first");
    assert_eq!(a.recall(false, "first".into()).unwrap(), "second");
    assert_eq!(a.recall(false, "second".into()).unwrap(), "draft");
    assert_eq!(a.seq, 2);
}

// UI-09 · REC-01–06, E2E-01
#[test]
fn preflight_failures_do_not_create_partial_recordings() {
    let mut s = Session::new(1, "tcp", 0);
    s.recording.sinks[1].selected = true;
    for failure in 1..=3 {
        s.recording.preflight = failure;
        assert!(s.recording.start(true).is_err());
        assert_eq!(s.recording.serial, 0);
        assert!(!s.recording.locked())
    }
    s.recording.preflight = 0;
    s.recording.start(true).unwrap();
    s.tick(100);
    s.disconnect();
    assert!(!s.can_send());
    assert_eq!(s.recording.phase, Phase::Draining);
    s.tick(200);
    assert!(!s.online);
    s.reconnect();
    s.tick(300);
    assert_eq!(s.recording.phase, Phase::Stopped);
    s.recording.start(true).unwrap();
    assert_eq!(s.recording.serial, 2);
    assert_eq!(s.recording.sinks[0].bytes, 0)
}

#[test]
fn gatt_choices_do_not_cross_devices_or_write_battery() {
    let mut a = Session::new(1, "ble", 0);
    let b = Session::new(2, "ble", 1);
    a.select_rx(true);
    a.select_write(2, true);
    assert!(a.indicate && !a.notify && a.command);
    a.tick(1);
    assert!(a.lines.is_empty());
    a.toggle_notifications();
    a.select_rx(false);
    assert!(a.indicate && a.notify);
    a.toggle_notifications();
    a.select_write(3, false);
    assert_eq!(a.route, 2);
    a.select_rx(false);
    assert!(!a.indicate && !a.notify);
    assert!(!b.notify && !b.command && b.route == 0);
    a.lost();
    a.select_rx(true);
    a.select_write(1, false);
    assert!(!a.notify && a.route == 0);
}

#[test]
fn requested_granted_and_rejected_filters_are_distinct() {
    let mut s = Session::new(1, "mqtt", 0);
    s.request_qos = 2;
    let i = s.request_filter("room/+/temp", None).unwrap();
    assert_eq!(s.subscriptions[i].status(), "等待 SUBACK");
    s.request_qos = 0;
    s.suback(i, 1).unwrap();
    assert_eq!(s.subscriptions[i].status(), "已降级");
    assert_eq!(s.subscriptions[i].requested, 2);
    assert_eq!(s.publish_qos, 1);
    assert!(s.route_label().contains("QoS 1"));
    assert_eq!(s.subscriptions[i].granted, Some(1));
    assert!(s.request_filter("bad/#/child", Some(i)).is_err());
    assert_eq!(s.subscriptions[i].filter, "room/+/temp");
    s.request_filter("test/#", Some(i)).unwrap();
    assert!(s.suback(i, 2).is_err());
    assert_eq!(s.subscriptions[i].status(), "未授权");
    assert!(!s.notify);
    s.lost();
    assert!(s.suback(i, 3).is_err());
    s.reconnect();
    for invalid in ["room/+", "room/#"] {
        s.applied = invalid.into();
        assert!(s.send(s.epoch, "x", 4).is_err());
    }
}

#[test]
fn explicit_profile_choices_respect_device_constraints() {
    use super::profiles::{OptionKey::*, Profile};
    let mut p = Profile::sample("uart", 0);
    p.select(Bits, 0);
    p.select(Stop, 2);
    assert_eq!(p.stop, 2);
    p.select(Bits, 3);
    p.select(Stop, 2);
    assert_eq!(p.stop, 0);
    p.select(Flow, 1);
    p.select(Rts, 1);
    assert!(!p.rts);
    p.select(Parity, 2);
    p.select(Parity, 2);
    assert_eq!(p.parity, 2);
    assert!(!p.options("tcp", 1).contains(&Retry));
    assert!(p.options("ble", 0).is_empty());
    let mut p = Profile::sample("mqtt", 0);
    p.select(Tls, 0);
    assert!(p.verify("mqtt", 0).is_err());
    p.select(Auth, 0);
    assert!(p.verify("mqtt", 0).is_ok());
}

#[test]
fn listener_choice_only_changes_destination() {
    let mut s = Session::new(1, "tcp", 1);
    s.select_peer(2);
    s.select_peer(3);
    assert_eq!(s.route, 2);
    assert!(s.lines.is_empty());
    assert_eq!(s.route_label(), "127.0.0.1:50826");
    s.lost();
    s.select_peer(1);
    assert_eq!(s.route, 0);
    assert!(!s.online);
}

#[test]
fn recorder_summary_localizes_state_and_errors_without_changing_counters() {
    let mut s = Session::new(1, "uart", 0);
    assert_eq!(s.recording.summary(true), "Not recording");
    assert_eq!(s.recording.summary(false), "未记录");
    s.recording.start(true).unwrap();
    assert!(s.recording.summary(true).starts_with("Recording"));
    s.recording.fail(None, "磁盘满");
    assert!(s.recording.summary(true).contains("Disk full"));
    assert!(s.recording.summary(false).contains("磁盘满"));
}

#[test]
fn uart_filter_preserves_offline_draft_and_clears_previous_port_failure() {
    let mut mock = Mock::default();
    let land = mock.land.entry("uart".into()).or_default();
    land.selected = 2;
    land.message = targets("uart")[2].failure.unwrap();
    land.empty = true;
    land.filter_targets("uart", "COM7".into());
    assert_eq!(land.selected, 2);
    land.empty = false;
    land.pending = Some((42, 2));
    land.filter_targets("uart", "COM7".into());
    assert_eq!(land.selected, 2);
    land.pending = None;
    land.filter_targets("uart", "COM7".into());
    assert_eq!(land.selected, 1);
    assert_eq!(land.message, "");
    assert!(mock.sessions.is_empty());
}

#[test]
fn staged_ble_scan_holds_until_pause_then_resumes_and_restarts() {
    let mut l = Landing::default();
    l.toggle_scan();
    l.results = 3;
    l.hold_scan = true;
    let old_gen = l.scan_gen;
    for _ in 0..20 {
        assert!(!l.discovered(old_gen));
    }
    assert_eq!(l.scan_label(true), "Scanning · 3 found");
    assert_eq!(l.scan_label(false), "扫描中 · 已发现 3 项");
    l.toggle_scan();
    assert!(l.scan_paused() && !l.hold_scan);
    assert!(!l.discovered(l.scan_gen));
    assert_eq!(l.scan_label(true), "Paused · 3 found");
    l.toggle_scan();
    assert!(!l.discovered(old_gen));
    assert!(l.discovered(l.scan_gen));
    assert_eq!(l.scan_label(true), "Scan complete · 4 found");
    assert!(!l.scan && !l.scan_paused());
    assert!(l.message.is_empty());
    l.toggle_scan();
    assert!(l.scan && l.results == 0);
    assert!(l.discovered(l.scan_gen));
}

#[test]
fn ble_completed_empty_scan_is_not_a_pause_or_filter_and_retry_is_fresh() {
    let mut mock = Mock::default();
    let l = mock.land.entry("ble".into()).or_default();
    l.toggle_scan();
    let held = l.scan_gen;
    l.hold_scan = true;
    l.results = 3;
    l.message = "stale failure";
    l.set_ble_empty(true);
    assert!(!l.discovered(held));
    assert!(!l.hold_scan && !l.scan && !l.scan_paused() && l.message.is_empty());
    assert_eq!(l.scan_label(true), "Scan complete · 0 found");
    assert_eq!(l.scan_label(false), "扫描完成 · 已发现 0 项");
    assert_eq!(mock.begin("ble"), None);
    assert!(mock.sessions.is_empty());
    let l = mock.land.get_mut("ble").unwrap();
    let finished = l.scan_gen;
    l.filter_targets("ble", "BLE UART".into());
    l.toggle_scan();
    assert!(l.scan && !l.empty && l.results == 0);
    assert!(!l.discovered(held) && !l.discovered(finished));
    assert_eq!(l.selected, 1);
    l.toggle_scan();
    assert!(l.scan_paused());
    l.toggle_scan();
    assert!(l.discovered(l.scan_gen));
    assert_eq!(l.scan_label(true), "Scanning · 1 found");
    l.set_ble_empty(true);
    l.set_ble_empty(false);
    assert_eq!(l.scan_label(true), "Scan complete · 4 found");
    assert_eq!(l.query, "BLE UART");
    let id = mock.begin("ble").unwrap();
    let l = mock.land.get_mut("ble").unwrap();
    l.set_ble_empty(true);
    assert!(!l.empty && l.pending == Some((id, 1)));
}

#[test]
fn config_diagnostics_are_not_terminal_notices() {
    let mut s = Session::new(1, "uart", 0);
    s.panel = Some(Panel::Config);
    s.error = "invalid HEX";
    assert_eq!(s.config_notice(), None);
    s.config_error = s.apply("0").unwrap_err();
    assert_eq!(s.config_notice(), Some(s.config_error));
    s.apply("9600").unwrap();
    assert_eq!(s.config_notice(), None);
    assert_eq!(s.error, "invalid HEX");

    let mut tcp = Session::new(2, "tcp", 0);
    tcp.lost();
    tcp.error = "disconnected";
    assert_eq!(tcp.config_notice(), None);
    assert!(tcp.apply("9001").is_err());
}

#[test]
fn at_scan_replies_are_distinct_and_events_stop_after_end_or_disconnect() {
    let mut s = Session::new(1, "ble", 3);
    s.tick(1);
    assert!(s.lines.is_empty());
    s.send(1, "AT+SCAN", 2).unwrap();
    assert!(s.lines[0].tx);
    assert_eq!(s.lines[0].route, "AT");
    assert_eq!(s.lines[1].route, "RSP");
    s.send(1, "AT+STATE?", 3).unwrap();
    assert_eq!(s.lines[3].data, b"+STATE: SCANNING");
    for time in 4..20 {
        s.tick(time);
    }
    assert_eq!(s.lines.len(), 8);
    assert!(s.lines.iter().skip(5).all(|r| !r.tx && r.route == "EVENT"));
    assert_eq!(s.lines.back().unwrap().data, b"+SCAN: END");
    s.send(1, "AT+STATE?", 20).unwrap();
    assert_eq!(s.lines[9].data, b"+STATE: IDLE");
    s.send(1, "AT+SCAN", 21).unwrap();
    s.lost();
    s.reconnect();
    let n = s.lines.len();
    s.tick(22);
    assert_eq!(s.lines.len(), n);
    s.simulate_timeout = true;
    s.send(s.epoch, "AT+SCAN", 23).unwrap();
    s.tick(24);
    assert_eq!(s.lines.len(), n + 1);
}

#[test]
fn misrouted_completion_cannot_consume_another_devices_profile() {
    use super::profiles::Profile;

    let mut mock = Mock::default();
    let first = mock.begin("uart").unwrap();
    mock.complete("uart", first);
    mock.land.get_mut("uart").unwrap().selected = 1;
    let mut second_profile = Profile::sample("uart", 1);
    second_profile.baud = "38400".into();
    let second = mock.begin_profile("uart", &second_profile).unwrap();
    let tcp = mock.begin("tcp").unwrap();

    mock.complete("tcp", second);
    assert_eq!(mock.released, 1);
    assert_eq!(mock.land["tcp"].pending, Some((tcp, 0)));
    mock.complete("tcp", tcp);
    mock.complete("uart", second);
    assert_eq!(mock.sessions[&second].profile, second_profile);
    let peer = mock.sessions.get_mut(&first).unwrap();
    let old_epoch = peer.epoch;
    peer.disconnect();
    peer.reconnect();
    assert!(peer.apply("9600").is_err());
    assert!(peer.send(old_epoch, "stale", 1).is_err());
    assert_eq!(mock.sessions[&second].profile, second_profile);
    assert_eq!(mock.land["uart"].active, Some(second));
    assert!(mock.open_profiles.is_empty());
}
