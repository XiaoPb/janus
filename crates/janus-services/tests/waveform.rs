use janus_services::{AppService, read_wave_text};
use std::{
    io::Write,
    net::{Ipv4Addr, TcpListener},
    time::{Duration, Instant},
};

#[test]
fn waveform_tcp_binding_isolation_and_rebind() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut app = AppService::new();
    let a = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let b = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut other, _) = listener.accept().unwrap();
    let one = app
        .bind_protocol(app.stream_binding(a).unwrap(), "wave-text", 1, None)
        .unwrap();
    let two = app
        .bind_protocol(app.stream_binding(b).unwrap(), "justfloat", 1, None)
        .unwrap();
    peer.write_all(b"a:2,b:").unwrap();
    other.write_all(&[0, 0, 128]).unwrap();
    peer.write_all(b"3\rb:4\r\n").unwrap();
    other
        .write_all(&[127, 0, 0, 40, 66, 0, 0, 128, 127])
        .unwrap();
    let start = Instant::now();
    while app.protocol_summary(one).unwrap().records < 2
        || app.protocol_summary(two).unwrap().records < 1
    {
        assert!(start.elapsed() < Duration::from_secs(3));
        app.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    let first = app.protocol_snapshot(one, 0).unwrap();
    assert_eq!(
        first.records[0].fields,
        [("a".into(), 2.), ("b".into(), 3.)]
    );
    assert_eq!(first.records[1].fields, [("b".into(), 4.)]);
    assert_eq!(
        app.protocol_snapshot(two, 0).unwrap().records[0].fields,
        [("CH1".into(), 42.)]
    );
    let next = app.bind_protocol(one, "justfloat", 1, None).unwrap();
    assert!(app.protocol_snapshot(one, 0).is_err());
    assert_eq!(app.protocol_summary(next).unwrap().records, 0);
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
}
#[test]
fn waveform_txt_requires_regular_utf8_and_accepts_final_line() {
    let file = std::env::temp_dir().join(format!("janus-test-wave-{}.txt", std::process::id()));
    let mut f = std::fs::File::create_new(&file).unwrap();
    f.write_all(b"boot\rtemp:1,hum:2\r\nhum:3").unwrap();
    drop(f);
    let table = read_wave_text(&file).unwrap();
    assert_eq!(table.names, ["temp", "hum"]);
    assert_eq!(table.rows[1].1, [None, Some(3.)]);
    assert!(janus_services::read_plot_csv(&file).is_err());
    std::fs::remove_file(file).unwrap();
}
