use janus_services::{AppEvent, AppService, ConnectParams, Direction, EventFilter, ServiceMode};
use std::time::{Duration, Instant};

/// Opt-in only: takes exclusive ownership of the authorized virtual pair.
#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_service_pair() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let rx = app.subscribe(EventFilter::all());
    let params = |port: &str| ConnectParams {
        port_name: port.into(),
        ..Default::default()
    };
    let a = app.connect(params("COM9")).unwrap();
    let b = app.connect(params("COM10")).unwrap();
    let ga = app.bind_plot_key(a, "temp").unwrap();
    let gb = app.bind_plot_key(b, "humidity").unwrap();
    let to_a = b"temp=23.5\r\nhumidity=40\r\n";
    let to_b = b"humidity=41\r\ntemp=99\r\n";
    app.send(a, to_b).unwrap();
    app.send(b, to_a).unwrap();
    let mut sent = [Vec::new(), Vec::new()];
    let mut raw = [Vec::new(), Vec::new()];
    let mut lines = [Vec::new(), Vec::new()];
    let mut points = [Vec::new(), Vec::new()];
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        app.pump();
        for evt in rx.try_iter() {
            match evt {
                AppEvent::FrameReceived { device_id, frame }
                    if frame.direction == Direction::Rx =>
                {
                    raw[usize::from(device_id == b)].extend(frame.raw)
                }
                AppEvent::FrameReceived { device_id, frame }
                    if frame.direction == Direction::Tx =>
                {
                    assert!(device_id == a || device_id == b);
                    sent[usize::from(device_id == b)].extend(frame.raw)
                }
                AppEvent::TextLine {
                    device_id,
                    direction: Direction::Rx,
                    line,
                } => lines[usize::from(device_id == b)].push(line),
                AppEvent::PlotPoint {
                    device_id,
                    channel,
                    generation,
                    value,
                    ..
                } => points[usize::from(device_id == b)].push((channel, generation, value)),
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        if raw[0].len() >= to_a.len()
            && raw[1].len() >= to_b.len()
            && sent[0].len() >= to_b.len()
            && sent[1].len() >= to_a.len()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    assert_eq!(sent[0], to_b);
    assert_eq!(sent[1], to_a);
    assert_eq!(raw[0], to_a);
    assert_eq!(raw[1], to_b);
    assert_eq!(lines[0], ["temp=23.5", "humidity=40"]);
    assert_eq!(lines[1], ["humidity=41", "temp=99"]);
    assert_eq!(points[0], [("temp".to_owned(), ga, 23.5)]);
    assert_eq!(points[1], [("humidity".to_owned(), gb, 41.)]);
}
