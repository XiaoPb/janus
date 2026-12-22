//! Bounded runs on resident-owned device routes. Never opens a route or
//! replaces an existing app/Lua run. Losing the route drops the run lease.
use super::*;
use janus_services::{
    AppService, Route,
    automation::{AutomationState, ReplyRule, Step},
};
use serde::Deserialize;

const MAX_STEPS: usize = 32;
const MAX_RULES: usize = 8;
const MAX_LIFETIME: u64 = 600_000;

pub(super) struct Run {
    id: u64,
    _lease: Arc<()>,
    needs_rx: bool,
}

pub(super) fn stop_receive_run(
    state: &mut RouteState,
    service: &mut AppService,
    key: SessionKey,
    now: Instant,
) {
    if state.run.as_ref().is_some_and(|run| run.needs_rx)
        && let Some(run) = state.run.take()
    {
        service.automation_stop(key, run.id, now);
    }
}

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        "automation_start_timer"
            | "automation_run_sequence"
            | "automation_start_reply"
            | "automation_status"
            | "automation_stop"
    )
}

pub(super) fn allows(global: Permissions, mask: u16, method: &str) -> bool {
    let scope = Direct::route_permissions(mask, global);
    handles(method)
        && global.connections
        && scope.send
        && mask & Direct::Automation.bit() != 0
        && (method != "automation_start_reply" || scope.receive)
}

pub(super) fn tools(global: Permissions, mask: u16) -> Vec<Value> {
    let hex = json!({"type":"string","minLength":2,"maxLength":MAX_BYTES*2});
    let pattern = json!({"type":"string","minLength":1,"maxLength":256});
    let mode = json!({"enum":["text","hex","regex"]});
    let run = json!({"type":"integer","minimum":1});
    let step = json!({"oneOf":[
        {"type":"object","additionalProperties":false,"required":["kind","hex"],"properties":{"kind":{"const":"send"},"hex":hex}},
        {"type":"object","additionalProperties":false,"required":["kind","ms"],"properties":{"kind":{"const":"wait"},"ms":{"type":"integer","minimum":0,"maximum":60000}}},
        {"type":"object","additionalProperties":false,"required":["kind","mode","pattern","timeout_ms"],"properties":{"kind":{"const":"expect"},"mode":mode,"pattern":pattern,"timeout_ms":{"type":"integer","minimum":1,"maximum":60000}}}
    ]});
    let rule = json!({"type":"object","additionalProperties":false,
        "required":["mode","pattern","hex","limit"],"properties":{
            "mode":mode,"pattern":pattern,"hex":hex,
            "limit":{"type":"integer","minimum":1,"maximum":100},
            "cooldown_ms":{"type":"integer","minimum":100,"maximum":60000},
            "delay_ms":{"type":"integer","minimum":0,"maximum":60000}}});
    [
        ("automation_start_timer", "Run a finite periodic send on the granted TX route.",
            vec!["device","hex","every_ms","count"], json!({
                "hex":hex,"every_ms":{"type":"integer","minimum":10,"maximum":60000},
                "count":{"type":"integer","minimum":1,"maximum":100},"immediate":{"type":"boolean"}})),
        ("automation_run_sequence", "Run bounded send, wait and expect steps on this connection.",
            vec!["device","steps"], json!({"steps":{"type":"array","minItems":1,"maxItems":MAX_STEPS,"items":step}})),
        ("automation_start_reply", "Reply to matches on the granted RX route only.",
            vec!["device","rules","duration_ms"], json!({
                "rules":{"type":"array","minItems":1,"maxItems":MAX_RULES,"items":rule},
                "duration_ms":{"type":"integer","minimum":100,"maximum":MAX_LIFETIME}})),
        ("automation_status", "Read counters for a run created by this client.",
            vec!["device","run"], json!({"run":run})),
        ("automation_stop", "Stop this client's exact run; admitted writes may still settle.",
            vec!["device","run"], json!({"run":run})),
    ].into_iter().filter(|(name,_,_,_)| allows(global, mask, name))
        .map(|(name,description,required,mut properties)| {
            properties["device"] = json!({"type":"integer","minimum":1});
            json!({"name":name,"description":description,"inputSchema":{
                "type":"object","additionalProperties":false,"required":required,"properties":properties}})
        }).collect()
}

type Args = serde_json::Map<String, Value>;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum InputStep {
    Send {
        hex: String,
    },
    Wait {
        ms: u64,
    },
    Expect {
        mode: String,
        pattern: String,
        timeout_ms: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRule {
    mode: String,
    pattern: String,
    hex: String,
    limit: u64,
    #[serde(default)]
    delay_ms: u64,
    cooldown_ms: Option<u64>,
}

fn valid_match(mode: &str, pattern: &str) -> bool {
    matches!(mode, "text" | "hex" | "regex") && !pattern.is_empty() && pattern.len() <= 256
}

fn steps(args: &Args) -> Option<Vec<Step>> {
    let input = args.get("steps")?.as_array()?;
    if !(1..=MAX_STEPS).contains(&input.len()) {
        return None;
    }
    input
        .iter()
        .map(|item| {
            Some(match serde_json::from_value(item.clone()).ok()? {
                InputStep::Send { hex } => Step::Send(parse_hex(&hex)?),
                InputStep::Wait { ms } if ms <= 60_000 => Step::Wait(ms),
                InputStep::Expect {
                    mode,
                    pattern,
                    timeout_ms,
                } if valid_match(&mode, &pattern) && (1..=60_000).contains(&timeout_ms) => {
                    Step::Expect {
                        mode,
                        pattern,
                        timeout_ms,
                    }
                }
                _ => return None,
            })
        })
        .collect()
}

fn rules(args: &Args) -> Option<Vec<ReplyRule>> {
    let input = args.get("rules")?.as_array()?;
    if !(1..=MAX_RULES).contains(&input.len()) {
        return None;
    }
    input
        .iter()
        .map(|item| {
            let r: InputRule = serde_json::from_value(item.clone()).ok()?;
            let cooldown_ms = r.cooldown_ms.unwrap_or(250);
            if !valid_match(&r.mode, &r.pattern)
                || !(1..=100).contains(&r.limit)
                || r.delay_ms > 60_000
                || !(100..=60_000).contains(&cooldown_ms)
            {
                return None;
            }
            Some(ReplyRule {
                mode: r.mode,
                pattern: r.pattern,
                reply: parse_hex(&r.hex)?,
                delay_ms: r.delay_ms,
                cooldown_ms,
                limit: Some(r.limit),
            })
        })
        .collect()
}

fn only(args: &Args, keys: &[&str]) -> bool {
    args.keys().all(|k| keys.contains(&k.as_str()))
}

pub(super) fn execute(
    state: &mut RouteState,
    service: &mut AppService,
    name: &str,
    args: &Args,
) -> Value {
    let Some(key) = state
        .binding
        .filter(|_| state.owned && state.permissions.send)
    else {
        return failure("Automation requires a writable connection opened by this client");
    };
    let now = Instant::now();
    if matches!(name, "automation_status" | "automation_stop") {
        let Some(id) = state
            .run
            .as_ref()
            .filter(|r| {
                only(args, &["run"]) && Some(r.id) == args.get("run").and_then(Value::as_u64)
            })
            .map(|r| r.id)
        else {
            return failure("Unknown automation run");
        };
        let Some(snapshot) = service.automation_snapshot(key).filter(|s| s.id == id) else {
            return failure("Automation run no longer available");
        };
        return if name == "automation_stop" {
            let stopped = service.automation_stop(key, id, now);
            output(json!({"run":id,"stopping":stopped}))
        } else {
            let status = match snapshot.state {
                AutomationState::Running => "running",
                AutomationState::Paused => "paused",
                AutomationState::Stopping => "stopping",
                AutomationState::Stopped => "stopped",
                AutomationState::Completed => "completed",
                AutomationState::Failed => "failed",
            };
            output(
                json!({"run":id,"status":status,"submitted":snapshot.submitted,"written":snapshot.written,
                "matched":snapshot.matched,"step":snapshot.step}),
            )
        };
    }
    let (tx, rx, gatt) = match &state.scope {
        Scope::Uart | Scope::Tcp | Scope::Rtt { .. } => {
            (Route::Default, Some(Route::Default), None)
        }
        Scope::Ble { rx, tx, mode } => ((*tx).into(), Some((*rx).into()), Some(*mode)),
        Scope::Mqtt { rx, tx } if !tx.is_empty() => (
            Route::Topic(tx.clone()),
            (!rx.is_empty()).then(|| Route::Topic(rx.clone())),
            None,
        ),
        _ => return failure("Automation requires an exact transmit route"),
    };
    let request = |bytes: Vec<u8>| SendRequest {
        route: tx.clone(),
        ..SendRequest::bytes(bytes)
    };
    let rx = rx.filter(|_| state.permissions.receive && state.mqtt_rx_active());
    let mut needs_rx = name == "automation_start_reply";
    let mut life = MAX_LIFETIME;
    let outcome = match name {
        "automation_start_timer" if only(args, &["hex", "every_ms", "count", "immediate"]) => {
            let Some(hex) = args.get("hex").and_then(Value::as_str).and_then(parse_hex) else {
                return failure("Invalid timer bytes");
            };
            let Some(every) = direct_number::<u64>(args, "every_ms", None)
                .filter(|ms| (10..=60_000).contains(ms))
            else {
                return failure("Invalid timer interval");
            };
            let Some(count) = direct_number::<u64>(args, "count", None)
                .filter(|n| (1..=100).contains(n) && every * n < MAX_LIFETIME)
            else {
                return failure("Invalid timer count or duration");
            };
            let immediate = match args.get("immediate") {
                None => true,
                Some(Value::Bool(value)) => *value,
                _ => return failure("Invalid timer immediate option"),
            };
            service.automation_start(
                key,
                request(hex),
                Duration::from_millis(every),
                Some(count),
                immediate,
                now,
            )
        }
        "automation_run_sequence" if only(args, &["steps"]) => {
            let Some(steps) = steps(args) else {
                return failure("Invalid automation steps");
            };
            needs_rx = steps.iter().any(|s| matches!(s, Step::Expect { .. }));
            if needs_rx && rx.is_none() {
                return failure("Expect requires an authorized receive route");
            }
            service.automation_sequence(
                key,
                request(Vec::new()),
                rx.unwrap_or(Route::Default),
                &steps,
                now,
            )
        }
        "automation_start_reply" if only(args, &["rules", "duration_ms"]) => {
            let Some(rx) = rx else {
                return failure("Reply requires an authorized receive route");
            };
            let Some(rules) = rules(args) else {
                return failure("Invalid reply rules");
            };
            let Some(ms) = direct_number(args, "duration_ms", None)
                .filter(|ms| (100..=MAX_LIFETIME).contains(ms))
            else {
                return failure("Invalid reply duration");
            };
            life = ms;
            service.automation_reply(key, request(Vec::new()), rx, &rules, now)
        }
        _ => return failure("Invalid automation arguments"),
    };
    let Ok(id) = outcome else {
        return failure("Automation rejected: check routes, rules or an active run");
    };
    let Some(lease) =
        service.automation_resident_owner(key, id, now + Duration::from_millis(life), gatt)
    else {
        service.automation_stop(key, id, now);
        return failure("Could not reserve automation ownership");
    };
    state.run = Some(Run {
        id,
        _lease: lease,
        needs_rx,
    });
    output(json!({"run":id,"status":"running"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    fn call(app: &mut AppService, state: &mut RouteState, name: &str, args: Value) -> Value {
        execute(state, app, name, args.as_object().unwrap())
    }

    fn data(reply: Value) -> Value {
        assert_ne!(reply["isError"], true, "{reply}");
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn wait(app: &mut AppService, until: impl Fn(&AppService) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !until(app) {
            assert!(Instant::now() < deadline, "automation condition timed out");
            app.pump();
            let now = Instant::now();
            app.automation_tick_timers(now);
            app.automation_tick_non_timers(now);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn timer_sequence_and_reply_use_the_real_loopback_and_drop_revoked_lease() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let key = app.session_key(id).unwrap();
        let mut state = RouteState::new(key, Scope::Tcp, Level::Advanced.permissions());
        let timer = json!({"hex":"41","every_ms":80,"count":2});
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "automation_start_timer",
                timer.clone()
            )["isError"],
            true
        );
        state.owned = true;

        let id = data(call(&mut app, &mut state, "automation_start_timer", timer))["run"]
            .as_u64()
            .unwrap();
        assert_eq!(
            call(&mut app, &mut state, "automation_stop", json!({"run":id+1}))["isError"],
            true
        );
        wait(&mut app, |app| {
            app.automation_snapshot(key)
                .is_some_and(|s| s.state == AutomationState::Completed)
        });
        let mut bytes = [0; 2];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"AA");

        let sequence = json!({"steps":[{"kind":"send","hex":"42"},
            {"kind":"expect","mode":"text","pattern":"ACK","timeout_ms":1500},
            {"kind":"wait","ms":60},{"kind":"send","hex":"43"}]});
        state.permissions.receive = false;
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "automation_run_sequence",
                sequence.clone()
            )["isError"],
            true
        );
        state.permissions.receive = true;
        let run = data(call(
            &mut app,
            &mut state,
            "automation_run_sequence",
            sequence,
        ))["run"]
            .as_u64()
            .unwrap();
        wait(&mut app, |app| {
            app.automation_snapshot(key).unwrap().written == 1
        });
        peer.read_exact(&mut bytes[..1]).unwrap();
        assert_eq!(bytes[0], b'B');
        peer.write_all(b"ACK").unwrap();
        wait(&mut app, |app| {
            app.automation_snapshot(key)
                .is_some_and(|s| s.state == AutomationState::Completed)
        });
        peer.read_exact(&mut bytes[..1]).unwrap();
        assert_eq!(bytes[0], b'C');
        assert_eq!(
            data(call(
                &mut app,
                &mut state,
                "automation_status",
                json!({"run":run})
            ))["matched"],
            1
        );

        let reply = json!({"rules":[{"mode":"text","pattern":"query","hex":"44","limit":2}],"duration_ms":3000});
        let run = data(call(&mut app, &mut state, "automation_start_reply", reply))["run"]
            .as_u64()
            .unwrap();
        peer.write_all(b"query").unwrap();
        wait(&mut app, |app| {
            app.automation_snapshot(key).unwrap().written == 1
        });
        peer.read_exact(&mut bytes[..1]).unwrap();
        assert_eq!(bytes[0], b'D');
        assert_eq!(app.automation_snapshot(key).unwrap().id, run);
        state.run = None; // capability revocation drops the only lease
        peer.write_all(b"query").unwrap();
        wait(&mut app, |app| {
            app.automation_snapshot(key).unwrap().state == AutomationState::Stopped
        });
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut bytes).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn capability_requires_explicit_send_and_receive_for_replies() {
        let global = Level::Advanced.permissions();
        let mask = Direct::Automation.bit() | Direct::Send.bit();
        assert!(allows(global, mask, "automation_start_timer"));
        assert!(!allows(global, mask, "automation_start_reply"));
        assert!(allows(
            global,
            mask | Direct::Receive.bit(),
            "automation_start_reply"
        ));
        assert!(tools(global, Direct::Send.bit() | Direct::Receive.bit()).is_empty());
    }
}
