//! Opt-in physical reset test for the previously authorized nRF54L15 RTT
//! fixture. The operator supplies its exact stable serial and matching ELF.
//! CI must never perform a reset. Run this OR the manual UI reset, not both.
use janus_services::{
    AppEvent, AppEventKind, AppService, Direction, EventFilter, NetworkTarget, Route,
    RttResetMethod, RttResetStatus, SendRequest, SessionKey, TransportEvent, rtt,
};
use std::{
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

fn assert_catalog(catalog: &rtt::Catalog, address: u64) {
    assert_eq!(
        catalog.address, address,
        "matching local fixture ELF required"
    );
    let names = |channels: &[rtt::ChannelInfo]| {
        channels
            .iter()
            .map(|c| (c.number, c.name.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&catalog.up),
        [
            (0, Some("Terminal".into())),
            (1, Some("wave_csv".into())),
            (2, Some("binary".into())),
        ]
    );
    assert_eq!(
        names(&catalog.down),
        [
            (0, Some("Terminal".into())),
            (1, Some("binary_echo".into())),
        ]
    );
}

fn fixture_ticks(bytes: &[u8], event: &str) -> Vec<u32> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| {
            let value = |prefix: &str| line.split_whitespace().find_map(|v| v.strip_prefix(prefix));
            if !line.starts_with("RTT0 ") || value("event=")? != event {
                return None;
            }
            // Confirm the known fixture grammar, not just arbitrary "PONG" bytes.
            for counter in ["u0=", "u1=", "u2="] {
                let (ok, dropped) = value(counter)?.split_once('/')?;
                ok.parse::<u32>().ok()?;
                dropped.parse::<u32>().ok()?;
            }
            value("missed=")?.parse::<u32>().ok()?;
            value("ms=")?.parse().ok()
        })
        .collect()
}

fn collect(
    app: &mut AppService,
    events: &Receiver<AppEvent>,
    key: SessionKey,
    budget: Duration,
    mut done: impl FnMut(&[Vec<u8>; 3], bool) -> bool,
) -> Result<[Vec<u8>; 3], &'static str> {
    let mut rx: [Vec<u8>; 3] = Default::default();
    let mut tx = false;
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        app.pump();
        for event in events.try_iter() {
            let AppEvent::Transport { session, event, .. } = event else {
                continue;
            };
            if session != key {
                continue;
            }
            match event {
                TransportEvent::Data { packet, .. } if packet.direction == Direction::Rx => {
                    let i = match packet.route {
                        Route::Default => 0,
                        Route::RttUp(n @ 1..=2) => usize::from(n),
                        _ => continue,
                    };
                    if rx[i].len().saturating_add(packet.payload.len()) > 4 * 1024 * 1024 {
                        return Err("fixture capture bound exceeded");
                    }
                    rx[i].extend_from_slice(&packet.payload);
                }
                TransportEvent::Data { packet, .. } if packet.direction == Direction::Tx => {
                    if packet.payload.as_ref() == b"ping\n" {
                        tx = true;
                    }
                }
                TransportEvent::Error(_)
                | TransportEvent::SendFailed { .. }
                | TransportEvent::Closed { .. } => return Err("known fixture transport ended"),
                _ => {}
            }
        }
        if done(&rx, tx) {
            return Ok(rx);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("fixture did not produce the expected live traffic")
}

fn close(app: &mut AppService, key: SessionKey) -> bool {
    if app.live_session(key).is_none() {
        return true;
    }
    let _ = app.request_disconnect(key);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.live_session(key).is_some() && Instant::now() < deadline {
        app.pump();
        std::thread::sleep(Duration::from_millis(10));
    }
    app.live_session(key).is_none()
}

#[test]
#[ignore = "operator-authorized exact physical fixture, ONE actual target reset; never CI"]
fn physical_reset_once_reconnects_running_fixture() {
    assert_eq!(
        std::env::var("JANUS_RTT_RESET_PHYSICAL").as_deref(),
        Ok("single-reset-approved")
    );
    // Separate opt-in and authorization for the broader pin reset. The flag
    // means reviewed official board routing plus explicit operator approval;
    // it is not a claim of measuring the physical reset connection.
    // Neither a missing mode nor a failed software request may select it.
    let method = match std::env::var("JANUS_RTT_RESET_METHOD").as_deref() {
        Ok("system") => RttResetMethod::System,
        Ok("hardware-pin") => {
            assert_eq!(
                std::env::var("JANUS_RTT_PIN_TEST_AUTHORIZATION").as_deref(),
                Ok("official-board-route-reviewed-and-operator-authorized")
            );
            RttResetMethod::HardwarePin
        }
        _ => panic!("explicit single reset method required"),
    };
    let serial = std::env::var("JANUS_RTT_SERIAL").expect("explicit known probe serial");
    assert!(!serial.is_empty());
    let chip = std::env::var("JANUS_RTT_CHIP").expect("explicit chip");
    assert!(
        chip.to_ascii_lowercase().contains("nrf54l15"),
        "not the authorized lab fixture"
    );
    let elf = PathBuf::from(std::env::var_os("JANUS_RTT_ELF").expect("matching fixture ELF"));
    let address = rtt::resolve_elf_address(&elf).expect("validated RTT symbol in local ELF");
    let matches: Vec<_> = rtt::list_probes()
        .into_iter()
        .filter(|p| p.id.matches_serial(&serial))
        .collect();
    assert_eq!(matches.len(), 1, "one exact authorized probe required");
    let config = rtt::Config {
        backend: rtt::Backend::ProbeRs,
        probe: matches[0].id.clone(),
        chip,
        core: 0,
        speed_khz: 1000,
        location: rtt::Location::Address(address),
        up: Some(0),
        additional_up: vec![1, 2],
        down: Some(0),
        allow_vendor_fallback: false,
    };
    let prepared = NetworkTarget::RttUsb(config)
        .open()
        .expect("known fixture open");
    assert_catalog(
        prepared.rtt_channels.as_ref().expect("RTT catalog"),
        address,
    );
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let old = app
        .attach_network(prepared)
        .expect("attach first connection");
    let before = (|| -> Result<u32, &'static str> {
        let raw = collect(&mut app, &events, old, Duration::from_secs(12), |r, _| {
            fixture_ticks(&r[0], "TICK").iter().any(|n| *n >= 60_000)
                && !r[1].is_empty()
                && r[2].windows(4).any(|s| s == [0xff, 0, 0xa5, 0x5a])
        })?;
        let observed = fixture_ticks(&raw[0], "TICK")
            .into_iter()
            .max()
            .ok_or("no uptime witness")?;
        app.send_request(old, SendRequest::bytes(b"ping\n".to_vec()))
            .map_err(|_| "fixture ping rejected")?;
        let raw = collect(&mut app, &events, old, Duration::from_secs(8), |r, tx| {
            tx && !fixture_ticks(&r[0], "PONG").is_empty()
        })?;
        let uptime = fixture_ticks(&raw[0], "PONG")
            .into_iter()
            .max()
            .ok_or("no PONG uptime")?;
        if uptime < observed {
            return Err("unstable pre-reset uptime");
        }
        Ok(uptime)
    })();
    let before = match before {
        Ok(value) => value,
        Err(reason) => {
            let _ = close(&mut app, old);
            panic!("{reason}; no reset issued");
        }
    };
    // Persist the *actual* pre-request uptime even if physical verification later fails.
    println!(
        "method={method:?}; before_ms={before}; exact fixture live PONG and three Up verified"
    );
    use std::io::Write as _;
    std::io::stdout().flush().expect("flush pre-reset evidence");
    let preview = app
        .rtt_prepare_reset_for(old, method)
        .expect("local reset preview");
    assert_eq!(preview.address, address);
    assert_eq!(preview.core, 0);
    let started = Instant::now();
    // This is the only invocation that can issue a physical reset. Never retry
    // even on error, timeout, failure or missing outcome.
    app.rtt_confirm_reset_for(old, preview.id, method)
        .expect("confirm one exact reset");
    let deadline = started + Duration::from_secs(20);
    loop {
        app.pump();
        match app.rtt_reset_status(preview.id) {
            Some(RttResetStatus::ReadyToReconnect) => break,
            Some(RttResetStatus::Closing) if Instant::now() < deadline => {}
            other => {
                app.rtt_cancel_reset(preview.id);
                let _ = close(&mut app, old);
                panic!("reset did not reach confirmed close: {other:?}; never retry");
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.live_session(old).is_none());
    let reopen = app
        .rtt_take_reconnect(preview.id)
        .expect("one pinned reconnect");
    assert!(app.rtt_take_reconnect(preview.id).is_none());
    let prepared = reopen
        .open()
        .expect("fresh exact probe reconnect, no reset retry");
    assert_catalog(
        prepared
            .network()
            .rtt_channels
            .as_ref()
            .expect("fresh catalog"),
        address,
    );
    let fresh = app
        .rtt_attach_reconnect(preview.id, prepared)
        .expect("fresh session");
    assert_ne!(fresh, old);
    let reconnect_ms = started.elapsed().as_millis();
    println!("one request acknowledged; old key retired; fresh session in {reconnect_ms}ms");
    std::io::stdout().flush().expect("flush reconnect evidence");
    let after = (|| -> Result<(u32, u32, u32), &'static str> {
        let raw = collect(&mut app, &events, fresh, Duration::from_secs(12), |r, _| {
            !fixture_ticks(&r[0], "TICK").is_empty()
                && !r[1].is_empty()
                && r[2].windows(4).any(|s| s == [0xff, 0, 0xa5, 0x5a])
        })?;
        let ticks = fixture_ticks(&raw[0], "TICK");
        let boot = ticks.iter().copied().min().ok_or("no fresh uptime")?;
        // Some targets retain pre-reset ring contents. Always measure two
        // fresh challenges before declaring a physical reboot or failure.
        println!(
            "first post-request TICK range={boot}..{:?}",
            ticks.iter().copied().max()
        );
        let mut observed = Vec::new();
        for _ in 0..2 {
            app.send_request(fresh, SendRequest::bytes(b"ping\n".to_vec()))
                .map_err(|_| "post-reset ping rejected")?;
            let raw = collect(&mut app, &events, fresh, Duration::from_secs(8), |r, tx| {
                tx && !fixture_ticks(&r[0], "PONG").is_empty()
            })?;
            let pongs = fixture_ticks(&raw[0], "PONG");
            let pong = pongs.into_iter().max().ok_or("post-reset PONG absent")?;
            println!(
                "post-request actual PONG uptime_ms={pong} host_elapsed_ms={}",
                started.elapsed().as_millis()
            );
            std::io::stdout()
                .flush()
                .expect("flush post-reset evidence");
            observed.push(pong);
            std::thread::sleep(Duration::from_millis(250));
        }
        if observed[1] <= observed[0]
            || observed[1] >= before
            || u64::from(observed[1]) > started.elapsed().as_millis() as u64 + 2_000
        {
            return Err("fresh firmware reboot uptime not independently demonstrated");
        }
        Ok((boot, observed[0], observed[1]))
    })();
    assert!(
        close(&mut app, fresh),
        "exact fixture failed to release; do not retry"
    );
    let (boot, first, pong) =
        after.expect("fresh RTT traffic and independent reboot evidence after one request");
    println!(
        "single {method:?} reset: before_ms={before}, fresh_tick_ms={boot}, fresh_pong_ms={first},{pong}, reconnect_ms={reconnect_ms}; old key gone, all three Up observed, physical uptime rollback independently verified, closed"
    );
}

/// A separate observation path after an uncertain reset. It never calls any
/// reset API; the only Down bytes are the known lab fixture's harmless PING.
#[test]
#[ignore = "operator-authorized exact physical fixture; ordinary RTT observation only"]
fn physical_observe_running_fixture_without_reset() {
    assert_eq!(
        std::env::var("JANUS_RTT_OBSERVE_PHYSICAL").as_deref(),
        Ok("approved-no-reset")
    );
    let serial = std::env::var("JANUS_RTT_SERIAL").expect("explicit known probe serial");
    let chip = std::env::var("JANUS_RTT_CHIP").expect("explicit chip");
    assert!(chip.to_ascii_lowercase().contains("nrf54l15"));
    let elf = PathBuf::from(std::env::var_os("JANUS_RTT_ELF").expect("matching fixture ELF"));
    let address = rtt::resolve_elf_address(&elf).expect("validated RTT symbol");
    let probes: Vec<_> = rtt::list_probes()
        .into_iter()
        .filter(|candidate| candidate.id.matches_serial(&serial))
        .collect();
    assert_eq!(probes.len(), 1, "exactly one authorized target");
    let ready = NetworkTarget::RttUsb(rtt::Config {
        backend: rtt::Backend::ProbeRs,
        probe: probes[0].id.clone(),
        chip,
        core: 0,
        speed_khz: 1000,
        location: rtt::Location::Address(address),
        up: Some(0),
        additional_up: vec![1, 2],
        down: Some(0),
        allow_vendor_fallback: false,
    })
    .open()
    .expect("ordinary non-reset open");
    assert_catalog(ready.rtt_channels.as_ref().expect("catalog"), address);
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let key = app.attach_network(ready).expect("ordinary attach");
    let result = (|| -> Result<(Vec<u32>, u32, u32), &'static str> {
        let raw = collect(&mut app, &events, key, Duration::from_secs(12), |r, _| {
            fixture_ticks(&r[0], "TICK").len() >= 2
                && !r[1].is_empty()
                && r[2].windows(4).any(|s| s == [0xff, 0, 0xa5, 0x5a])
        })?;
        let ticks = fixture_ticks(&raw[0], "TICK");
        let mut observed = Vec::new();
        for _ in 0..2 {
            app.send_request(key, SendRequest::bytes(b"ping\n".to_vec()))
                .map_err(|_| "known fixture ping rejected")?;
            let raw = collect(&mut app, &events, key, Duration::from_secs(8), |r, tx| {
                tx && !fixture_ticks(&r[0], "PONG").is_empty()
            })?;
            observed.push(
                fixture_ticks(&raw[0], "PONG")
                    .into_iter()
                    .max()
                    .ok_or("fresh PONG absent")?,
            );
            // A second ordinary challenge must show continuously advancing
            // application uptime, rather than only old RTT ring contents.
            std::thread::sleep(Duration::from_millis(250));
        }
        if observed[1] <= observed[0] {
            return Err("application uptime not advancing");
        }
        Ok((ticks, observed[0], observed[1]))
    })();
    assert!(close(&mut app, key), "ordinary fixture release failed");
    let (ticks, first, second) = result.expect("running lab fixture observation");
    println!(
        "observation only (no reset): tick_uptime_ms={ticks:?}; fresh_pong_ms={first},{second}; all three Up observed; released"
    );
}
