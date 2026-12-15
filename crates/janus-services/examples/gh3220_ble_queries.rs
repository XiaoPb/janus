//! Opt-in GH3220_Nordic native BLE command acceptance, without changing device settings.
//! Windows: set JANUS_TEST_GH3220=GH3220_Nordic, then run
//! cargo run -p janus-services --features ble-native --example gh3220_ble_queries -- --smoke-gh3220
//! Add --observe-samples to count already-streaming algorithm fields without sending commands.

#[cfg(not(all(windows, feature = "ble-native")))]
fn main() {
    eprintln!("Requires Windows with ble-native enabled.");
}

#[cfg(all(windows, feature = "ble-native"))]
fn main() -> Result<(), String> {
    use janus_protocols::gh3220::{Decoder, FrameKind};
    use janus_services::{
        AppEvent, AppService, Direction, EventFilter, Gh3220Command, TypedPhase, gh3220_target,
        scan_ble,
    };
    use std::{
        thread::sleep,
        time::{Duration, Instant},
    };

    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let passive = args == ["--smoke-gh3220", "--observe-samples"];
    if std::env::var("JANUS_TEST_GH3220").as_deref() != Ok("GH3220_Nordic")
        || !(passive || args == ["--smoke-gh3220"])
    {
        return Err("Requires the dedicated GH3220_Nordic acceptance opt-in.".into());
    }
    let devices = scan_ble(Duration::from_secs(18))?
        .recv_timeout(Duration::from_secs(24))
        .map_err(|_| "Scan did not complete")??;
    let matches = devices
        .iter()
        .filter(|d| d.name.as_deref() == Some("GH3220_Nordic"))
        .count();
    println!(
        "BLE scan: {} devices, {} GH3220_Nordic matches",
        devices.len(),
        matches
    );
    let target = gh3220_target(&devices).ok_or("No unique GH3220_Nordic found")?;
    let ready = target
        .open_gh3220_for_smoke()
        .map_err(|error| match error.as_str() {
            "target busy"
            | "occupancy unavailable"
            | "Missing or ambiguous GH3220 Notify"
            | "Missing or ambiguous GH3220 Write" => error,
            _ => "Could not open GH3220_Nordic via BLE".into(),
        })?;
    let mut app = AppService::new();
    let device = app
        .attach_ble(ready)
        .map_err(|_| "Could not attach BLE session")?;
    let result = (|| {
        let base = app
            .stream_binding(device)
            .map_err(|_| "No live session binding")?;
        let binding = app
            .bind_protocol(base, "gh-uprotocol", 1, None)
            .map_err(|_| "Could not bind GH3220 protocol")?;

        if passive {
            let deadline = Instant::now() + Duration::from_secs(24);
            let mut counts = std::collections::BTreeMap::<
                u8,
                (u64, usize, u64, std::collections::BTreeSet<String>),
            >::new();
            while Instant::now() < deadline {
                app.pump();
                for group in app
                    .gh_groups(binding)
                    .map_err(|_| "Could not read live function list")?
                {
                    let state = counts.entry(group.function_id).or_default();
                    let batch = app
                        .gh_records(&group, state.0)
                        .map_err(|_| "Could not read live function rows")?;
                    state.0 = batch.cursor;
                    state.1 = group.fields.len();
                    for row in batch.records {
                        let mut has_algo = false;
                        for (key, _) in row.fields.iter() {
                            if let Some((_, index)) = key.split_once(".algo[") {
                                has_algo = true;
                                state.3.insert(index.trim_end_matches(']').to_owned());
                            }
                        }
                        state.2 += u64::from(has_algo);
                    }
                }
                sleep(Duration::from_millis(20));
            }
            if counts.is_empty() {
                println!("No parsed frames arrived in the passive window");
            }
            for (id, (frames, fields, algo_rows, indices)) in counts {
                println!(
                    "F{id}: frames={frames}, fields={fields}, algo_rows={algo_rows}, slots={indices:?}"
                );
            }
            return Ok(0);
        }

        let events = app.subscribe(EventFilter::all());
        let mut decoder = Decoder::default();
        let mut observe_echo = |probe: bool| {
            for event in events.try_iter() {
                if probe
                    && let AppEvent::FrameReceived { device_id, frame } = event
                    && device_id == device
                    && frame.direction == Direction::Rx
                {
                    for decoded in decoder.push_decoded(&frame.raw) {
                        if decoded.kind == FrameKind::Other(0x05) {
                            println!("  GATT Notify 0x05: {:02X?}", decoded.payload);
                        }
                    }
                }
            }
        };

        let mut failed = 0;
        let mut probe = |id: &str, kind: Option<u8>, command: Option<Gh3220Command>| {
            // Leave quiet time between opcodes; do not automatically retransmit.
            sleep(Duration::from_millis(140));
            app.pump();
            observe_echo(false);
            let ticket = match command {
                Some(command) => app.prepare_gh3220(binding, &command),
                None => app.prepare_typed(binding, id, kind),
            };
            let request_id = match ticket.and_then(|ticket| app.submit_typed(ticket)) {
                Ok(request_id) => request_id,
                Err(_) => {
                    println!("{id} {kind:?}: not submitted");
                    failed += 1;
                    return;
                }
            };
            let until = Instant::now() + Duration::from_secs(8);
            while Instant::now() < until {
                app.pump();
                observe_echo(id == "gh3220.package_test");
                if let Some(status) = app.typed_status(binding)
                    && status.request_id == request_id
                    && !matches!(status.phase, TypedPhase::Queued | TypedPhase::Transmitted)
                {
                    println!(
                        "{id} {kind:?}: {:?} ({} ms)",
                        status.phase, status.elapsed_ms
                    );
                    if status.phase == TypedPhase::Matched {
                        let value = status.value.unwrap_or_default();
                        if id == "gh3220.version" && kind == Some(1) {
                            let text = String::from_utf8_lossy(&value);
                            let clean: String = text
                                .trim_end_matches('\0')
                                .chars()
                                .filter(|c| !c.is_control())
                                .collect();
                            println!("  Firmware: {clean}");
                        } else if id != "gh3220.version" {
                            println!("  Returned: {value:02X?}");
                        }
                    } else {
                        failed += 1;
                    }
                    return;
                }
                sleep(Duration::from_millis(10));
            }
            println!("{id} {kind:?}: no terminal result before harness timeout");
            failed += 1;
        };
        probe("gh3220.version", Some(1), None);
        probe("gh3220.max_len", None, None);
        probe("gh3220.opened_func", None, None);
        for kind in [0, 1, 2, 3, 16] {
            probe("gh3220.debug_status", Some(kind), None);
        }
        probe(
            "gh3220.reg_read",
            None,
            Some(Gh3220Command::RegRead {
                addr: 0x0034,
                count: 1,
            }),
        );
        probe(
            "gh3220.package_test",
            None,
            Some(Gh3220Command::PackageTest {
                data: vec![0x0c, 0x2d],
            }),
        );
        Ok::<_, String>(failed)
    })();
    app.disconnect(device)
        .map_err(|_| "Could not close BLE session")?;
    let until = Instant::now() + Duration::from_secs(8);
    let mut closed = false;
    while Instant::now() < until {
        app.pump();
        if app.session_key(device).is_none() {
            closed = true;
            break;
        }
        sleep(Duration::from_millis(10));
    }
    if !closed {
        return Err("BLE close not observed before harness timeout.".into());
    }
    println!("BLE session closed");
    match result? {
        0 => Ok(()),
        n => Err(format!("{n} probe(s) did not match a reply")),
    }
}
