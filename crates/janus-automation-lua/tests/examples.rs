#![cfg(feature = "worker")]

use janus_automation_lua::{Device, Host, Listener, Options, Preview, Report, run};
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool, time::Instant};

const ENCODING: &str = include_str!("../../janus-tools/assets/automation/preview-encoding.lua");
const WAIT: &str = include_str!("../../janus-tools/assets/automation/device-wait-any.lua");
const PROTOCOL: &str =
    include_str!("../../janus-tools/assets/automation/device-protocol-frame.lua");
const LISTENER: &str = include_str!("../../janus-tools/assets/automation/device-tcp-accept.lua");

fn run_example(source: &str, options: &Options, host: &mut dyn Host) -> Report {
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        source,
        options,
        &AtomicBool::new(false),
        host,
    )
    .unwrap()
}

#[test]
fn every_new_source_passes_real_worker_preview_without_device_io() {
    let mut preview = Preview::default();
    let options = Options {
        read: true,
        write: true,
        // Live examples must also be inert if an armed script is opened in Preview.
        params: [("run_live".into(), json!(true))].into(),
        ..Options::default()
    };
    let encoding = run_example(ENCODING, &options, &mut preview);
    assert_eq!(encoding.results["utf8_hex"], "E4B880");
    assert_eq!(encoding.results["gbk_hex"], "D2BB");
    for src in [WAIT, PROTOCOL, LISTENER] {
        let result = run_example(src, &options, &mut preview);
        assert_eq!(result.results["code"], "not_armed");
    }
    assert!(preview.tx.is_empty());
}

#[derive(Default)]
struct Lab {
    reads: usize,
    protocol: Vec<String>,
    listener: Vec<String>,
}
impl Host for Lab {
    fn set_deadline(&mut self, _: Instant) {}

    fn send(&mut self, _: &[u8]) -> Result<u64, String> {
        panic!("shipped device examples must never transmit")
    }

    fn send_to(&mut self, _: &str, _: &[u8]) -> Result<u64, String> {
        panic!("shipped device examples must never transmit")
    }

    fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
        self.reads += 1;
        Ok(vec![])
    }

    fn read_from(&mut self, id: &str, _: usize, _: u64) -> Result<Vec<u8>, String> {
        assert_eq!(id, "backup");
        self.reads += 1;
        Ok(b"READY".to_vec())
    }

    fn protocol(&mut self, id: &str, op: &str, params: Value) -> Result<Value, String> {
        assert_eq!(id, "current");
        self.protocol.push(op.into());
        match op {
            "bind" => {
                assert_eq!(params["protocol_id"], "line-delimited");
                assert_eq!(params["opts"], json!({"pattern":",","mapping":"1:x,2:y"}));
                Ok(json!({"handle":1,"protocol_id":"line-delimited"}))
            }
            "next_frame" => {
                assert_eq!(params["handle"], 1);
                Ok(json!({"fields":[["x",12],["y",34]]}))
            }
            "close" => Ok(json!(true)),
            _ => panic!("unexpected operation: {op}"),
        }
    }

    fn listen(&mut self, ref_alias: &str, _: u64) -> Result<Listener, String> {
        assert_eq!(ref_alias, "listen:approved");
        self.listener.push("listen".into());
        Ok(Listener {
            id: "listener".into(),
            local_addr: "127.0.0.1:5010".into(),
        })
    }

    fn accept(&mut self, id: &str, _: u64) -> Result<Device, String> {
        assert_eq!(id, "listener");
        self.listener.push("accept".into());
        Ok(Device {
            id: "peer".into(),
            name: "peer".into(),
            transport: "tcp".into(),
            read: true,
            write: false,
        })
    }

    fn close_listener(&mut self, id: &str) -> Result<(), String> {
        assert_eq!(id, "listener");
        self.listener.push("close".into());
        Ok(())
    }
}

fn device(id: &str, name: &str) -> Device {
    Device {
        id: id.into(),
        name: name.into(),
        transport: "tcp".into(),
        read: true,
        write: false,
    }
}

#[test]
fn device_sources_require_opt_in_and_then_use_only_expected_host_calls() {
    let mut options = Options {
        transport: "tcp".into(),
        read: true,
        devices: vec![device("current", "source A"), device("backup", "source B")],
        listen_aliases: vec!["listen:approved".into()],
        params: [
            ("first".into(), json!("source A")),
            ("second".into(), json!("source B")),
            ("marker".into(), json!("READY")),
            ("device".into(), json!("source A")),
            ("listener".into(), json!("listen:approved")),
        ]
        .into(),
        ..Options::default()
    };
    let mut host = Lab::default();
    for src in [WAIT, PROTOCOL, LISTENER] {
        let default = run_example(src, &options, &mut host);
        assert_eq!(default.results["code"], "not_armed");
    }
    assert_eq!(host.reads, 0);
    assert!(host.protocol.is_empty() && host.listener.is_empty());

    options.params.insert("run_live".into(), json!(true));
    let hit = run_example(WAIT, &options, &mut host);
    assert_eq!(hit.results["matched_device_index"], 2);
    assert_eq!(hit.results["received_bytes"], 5);
    let frame = run_example(PROTOCOL, &options, &mut host);
    assert_eq!(frame.results["x"], 12);
    assert_eq!(frame.results["y"], 34);
    let accepted = run_example(LISTENER, &options, &mut host);
    assert_eq!(accepted.results["accepted_transport"], "tcp");
    assert_eq!(host.protocol, ["bind", "next_frame", "close"]);
    assert_eq!(host.listener, ["listen", "accept", "close"]);
}
