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
fn send_format_epoch_and_isolation() {
    let mut a = Session::new(1, "uart", 0);
    let b = Session::new(2, "uart", 1);
    a.send_hex = true;
    for v in ["4", "4G", " "] {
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
