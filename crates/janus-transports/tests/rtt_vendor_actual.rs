//! Explicit opt-in local hardware fixture. CI and ordinary tests never touch a probe.
//! Exact selected probe serial, chip and RTT address are supplied only by the
//! authorized operator's environment; no private fixture identity is committed.
#![allow(dead_code)]
#[cfg(windows)]
#[path = "../src/rtt_vendor_contract.rs"]
mod rtt_vendor_contract;
#[cfg(windows)]
#[path = "../src/rtt_vendor_discovery.rs"]
mod rtt_vendor_discovery;
#[cfg(windows)]
#[path = "../src/rtt_vendor_native.rs"]
mod rtt_vendor_native;
#[cfg(windows)]
#[path = "../src/rtt_vendor_parent.rs"]
mod rtt_vendor_parent;
#[cfg(windows)]
#[path = "../src/rtt_vendor_policy.rs"]
mod rtt_vendor_policy;
#[cfg(windows)]
#[path = "../src/rtt_vendor_process.rs"]
mod rtt_vendor_process;
#[cfg(windows)]
#[path = "../src/rtt_vendor_worker.rs"]
mod rtt_vendor_worker;
#[cfg(windows)]
#[path = "../src/rtt_windows_driver.rs"]
mod windows_driver;
#[cfg(windows)]
fn main() {
    if std::env::var_os("JANUS_RTT_NATIVE_LAB").as_deref() != Some(std::ffi::OsStr::new("1")) {
        println!("real vendor hardware fixture skipped (explicit local authorization required)");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--janus-rtt-vendor-worker") {
        // Real production host launches exactly this same executable. Use its
        // production worker entry, not the fixture-only driver admission.
        let result = janus_transports::rtt::vendor_worker_entry();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    if std::env::args().nth(1).as_deref() == Some("--actual-worker") {
        rtt_vendor_parent::verify().expect("same-image pipe parent");
        let result = rtt_vendor_worker::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            rtt_vendor_native::NativeVendor::verified_for_fixture,
        );
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    use rtt_vendor_contract::{Config, Opcode, OpenRequest};
    use std::time::{Duration, Instant};
    let serial = std::env::var("JANUS_RTT_LAB_SERIAL")
        .expect("explicit fixture")
        .parse::<u32>()
        .unwrap();
    let chip = std::env::var("JANUS_RTT_LAB_CHIP").unwrap();
    let address = u32::from_str_radix(
        std::env::var("JANUS_RTT_LAB_ADDRESS")
            .unwrap()
            .trim_start_matches("0x"),
        16,
    )
    .unwrap();
    let probes = probe_rs::probe::list::Lister::new().list_all();
    let matching = probes
        .iter()
        .filter(|p| {
            p.vendor_id == 0x1366
                && p.probe_type() == "J-Link"
                && p.serial_number.as_ref().and_then(|s| s.parse::<u32>().ok()) == Some(serial)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matching.len(),
        1,
        "exact unique user-authorized fixture required"
    );
    let probe = matching[0];
    let profile = rtt_vendor_policy::profile_by_id(98000).unwrap();
    let guard = rtt_vendor_discovery::windows_observation::prepare_vendor_profile(
        profile.file_version(),
        &profile.certificate(),
    )
    .unwrap();
    println!(
        "installed DLL source {:?}; protected runtime identity checked",
        guard.source()
    );
    let mut digest = [0; 32];
    for (i, b) in digest.iter_mut().enumerate() {
        *b = u8::from_str_radix(&guard.sha256()[i * 2..i * 2 + 2], 16).unwrap()
    }
    let request = OpenRequest {
        expected_version: Some(profile.id()),
        expected_digest: digest,
        expected_file: guard.identity_key(),
        explicit: true,
        vendor: probe.vendor_id,
        product: probe.product_id,
        interface: probe.interface,
        usb_serial: probe.serial_number.clone().unwrap(),
        config: Config {
            serial,
            device: chip,
            speed_khz: 1000,
            address,
            up: Some(0),
            additional_up: vec![1, 2],
            inspect_only: false,
            down: Some(0),
        },
    };
    match std::env::var("JANUS_RTT_LAB_MODE").as_deref() {
        Ok("probe-rs") => return native_session(&request, janus_transports::rtt::Backend::ProbeRs),
        Ok("segger-native-session") => {
            return native_session(&request, janus_transports::rtt::Backend::SeggerNative);
        }
        _ => (),
    }
    let mut prior = None;
    for iteration in 0..2 {
        let start = Instant::now();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.arg("--actual-worker");
        let mut worker = rtt_vendor_process::WorkerProcess::spawn(
            command,
            rtt_vendor_worker::HELLO,
            Duration::from_secs(5),
        )
        .unwrap();
        let r = worker
            .call(
                Opcode::Open,
                request.encode().unwrap(),
                Duration::from_secs(6),
            )
            .unwrap();
        assert_eq!(
            r.payload.first(),
            Some(&0),
            "actual Open response: {:?}",
            r.payload
        );
        assert_eq!(
            rtt_vendor_contract::decode_open_receipt(&r.payload[1..]).map(|(v, _)| v),
            request.expected_version
        );
        let cat = worker
            .call(Opcode::Catalog, vec![], Duration::from_secs(2))
            .unwrap();
        assert_eq!(&cat.payload[..3], &[0, 3, 2]);
        println!(
            "round {iteration} worker open/catalog {}ms",
            start.elapsed().as_millis()
        );
        // Never transmit except explicit PING to fixture, and only after expected catalog.
        assert!(cat.payload.windows(8).any(|p| p == b"wave_csv"));
        assert!(cat.payload.windows(6).any(|p| p == b"binary"));
        let sent = worker
            .call(Opcode::Write, b"ping\n".to_vec(), Duration::from_secs(1))
            .unwrap();
        assert_eq!(sent.payload, [0, 5, 0, 0, 0]);
        let until = Instant::now() + Duration::from_secs(2);
        let mut bytes = [0; 3];
        let mut terminal: Vec<u8> = vec![];
        let mut wave: Vec<u8> = vec![];
        let mut binary: Vec<u8> = vec![];
        while Instant::now() < until {
            for channel in 0..3 {
                let mut payload = vec![channel];
                payload.extend(4096u32.to_le_bytes());
                let rx = worker
                    .call(Opcode::Read, payload, Duration::from_secs(1))
                    .unwrap();
                assert_eq!(rx.payload.first(), Some(&0));
                let data = &rx.payload[1..];
                bytes[channel as usize] += data.len();
                match channel {
                    0 => terminal.extend(data),
                    1 => wave.extend(data),
                    _ => binary.extend(data),
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(terminal.windows(10).any(|v| v == b"event=PONG"));
        assert!(binary.contains(&0) && binary.contains(&255));
        let text = String::from_utf8_lossy(&wave);
        let rows = text
            .lines()
            .filter_map(|s| {
                let mut parts = s.split(',');
                Some((
                    parts.next()?.parse::<u64>().ok()?,
                    parts.next()?.parse::<u64>().ok()?,
                ))
            })
            .collect::<Vec<_>>();
        assert!(rows.len() > 10);
        let first = rows[0];
        let last = *rows.last().unwrap();
        if let Some((a, b)) = prior {
            assert!(first.0 > a && first.1 >= b)
        }
        prior = Some(last);
        worker
            .close(Duration::from_secs(2), Duration::from_secs(2))
            .unwrap();
        println!(
            "round {iteration}: RX counts {bytes:?}, PONG actual, {} CSV rows, first={first:?}, last={last:?}, clean close",
            rows.len()
        );
    }
}
#[cfg(windows)]
fn native_session(
    request: &rtt_vendor_contract::OpenRequest,
    backend: janus_transports::rtt::Backend,
) {
    use janus_core::Direction;
    use janus_transports::{
        rtt,
        session::{Event, Route, SendRequest, Transport},
    };
    use std::{
        sync::atomic::{AtomicU32, Ordering},
        time::{Duration, Instant},
    };
    static FALLBACKS: AtomicU32 = AtomicU32::new(0);
    rtt::set_vendor_reporter(|_| {
        FALLBACKS.fetch_add(1, Ordering::Relaxed);
    });
    let probes = rtt::list_probes();
    assert_eq!(probes.len(), 1, "only exact previously checked fixture");
    let cfg = rtt::Config {
        backend,
        probe: probes[0].id.clone(),
        chip: if backend == rtt::Backend::SeggerNative {
            request.config.device.clone()
        } else {
            std::env::var("JANUS_RTT_LAB_PROBE_RS_CHIP")
                .expect("exact native probe-rs chip database name")
        },
        core: 0,
        speed_khz: request.config.speed_khz,
        location: rtt::Location::Address(u64::from(request.config.address)),
        up: Some(0),
        additional_up: vec![1, 2],
        down: Some(0),
        allow_vendor_fallback: true,
    };
    let (mut session, cache) = rtt::into_session(cfg);
    let events = session.take_events().unwrap();
    let started = Instant::now();
    session.open().unwrap();
    let result = (|| -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(20);
        let mut opened = false;
        let mut submitted = false;
        let mut raw: [Vec<u8>; 3] = Default::default();
        let mut tx = false;
        while Instant::now() < until {
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(Event::Opened) => {
                    let cat = cache.get().ok_or("no catalog")?;
                    if cat.up.len() != 3
                        || cat.down.len() != 2
                        || cat.up[1].name.as_deref() != Some("wave_csv")
                    {
                        return Err("unrecognized fixture".into());
                    }
                    opened = true;
                    println!(
                        "{backend:?} production session open {} ms",
                        started.elapsed().as_millis()
                    );
                }
                Ok(Event::Data { packet, .. }) => {
                    if packet.direction == Direction::Tx {
                        tx = true;
                    } else {
                        let i = match packet.route {
                            Route::Default => 0,
                            Route::RttUp(n) if n < 3 => usize::from(n),
                            _ => continue,
                        };
                        raw[i].extend_from_slice(&packet.payload);
                    }
                }
                Ok(Event::Error(e)) => return Err(e.to_string()),
                Ok(Event::SendFailed { error, .. }) => return Err(error.to_string()),
                _ => {}
            }
            if opened
                && !submitted
                && raw[0].windows(4).any(|b| b == b"TICK")
                && !raw[1].is_empty()
                && !raw[2].is_empty()
            {
                // Only send after actual expected fixture traffic; discard stale terminal history.
                raw[0].clear();
                session
                    .send(SendRequest::bytes(b"ping\n".to_vec()))
                    .map_err(|e| e.to_string())?;
                submitted = true;
            }
            if opened
                && submitted
                && tx
                && raw[0].windows(10).any(|b| b == b"event=PONG")
                && !raw[1].is_empty()
                && raw[2].contains(&0)
                && raw[2].contains(&255)
            {
                println!(
                    "{backend:?} production session PONG and 3Up actual RX {:?}",
                    raw.iter().map(Vec::len).collect::<Vec<_>>()
                );
                return Ok(());
            }
        }
        Err(format!(
            "{backend:?} RTT timeout: opened={opened} submitted={submitted} tx={tx} rx={:?} pong={} binary00={} binaryff={}",
            raw.iter().map(Vec::len).collect::<Vec<_>>(),
            raw[0].windows(10).any(|b| b == b"event=PONG"),
            raw[2].contains(&0),
            raw[2].contains(&255)
        ))
    })();
    let _ = session.close();
    let end = Instant::now() + Duration::from_secs(5);
    let mut closed = false;
    while Instant::now() < end {
        if let Ok(Event::Closed { .. }) = events.recv_timeout(Duration::from_millis(100)) {
            closed = true;
            break;
        }
    }
    result.unwrap();
    assert!(closed);
    let reports = FALLBACKS.load(Ordering::Relaxed);
    if backend == rtt::Backend::SeggerNative {
        assert!(reports > 0);
    } else {
        assert_eq!(reports, 0);
    }
    println!("{backend:?} confirmed closed; native diagnostic reports={reports}");
}
#[cfg(not(windows))]
fn main() {
    println!("Windows native fixture unavailable")
}
