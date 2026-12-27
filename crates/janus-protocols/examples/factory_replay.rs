//! Offline audit of MCU exchanges or a GH3036 register download.
//! No transport handles. Input is a single bounded JSON document.
use janus_protocols::{
    capabilities::{GhRpcCommand, preview_gh_rpc},
    profile::builtin,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, Read};

#[derive(Deserialize)]
#[serde(tag = "protocol", deny_unknown_fields)]
enum Trace {
    #[serde(rename = "gh3036-mcu")]
    RpcMcu {
        items: Vec<RpcItem>,
        exchanges: Vec<Exchange>,
    },
    #[serde(rename = "gh-uprotocol")]
    Mpt {
        items: Vec<Item>,
        events: Vec<Event>,
    },
    #[serde(rename = "gh-rpc")]
    Download {
        regs: Vec<(u16, u16)>,
        replies: Vec<(String, Vec<u8>)>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    item: u8,
    sampling_ms: u32,
}
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "snake_case")]
enum Event {
    // Relative milliseconds, opcode, payload (after frame decoding).
    Tx(u64, u8, Vec<u8>),
    Rx(u64, u8, Vec<u8>),
    Environment(u64),
    Cancel(u64),
}
struct Replay {
    events: std::vec::IntoIter<Event>,
    time: u64,
    sampling_ms: u64,
}
impl Replay {
    fn next(&mut self) -> Result<Event, String> {
        let event = self.events.next().ok_or("incomplete trace")?;
        let t = match event {
            Event::Tx(t, ..) | Event::Rx(t, ..) | Event::Environment(t) | Event::Cancel(t) => t,
        };
        if t < self.time {
            return Err("time reversed".into());
        }
        self.time = t;
        Ok(event)
    }
    fn exchange(&mut self, op: u8, arg: u8, timeout: u64, delay: u64) -> Result<Vec<u8>, String> {
        let last = self.time;
        if !matches!(self.next()?, Event::Tx(_, cmd, p) if cmd == op && p == [arg]) {
            return Err(format!("expected TX {op:02X} {arg:02X}"));
        }
        if self.time - last < delay {
            return Err(format!("early TX {op:02X}"));
        }
        let sent = self.time;
        let Event::Rx(_, cmd, p) = self.next()? else {
            return Err(format!("missing RX {op:02X}"));
        };
        if cmd != op || self.time - sent >= timeout {
            return Err(format!("wrong or late RX {op:02X}"));
        }
        if matches!(op, 0x10 | 0x80 | 0x82) {
            match p.as_slice() {
                [0] => {}
                [code] => return Err(format!("rejected {op:02X}: {code:02X}")),
                _ => return Err(format!("invalid ACK {op:02X}")),
            }
        }
        Ok(p)
    }
    // A cancellation between acknowledged requests can be audited without
    // guessing which transaction an in-flight response belongs to.
    fn measure(&mut self, i: &Item, delay: u64) -> Result<Option<Vec<u16>>, String> {
        let id = i.item;
        let Some(Event::Tx(sent, ..)) = self.events.as_slice().first().cloned() else {
            return Err("expected start request".into());
        };
        self.exchange(0x80, id, 10000, delay)?;
        let start = self.time;
        let mut wait = 0;
        loop {
            if matches!(self.events.as_slice().first(), Some(Event::Cancel(_))) {
                self.next()?;
                self.exchange(0x82, 0, 2000, 0)?;
                return Ok(None);
            }
            let status = self.exchange(0x83, 0, 1000, wait)?;
            if self.time - start >= 12000.max(u64::from(i.sampling_ms) + 5000) {
                return Err("idle deadline".into());
            }
            match status.as_slice() {
                [255, 0] => break,
                [item, 0 | 1] if *item == id => wait = 100,
                _ => return Err("invalid or foreign status".into()),
            }
        }
        let idle = self.time;
        self.sampling_ms += idle - sent;
        wait = 0;
        loop {
            let result = self.exchange(0x81, 0, 1000, wait)?;
            if self.time - idle >= 8000 {
                return Err("publication deadline".into());
            }
            if result == [255, 0] {
                wait = 100;
                continue;
            }
            let n = [1, 16, 4, 24, 24, 24][usize::from(id)];
            if result.len() != 2 + 2 * n || result[0] != id || usize::from(result[1]) != n {
                return Err(format!("expected item {id}, {n} words"));
            }
            return Ok(Some(
                result[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|v| u16::from_le_bytes(*v))
                    .collect(),
            ));
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RpcItem {
    mode: u8,
    channels: usize,
    regs: Vec<(u16, u16)>,
    sampling_ms: u32,
    environment_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    tx_ms: u64,
    rx_ms: u64,
    key: String,
    params: Vec<u8>,
    invoke: Option<u8>,
    reply_key: String,
    reply: Vec<u8>,
}
enum Step {
    Command(GhRpcCommand),
    StopAll,
}
impl From<GhRpcCommand> for Step {
    fn from(c: GhRpcCommand) -> Self {
        Self::Command(c)
    }
}
struct RpcReplay {
    exchanges: std::vec::IntoIter<Exchange>,
    time: u64,
    used: [bool; 256],
}
impl RpcReplay {
    fn exchange(&mut self, step: impl Into<Step>, wait: u64) -> Result<Vec<u16>, String> {
        use janus_protocols::{
            rpc::{RpcDecoder, RpcFrame},
            session::BinaryMessage,
        };
        let x = self.exchanges.next().ok_or("missing transaction")?;
        let profile = builtin("gh-rpc")?;
        let invoke = x.invoke.unwrap_or(0);
        if x.invoke.is_some() && std::mem::replace(&mut self.used[invoke as usize], true) {
            return Err("reused invoke".into());
        }
        let request = match step.into() {
            Step::Command(c) => preview_gh_rpc(&profile, &c, invoke)?,
            Step::StopAll => GhRpcCommand::preview_factory_stop_all(&profile, invoke)?,
        };
        if x.tx_ms.checked_sub(self.time).is_none_or(|v| v < wait)
            || x.rx_ms
                .checked_sub(x.tx_ms)
                .is_none_or(|v| v >= request.timeout_ms)
        {
            return Err(format!("invalid timing for {}", x.key));
        }
        let tx = RpcDecoder::default()
            .feed(&request.bytes)
            .pop()
            .ok_or("no TX")?
            .map_err(|_| "invalid TX")?;
        if tx.key != x.key.as_bytes() || tx.params != x.params || tx.invoke != x.invoke {
            return Err(format!("unexpected TX at {} ms", x.tx_ms));
        }
        let rx = RpcFrame::command(x.reply_key.as_bytes(), None, None, &x.reply)
            .map_err(|_| "invalid reply")?;
        let reply = request
            .matcher
            .matches(&BinaryMessage::Rpc(rx))
            .ok_or_else(|| format!("unmatched reply for {}", x.key))?;
        self.time = x.rx_ms;
        Ok(reply
            .value
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes(*v))
            .collect())
    }
    fn run(mut self, items: Vec<RpcItem>) -> Result<Value, String> {
        use GhRpcCommand::*;
        if items.windows(2).any(|v| v[0].mode >= v[1].mode)
            || items.iter().any(|i| {
                !matches!(i.mode, 4 | 8 | 16 | 32)
                    || !(1..=20).contains(&i.channels)
                    || !(1..=300).contains(&i.regs.len())
                    || i.sampling_ms == 0
                    || i.regs.iter().any(|r| r.0 >= 0xfffe)
            })
        {
            return Err("invalid MCU item, register table or FG width".into());
        }
        self.exchange(WorkMode { mode: 2 }, 0)?;
        self.exchange(Step::StopAll, 100)?;
        self.exchange(FactorySet { mode: 1 }, 0)?;
        let init = self.exchange(FactoryGet { mode: 1 }, 500)?;
        if init != [1] {
            return Err("MCU initialization failed; no App fallback".into());
        }
        self.exchange(FactorySet { mode: 2 }, 0)?;
        let uid = self.exchange(FactoryGet { mode: 2 }, 100)?;
        if uid.len() != 16 || uid.chunks_exact(8).any(|h| h.iter().all(|&v| v == 0)) {
            return Err("invalid MCU UID halves".into());
        }
        let mut rows = vec![];
        for item in items {
            let mode = item.mode;
            if mode == 32 {
                let t = item
                    .environment_ms
                    .ok_or("missing environment confirmation")?;
                if t < self.time {
                    return Err("early environment confirmation".into());
                }
                self.time = t;
            } else if item.environment_ms.is_some() {
                return Err("unexpected environment confirmation".into());
            }
            self.exchange(FactorySet { mode }, 0)?;
            self.exchange(DownloadBegin, 100)?;
            for regs in item.regs.chunks(50) {
                self.exchange(
                    RegList {
                        regs: regs.to_vec(),
                    },
                    0,
                )?;
            }
            self.exchange(DownloadEnd, 0)?;
            self.exchange(
                Switch {
                    mask: 0x40,
                    on: true,
                },
                0,
            )?;
            self.exchange(
                Switch {
                    mask: 0x40,
                    on: false,
                },
                item.sampling_ms.into(),
            )?;
            let words = self.exchange(FactoryGet { mode }, 1000)?;
            if words.len() != item.channels {
                return Err("wrong FG width".into());
            }
            rows.push(
                json!({"mode":mode,"words":words,"regs":item.regs,"sampling_ms":item.sampling_ms}),
            );
        }
        if self.exchanges.next().is_some() {
            return Err("extra transaction".into());
        }
        Ok(
            json!({"source":"offline","branch":"gh3036-mcu","init":init,"uid_halves_valid":[true,true],"rows":rows,"finished_ms":self.time}),
        )
    }
}
fn audit(trace: Trace) -> Result<Value, String> {
    match trace {
        Trace::RpcMcu { items, exchanges } => RpcReplay {
            exchanges: exchanges.into_iter(),
            time: 0,
            used: [false; 256],
        }
        .run(items),
        Trace::Download { regs, replies } => {
            if !(1..=300).contains(&regs.len()) {
                return Err("expected 1..300 pairs".into());
            }
            let profile = builtin("gh-rpc").unwrap();
            let commands = std::iter::once(GhRpcCommand::DownloadBegin)
                .chain(
                    regs.chunks(50)
                        .map(|r| GhRpcCommand::RegList { regs: r.to_vec() }),
                )
                .chain(std::iter::once(GhRpcCommand::DownloadEnd));
            let frames = commands
                .enumerate()
                .map(|(i, cmd)| {
                    let invoke = (i + 1) as u8;
                    let request = preview_gh_rpc(&profile, &cmd, invoke)?;
                    let (key, params) = replies.get(i).ok_or("missing reply")?;
                    let frame =
                        janus_protocols::rpc::RpcFrame::command(key.as_bytes(), None, None, params)
                            .map_err(|_| "invalid RPC reply")?;
                    let message = janus_protocols::session::BinaryMessage::Rpc(frame);
                    if request.matcher.matches(&message).is_none() {
                        return Err(format!(
                            "download step {invoke}: rejected or unmatched reply"
                        ));
                    }
                    Ok(json!({"id":cmd.id(),"invoke":invoke,"bytes":request.bytes}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            if replies.len() != frames.len() {
                return Err("missing or extra status".into());
            }
            Ok(json!({"source":"offline","download":frames}))
        }
        Trace::Mpt { items, events } => {
            if items.is_empty()
                || items.iter().any(|i| i.item > 5)
                || items.windows(2).any(|w| w[0].item >= w[1].item)
            {
                return Err("invalid item order".into());
            }
            let mut r = Replay {
                events: events.into_iter(),
                time: 0,
                sampling_ms: 0,
            };
            r.exchange(0x10, 7, 2000, 0)?;
            let entered = r.time;
            let mut rows = vec![];
            let mut cancelled = None;
            for i in items {
                if i.item == 5 && !matches!(r.next()?, Event::Environment(_)) {
                    return Err("environment confirmation required".into());
                }
                let delay = 300u64.saturating_sub(r.time - entered);
                r.sampling_ms = 0;
                let Some(mut words) = r.measure(&i, delay)? else {
                    cancelled = Some(i.item);
                    break;
                };
                let retry = i.item == 1 && words.iter().all(|&v| v == 0);
                if retry {
                    let Some(next) = r.measure(&i, 0)? else {
                        cancelled = Some(i.item);
                        break;
                    };
                    words = next;
                }
                if (i.item == 0 && words != [1]) || (i.item == 1 && words.iter().all(|&v| v == 0)) {
                    return Err(format!("invalid initialization or UID at item {}", i.item));
                }
                rows.push(json!({"item":i.item,"words":words,"retried":retry,"sampling_ms":r.sampling_ms}));
            }
            r.exchange(0x10, 3, 2000, 0)?;
            if r.events.next().is_some() {
                return Err("trailing event".into());
            }
            Ok(
                json!({"source":"offline","items":rows,"cancelled_item":cancelled,"settled_at_ms":r.time.checked_add(200).ok_or("clock overflow")?}),
            )
        }
    }
}
fn main() -> Result<(), String> {
    let mut input = Vec::new();
    io::stdin()
        .take(131073)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > 131072 {
        return Err("trace exceeds 128 KiB".into());
    }
    let trace = serde_json::from_slice(&input).map_err(|e| e.to_string())?;
    println!("{}", audit(trace)?);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_requires_stop_and_exit_receipts() {
        let run = |ack: Vec<u8>, exit: Vec<u8>| {
            changed(|v| {
                v.truncate(6);
                v.extend([
                    Event::Cancel(400),
                    Event::Tx(401, 130, vec![0]),
                    Event::Rx(402, 130, ack),
                    Event::Tx(403, 16, vec![3]),
                    Event::Rx(404, 16, exit),
                ]);
            })
        };
        let report = run(vec![0], vec![0]).unwrap();
        assert_eq!(report["cancelled_item"], 0);
        assert_eq!(report["items"], json!([]));
        assert!(run(vec![], vec![0]).unwrap_err().contains("invalid ACK 82"));
        assert!(run(vec![2], vec![0]).unwrap_err().contains("rejected 82"));
        assert!(run(vec![0], vec![1]).unwrap_err().contains("rejected 10"));
    }
    fn mpt() -> Trace {
        serde_json::from_str(include_str!("fixtures/mpt.json")).unwrap()
    }
    fn changed(f: impl FnOnce(&mut Vec<Event>)) -> Result<Value, String> {
        let mut t = mpt();
        if let Trace::Mpt { events, .. } = &mut t {
            f(events)
        }
        audit(t)
    }
    #[test]
    fn six_items_and_endian() {
        let result = audit(mpt()).unwrap();
        for (i, n) in [1, 16, 4, 24, 24, 24].into_iter().enumerate() {
            let v = result["items"][i]["words"].as_array().unwrap();
            assert_eq!(v.len(), n);
            assert_eq!(v[0], 1 + 256 * i);
        }
    }
    #[test]
    fn trace_requires_ack_idle_publication_and_exit() {
        for (index, payload, error) in [
            (3, vec![], "invalid ACK"),
            (3, vec![8], "rejected"),
            (5, vec![255, 1], "invalid or foreign"),
            (7, vec![0, 0], "expected TX 83"),
            (11, vec![1, 1, 1, 0], "expected item"),
            (11, vec![0, 0], "expected item"),
            (11, vec![0, 1, 1], "expected item"),
            (11, vec![0, 1, 0, 0], "invalid initialization"),
            (64, vec![1], "rejected"),
        ] {
            let e = changed(|v| {
                let Event::Rx(_, _, p) = &mut v[index] else {
                    panic!()
                };
                *p = payload
            })
            .unwrap_err();
            assert!(e.contains(error), "{index}: {e}");
        }
        assert!(
            changed(|v| v.retain(|e| !matches!(e, Event::Environment(_))))
                .unwrap_err()
                .contains("environment")
        );
    }
    #[test]
    fn check_deadlines() {
        for (index, delta, expected) in [
            (2, -2, "early"),
            (3, 9999, "late"),
            (6, 12000, "idle deadline"),
            (10, 8000, "publication deadline"),
        ] {
            let err = changed(|v| {
                for event in &mut v[index..] {
                    let t = match event {
                        Event::Tx(t, ..)
                        | Event::Rx(t, ..)
                        | Event::Environment(t)
                        | Event::Cancel(t) => t,
                    };
                    *t = t.checked_add_signed(delta).unwrap()
                }
            })
            .unwrap_err();
            assert!(err.contains(expected), "{err}")
        }
    }
    #[test]
    fn uid_retry_once() {
        for success in [true, false] {
            let result = changed(|v| {
                let mut copy = v[12..22].to_vec();
                let Event::Rx(_, _, p) = &mut copy[9] else {
                    panic!()
                };
                p[2..].fill(0);
                if !success {
                    v[21] = copy[9].clone()
                }
                for e in &mut v[12..] {
                    let t = match e {
                        Event::Tx(t, ..)
                        | Event::Rx(t, ..)
                        | Event::Environment(t)
                        | Event::Cancel(t) => t,
                    };
                    *t += 300
                }
                v.splice(12..12, copy);
            });
            if success {
                assert_eq!(result.unwrap()["items"][1]["retried"], true)
            } else {
                assert!(result.unwrap_err().contains("UID"))
            }
        }
    }
    #[test]
    fn rpc_mcu_timing_uid_download_and_result_are_independent_gates() {
        let trace =
            || serde_json::from_str::<Value>(include_str!("fixtures/gh3036-mcu.json")).unwrap();
        let run = |v: Value| audit(serde_json::from_value(v).unwrap());
        assert_eq!(run(trace()).unwrap()["rows"][0]["words"], json!([1, 2]));
        for i in [1, 3, 5, 7, 11, 12] {
            let mut v = trace();
            let tx = &mut v["exchanges"][i]["tx_ms"];
            *tx = json!(tx.as_u64().unwrap() - 1);
            assert!(run(v).is_err());
        }
        for (i, key, bad) in [
            (1, "params", json!([41, 0, 0, 0, 0, 89, 0])),
            (3, "reply", json!([101, 1, 0, 0])),
            (8, "reply", json!([25, 2, 25, 6])),
            (9, "reply", json!([25, 3, 25, 7])),
            (12, "reply", json!([101, 1, 1, 0])),
            (12, "rx_ms", json!(9000)),
            (12, "reply_key", json!("GH3X_RegsReadCmd")),
        ] {
            let mut v = trace();
            v["exchanges"][i][key] = bad;
            assert!(run(v).is_err());
        }
        for start in [2, 18] {
            let mut v = trace();
            for i in start..start + 16 {
                v["exchanges"][5]["reply"][i] = json!(0)
            }
            assert!(run(v).is_err())
        }
        let mut v = trace();
        v["items"][0]["channels"] = json!(32);
        assert!(run(v).is_err());
    }
    #[test]
    fn download_limits_and_order() {
        audit(serde_json::from_str(include_str!("fixtures/download.json")).unwrap()).unwrap();
        for n in [0usize, 1, 50, 51, 300, 301] {
            let count = n.div_ceil(50) + 2;
            let run = |code, invoke| {
                let replies = (1..=count)
                    .map(|k| {
                        let key = if k == 1 || k == count {
                            "download_config"
                        } else {
                            "GH3X_RegsListWriteCmd"
                        };
                        (
                            key.into(),
                            if k == 2 {
                                vec![25, code, 25, invoke]
                            } else {
                                vec![25, 2, 25, k as u8]
                            },
                        )
                    })
                    .collect();
                audit(Trace::Download {
                    regs: vec![(1, 2); n],
                    replies,
                })
            };
            assert_eq!(run(2, 2).is_ok(), (1..=300).contains(&n));
            assert!(run(3, 2).is_err());
            assert!(run(2, 1).is_err());
        }
    }
}
