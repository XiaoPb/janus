#![cfg(feature = "worker")]
use janus_automation_lua::{Device, Host, Options, Preview, Report, run};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
fn test(
    src: &str,
    opt: &Options,
    host: &mut Preview,
    cancel: &AtomicBool,
) -> Result<Report, String> {
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        src,
        opt,
        cancel,
        host,
    )
}
#[test]
fn binary_exchange() {
    let mut host = Preview {
        rx: b"VER:1\r\nOK\0".to_vec().into(),
        ..Default::default()
    };
    let report = test(
        r#"
assert(_VERSION=="Lua 5.4")
janus.send_text("AT+VER?", "\r\n")
local line=assert(janus.read_line(1000))
janus.result("version", line)
assert(janus.expect("text","OK",1000))
janus.result("tail",janus.to_hex(janus.read(1)))
janus.send_hex("00 ff 01")
assert(janus.checksum("CRC16/MODBUS","123456789")==0x4b37)
assert(janus.decode(janus.encode("中文","GBK"),"GBK")=="中文")
janus.finish(true,0)
janus.send("never")
"#,
        &Options {
            read: true,
            write: true,
            ..Default::default()
        },
        &mut host,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.results["version"], "VER:1\r\n");
    assert_eq!(report.results["tail"], "00");
    assert_eq!(host.tx, [b"AT+VER?\r\n".to_vec(), vec![0, 255, 1]]);
}
#[test]
fn rights_and_limits() {
    let mut host = Preview::default();
    let cancel = AtomicBool::new(false);
    for src in [
        r#"janus.send("a")"#,
        "janus.read(1)",
        "while true do end",
        "local s='a';for i=1,26 do s=s..s end",
        "return os.time()",
        "return io.open('test')",
        "require('debug')",
        "return string.dump(function()end)",
        "return load('return 1')",
        "return _G.io",
    ] {
        assert!(
            test(src, &Options::default(), &mut host, &cancel).is_err(),
            "{src}"
        );
    }
    assert!(host.tx.is_empty());
    assert!(
        test(
            "janus.send('a')",
            &Options {
                check_only: true,
                ..Default::default()
            },
            &mut host,
            &cancel
        )
        .is_ok()
    );
    assert!(host.tx.is_empty());
}
#[test]
fn cancel_and_deadline() {
    let mut host = Preview::default();
    for stop in [true, false] {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        if stop {
            let c = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                c.store(true, Ordering::Release);
            });
        }
        let start = Instant::now();
        let e = test(
            "janus.sleep(10000);janus.send('never')",
            &Options {
                timeout_ms: if stop { 5000 } else { 100 },
                write: true,
                ..Default::default()
            },
            &mut host,
            &cancel,
        )
        .unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(3));
        assert!(host.tx.is_empty());
        assert_eq!(e, if stop { "cancelled" } else { "timeout" });
    }
}

#[test]
fn deadline_takes_precedence_over_host_stop_during_blocking_io() {
    struct DeadlineHost<'a> {
        cancel: &'a AtomicBool,
        deadline: Option<Instant>,
        expire: bool,
        called: bool,
    }
    impl Host for DeadlineHost<'_> {
        fn set_deadline(&mut self, deadline: Instant) {
            self.deadline = Some(deadline);
        }
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("unexpected write");
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            self.called = true;
            if self.expire {
                // Match an external bridge that wakes the worker by setting its
                // cancellation signal once the absolute deadline has elapsed.
                let deadline = self.deadline.unwrap();
                while Instant::now() < deadline {
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
                self.cancel.store(true, Ordering::Release);
                Err("script timeout".into())
            } else {
                self.cancel.store(true, Ordering::Release);
                Err("cancelled".into())
            }
        }
    }

    for (expire, expected) in [(true, "timeout"), (false, "cancelled")] {
        let cancel = AtomicBool::new(false);
        let mut host = DeadlineHost {
            cancel: &cancel,
            deadline: None,
            expire,
            called: false,
        };
        let error = run(
            Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
            "janus.read(1)",
            &Options {
                read: true,
                timeout_ms: 1000,
                ..Options::default()
            },
            &cancel,
            &mut host,
        )
        .unwrap_err();
        assert!(host.called);
        assert_eq!(error, expected);
    }
}

#[test]
fn selected_command_parameters_and_negative_result() {
    let mut host = Preview::default();
    let options = Options {
        write: true,
        commands: [("selected".into(), vec![0, 0xff])].into(),
        params: [
            ("n".into(), serde_json::json!(42)),
            ("bytes".into(), serde_json::json!([0, 254])),
        ]
        .into(),
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let report = test(
        r#"
assert(janus.param("n")==42 and janus.param("absent")==nil)
assert(janus.param("bytes")==string.char(0,254))
janus.send_command("selected")
janus.finish(false,13)
janus.send("never")
"#,
        &options,
        &mut host,
        &cancel,
    )
    .unwrap();
    assert_eq!(report.results["ok"], false);
    assert_eq!(report.results["code"], 13);
    assert!(test("janus.send_command('other')", &options, &mut host, &cancel).is_err());
    assert_eq!(host.tx, [vec![0, 255]]);
}

#[test]
fn shipped_samples_execute_without_transmitting() {
    let options = Options {
        read: true,
        write: false,
        params: [("count".into(), serde_json::json!(4))].into(),
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    for (src, key, expected) in [
        (
            include_str!("../../janus-tools/assets/automation/preview-ping.lua"),
            "reply",
            serde_json::json!("PONG"),
        ),
        (
            include_str!("../../janus-tools/assets/automation/preview-parameters.lua"),
            "double_count",
            serde_json::json!(8),
        ),
        (
            include_str!("../../janus-tools/assets/automation/preview-binary.lua"),
            "crc",
            serde_json::json!(0x4B37),
        ),
    ] {
        let mut preview = Preview {
            rx: b"PING".to_vec().into(),
            tx: vec![],
        };
        let result = test(src, &options, &mut preview, &cancel).unwrap();
        assert_eq!(result.results[key], expected);
        assert!(preview.tx.is_empty());
    }
}

#[test]
fn default_handle_is_legacy_session_with_independent_text_encoding() {
    let mut host = Preview {
        rx: [0xd6, 0xd0, b'|', b'A', b'\n', 0xff, b'\n'].into(),
        ..Default::default()
    };
    test(
        r#"
local dev = janus.device.current()
assert(janus.api_version()=="1.3" and dev:get_encoding()=="UTF-8")
assert(dev:set_encoding("gbk") and dev:get_encoding()=="GBK")
assert(dev:send_text("中","\r\n"))
assert(dev:send_text("中",nil,"UTF-8"))
assert(dev:get_encoding()=="GBK")
assert(dev:read_text({delimiter="|"})=="中")
assert(janus.read_line()=="A\n")
local value, code=dev:read_text({encoding="UTF-8"})
assert(not value and code=="encoding_error")
local ok, err=dev:set_encoding("invalid")
assert(not ok and err=="encoding_error" and dev:get_encoding()=="GBK")
janus.send_text("中")
"#,
        &Options {
            read: true,
            write: true,
            ..Default::default()
        },
        &mut host,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        host.tx,
        [
            vec![0xd6, 0xd0, 13, 10],
            "中".as_bytes().to_vec(),
            vec![0xd6, 0xd0]
        ]
    );
}

#[derive(Default)]
struct Duo {
    primary: Preview,
    second: Preview,
    ops: Vec<(String, String, serde_json::Value)>,
}
impl Host for Duo {
    fn set_deadline(&mut self, _: Instant) {}
    fn send(&mut self, b: &[u8]) -> Result<u64, String> {
        self.primary.send(b)
    }
    fn read(&mut self, n: usize, ms: u64) -> Result<Vec<u8>, String> {
        self.primary.read(n, ms)
    }
    fn send_to(&mut self, id: &str, b: &[u8]) -> Result<u64, String> {
        assert_eq!(id, "2");
        self.second.send(b)
    }
    fn read_from(&mut self, id: &str, n: usize, ms: u64) -> Result<Vec<u8>, String> {
        assert_eq!(id, "2");
        self.second.read(n, ms)
    }
    fn device_status(&mut self, id: &str) -> Result<(), String> {
        if id == "3" {
            return Err("disconnected".into());
        };
        Ok(())
    }
    fn protocol(
        &mut self,
        id: &str,
        op: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        self.ops.push((id.into(), op.into(), args.clone()));
        match op {
            "bind" | "current" => Ok(json!({"handle":42,"protocol_id":"gh3220"})),
            "list" => Ok(json!([{"id":"gh3220"}])),
            "request" => {
                assert_eq!(args["handle"], 42);
                assert_eq!(args["command_id"], "gh3220.version");
                assert_eq!(args["args"]["kind"], 1);
                Ok(json!({"value_hex":"FF00","ok":true}))
            }
            "next_frame" => Ok(json!({"frame_id":42,"fields":[12,13]})),
            "close" => Ok(json!(true)),
            _ => Err("unsupported".into()),
        }
    }
    fn transport(
        &mut self,
        id: &str,
        op: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.ops.push((id.into(), op.into(), args));
        Ok(serde_json::json!({"topic":"lab","value_hex":"00FF","qos":1}))
    }
}
fn access() -> Options {
    let dev = |id: &str, name: &str, kind: &str, write| Device {
        id: id.into(),
        name: name.into(),
        transport: kind.into(),
        read: true,
        write,
    };
    Options {
        read: true,
        write: true,
        devices: vec![
            dev("current", "logger", "uart", true),
            dev("2", "logger", "tcp", true),
            dev("3", "stale", "ble", true),
            dev("4", "events", "mqtt", false),
        ],
        commands: [("selected".into(), b"cmd".to_vec())].into(),
        ..Default::default()
    }
}
fn multi(src: &str, options: &Options, host: &mut Duo) -> Result<Report, String> {
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        src,
        options,
        &AtomicBool::new(false),
        host,
    )
}
#[test]
fn isolated_handles_and_wait_any_keep_unmatched_data() {
    let mut host = Duo::default();
    host.primary.rx = b"old-ACK".to_vec().into();
    host.second.rx = b"header\0OKtail".to_vec().into();
    multi(
        r#"
local a=janus.device.current()
assert(a:info().id=="current" and janus.context().transport=="uart")
local _,e=janus.device.find("logger")
assert(e=="ambiguous")
local _,stale=janus.device.attach("stale")
assert(stale=="disconnected")
local b=assert(janus.device.attach(janus.device.list({type="tcp"})[1]))
assert(b:info().id=="2" and b:status()=="attached")
assert(b:set_encoding("GBK") and a:get_encoding()=="UTF-8")
local mark=assert(a:rx_cursor())
local _,cmd=b:send_command("selected")
assert(cmd=="permission_denied")
janus.send_command("selected")
assert(b:send_text("中"))
local hit=assert(janus.wait_any({
    {device=a,pattern="ACK",after=mark},
    {device=b,pattern="00 4F 4B",mode="hex"},
},500))
assert(hit.index==2 and hit.device==b and hit.bytes=="header\0OK")
assert(janus.read_available()=="old-ACK" and b:read(4)=="tail")
assert(b:close())
local _,closed=b:send("no")
assert(closed=="closed")
assert(janus.send("unchanged"))
"#,
        &access(),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.primary.tx, [b"cmd".to_vec(), b"unchanged".to_vec()]);
    assert_eq!(host.second.tx, [vec![0xd6, 0xd0]]);
}
#[test]
fn protocol_and_message_bridge_retain_opaque_identity_and_capabilities() {
    let mut host = Duo::default();
    multi(
        r#"
local d=assert(janus.device.attach("2"))
local p=assert(janus.protocol.bind(d,"gh3220",{mapping="x,y"}))
assert(janus.protocol.list()[1].id=="gh3220")
local r=assert(p:request("gh3220.version",{kind=1},{timeout_ms=100}))
assert(r.ok and r.value_hex=="FF00")
assert(p:next_frame().fields[2]==13)
assert(p:close())
local _,closed=p:request("never")
assert(closed=="closed")
local mqtt=assert(janus.device.attach("events"))
local ref=mqtt:info()
ref.write=true
local _,denied=mqtt:send("no")
assert(denied=="permission_denied")
local p2=assert(janus.protocol.current(mqtt))
local _,err=p2:send("never")
assert(err=="permission_denied")
local _,wrong=mqtt:next_notification()
assert(wrong=="unsupported")
local msg=assert(mqtt:next_message({timeout_ms=100}))
assert(msg.topic=="lab" and msg.qos==1 and msg.bytes==string.char(0,255))
"#,
        &access(),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.ops.len(), 7);
    assert_eq!(host.ops[0].0, "2");
    assert_eq!(host.ops[0].2["opts"]["mapping"], "x,y");
    assert_eq!(host.ops[1].0, "current");
    assert_eq!(host.ops[6].0, "4");
    assert!(host.primary.tx.is_empty() && host.second.tx.is_empty());
}
#[test]
fn duplicate_grants_and_cyclic_protocol_payloads_fail_before_dispatch() {
    let mut host = Duo::default();
    let mut options = access();
    options.devices[1].id = "current".into();
    assert!(multi("janus.send('never')", &options, &mut host).is_err());
    assert!(
        multi(
            "local t={};t.self=t;janus.protocol.list(t)",
            &access(),
            &mut host
        )
        .is_err()
    );
    assert!(host.primary.tx.is_empty() && host.ops.is_empty());
}

#[test]
fn preview_never_opens_an_ungranted_connection() {
    let mut host = Preview::default();
    test(
        r#"
local dev,code=janus.device.connect("ungranted",{timeout_ms=500})
assert(dev==nil and code=="permission_denied")
assert(janus.device.current():status()=="attached")
"#,
        &Options::default(),
        &mut host,
        &AtomicBool::new(false),
    )
    .unwrap();
}

#[derive(Default)]
struct Provision {
    allocated: Vec<String>,
    closed: Vec<String>,
    publishers: Vec<serde_json::Value>,
}
impl Host for Provision {
    fn set_deadline(&mut self, _: Instant) {}
    fn send(&mut self, _: &[u8]) -> Result<u64, String> {
        panic!("must not send on primary")
    }
    fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
        panic!("must not read from primary")
    }
    fn connect(&mut self, alias: &str, ms: u64) -> Result<Device, String> {
        assert!(ms <= 5000);
        assert!(["events", "collision", "recycled"].contains(&alias));
        let id = match alias {
            "collision" => "current".into(),
            "recycled" => "temp-1".into(),
            _ => format!("temp-{}", self.allocated.len() + 1),
        };
        self.allocated.push(id.clone());
        Ok(Device {
            id,
            name: "sensor".into(),
            transport: "mqtt".into(),
            read: false,
            write: true,
        })
    }
    fn close_device(&mut self, id: &str) -> Result<(), String> {
        assert_ne!(id, "current");
        self.closed.push(id.into());
        Ok(())
    }
    fn transport(
        &mut self,
        id: &str,
        op: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        assert_eq!(id, "temp-1");
        assert_eq!(op, "mqtt_publish");
        self.publishers.push(args);
        Ok(serde_json::json!(57))
    }
}
fn run_provisioned(src: &str, host: &mut Provision) -> Result<Report, String> {
    let options = Options {
        connect_aliases: vec!["events".into(), "collision".into(), "recycled".into()],
        ..Default::default()
    };
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        src,
        &options,
        &AtomicBool::new(false),
        host,
    )
}
#[test]
fn aliases_are_bounded_exact_and_closed_without_leaking_borrowed_handles() {
    let mut host = Provision::default();
    run_provisioned(
        r#"
local names=janus.device.aliases()
assert(#names==3)
names[1]="unknown"
local _,e=janus.device.connect("unknown")
assert(e=="permission_denied")
local _,bad=janus.device.connect("events",{host="example"})
assert(bad=="invalid_argument")
local d=assert(janus.device.connect("events",{timeout_ms=100}))
assert(d==janus.device.connect("events") and d==janus.device.attach("events"))
assert(d:publish_text("lab","中",{encoding="GBK",qos=2,retain=true})==57)
assert(d:publish("lab","\0\255")==57)
local _,bad_qos=d:publish("lab","x",{qos=3})
assert(bad_qos=="invalid_argument")
local _,bad_opt=d:publish("lab","x",{unknown=true})
assert(bad_opt=="unsupported")
assert(d:close())
local _,stale=d:send("never")
assert(stale=="closed")
local _,collision=janus.device.connect("collision")
assert(collision=="device_id_collision")
local _,recycled=janus.device.connect("recycled")
assert(recycled=="device_id_collision")
local again=assert(janus.device.connect("events"))
assert(again:info().id~=d:info().id and #janus.device.list()==2)
assert(janus.device.current():close())
"#,
        &mut host,
    )
    .unwrap();
    assert_eq!(host.allocated, ["temp-1", "current", "temp-1", "temp-4"]);
    assert_eq!(host.closed, ["temp-1", "temp-4", "temp-1"]);
    assert_eq!(
        host.publishers,
        [
            serde_json::json!({"body_hex":"D6D0","opts":{"qos":2,"retain":true,"topic":"lab"}}),
            serde_json::json!({"body_hex":"00FF","opts":{"qos":0,"retain":false,"topic":"lab"}})
        ]
    );
}
#[test]
fn errors_release_created_connections() {
    let mut host = Provision::default();
    let result = run_provisioned(
        "assert(janus.device.connect('events'));error('aborted')",
        &mut host,
    );
    assert!(result.unwrap_err().contains("aborted"));
    assert_eq!(host.closed, ["temp-1"]);
}

#[test]
fn canonical_encoding_names_are_reusable_by_all_codecs() {
    let mut host = Preview::default();
    test(
        r#"
local d = janus.device.current()
for _,name in ipairs({"UTF-8","GBK","GB18030","Big5","Shift-JIS"}) do
    assert(d:set_encoding(name))
    assert(d:get_encoding()==name,name)
    assert(d:send_text("中"),name)
    local b=janus.encode("中",d:get_encoding())
    assert(janus.decode(b,d:get_encoding())=="中",name)
end
"#,
        &Options {
            write: true,
            ..Default::default()
        },
        &mut host,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(host.tx.len(), 5);
}

#[test]
fn live_and_total_grant_limits_reject_before_dispatch() {
    let mut host = Provision::default();
    let mut opts = access();
    opts.connect_aliases = vec!["events".into()];
    for i in 5..=8 {
        opts.devices.push(Device {
            id: i.to_string(),
            ..opts.devices[1].clone()
        });
    }
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        "local _,e=janus.device.connect('events');assert(e=='device_limit')",
        &opts,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert!(host.allocated.is_empty());
    run_provisioned(
        r#"
for i=1,64 do assert(assert(janus.device.connect("events")):close()) end
local _,e=janus.device.connect("events")
assert(e=="device_limit")
"#,
        &mut host,
    )
    .unwrap();
    assert_eq!(host.allocated.len(), 64);
    assert_eq!(host.closed, host.allocated);
}

#[test]
fn typed_connections_cannot_open_an_alias_for_another_transport() {
    #[derive(Default)]
    struct TypedHost {
        attempts: Vec<String>,
        closed: Vec<String>,
    }
    impl Host for TypedHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("unexpected write");
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("unexpected read");
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            let (transport, name) = alias.split_once(':').unwrap();
            assert!(["aux", "readback", "wrong"].contains(&name));
            self.attempts.push(alias.into());
            Ok(Device {
                id: format!("dev{}", self.attempts.len()),
                name: alias.into(),
                transport: if name == "wrong" {
                    "ble".into()
                } else {
                    transport.into()
                },
                read: true,
                write: false,
            })
        }
        fn close_device(&mut self, id: &str) -> Result<(), String> {
            self.closed.push(id.into());
            Ok(())
        }
    }

    let options = Options {
        transport: "uart".into(),
        connect_aliases: [
            "uart:aux",
            "ble:aux",
            "tcp:aux",
            "mqtt:aux",
            "tcp:readback",
            "mqtt:wrong",
        ]
        .map(String::from)
        .to_vec(),
        ..Options::default()
    };
    let mut host = TypedHost::default();
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
assert(#janus.serial.list()==1)
local _,mismatch=janus.serial.open("tcp:aux")
assert(mismatch=="transport_mismatch")
local _,denied=janus.ble.connect("ble:unknown")
assert(denied=="permission_denied")
assert(janus.serial.open("uart:aux"):info().transport=="uart")
assert(#janus.serial.list()==2)
assert(janus.ble.connect("ble:aux"):info().transport=="ble")
assert(janus.tcp.connect("tcp:aux",{timeout_ms=500}):info().transport=="tcp")
local mqtt=assert(janus.mqtt.connect("mqtt:aux"))
assert(mqtt:info().transport=="mqtt" and mqtt==janus.device.connect("mqtt:aux"))
local _,wrong=janus.mqtt.connect("mqtt:wrong")
assert(wrong=="transport_mismatch")
local fallback=assert(janus.device.connect("tcp:readback"))
assert(fallback:info().transport=="tcp")
assert(#janus.device.list()==6)
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.attempts,
        [
            "uart:aux",
            "ble:aux",
            "tcp:aux",
            "mqtt:aux",
            "mqtt:wrong",
            "tcp:readback"
        ]
    );
    assert_eq!(
        host.closed,
        ["dev5", "dev6", "dev4", "dev3", "dev2", "dev1"]
    );
}

#[test]
fn serial_configuration_is_typed_and_restricted_to_writable_owned_uart() {
    #[derive(Default)]
    struct SerialHost {
        operations: Vec<serde_json::Value>,
    }
    impl Host for SerialHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("unexpected write")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("unexpected read")
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            let (kind, _) = alias.split_once(':').unwrap();
            Ok(Device {
                id: alias.into(),
                name: alias.into(),
                transport: kind.into(),
                read: true,
                write: alias != "uart:read_only",
            })
        }
        fn close_device(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn transport(
            &mut self,
            id: &str,
            op: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            assert_eq!(id, "uart:editable");
            self.operations.push(params.clone());
            Ok(match op {
                "serial_configure" if params["baud_rate"] == 12345 => {
                    let mut applied = params;
                    applied["flow_control"] = serde_json::Value::String("none".into());
                    applied
                }
                "serial_configure" => params,
                "serial_dtr" | "serial_rts" => serde_json::Value::Bool(true),
                "serial_line_status" => {
                    serde_json::json!({"cts":true,"dsr":false,"dcd":true,"ri":false})
                }
                _ => panic!("unexpected operation: {op}"),
            })
        }
    }
    let options = Options {
        transport: "uart".into(),
        write: true,
        connect_aliases: ["uart:editable", "uart:read_only", "tcp:other"]
            .map(String::from)
            .to_vec(),
        ..Options::default()
    };
    let mut host = SerialHost::default();
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
local settings={baud_rate=57600,data_bits=7,parity="even",stop_bits=2}
local readout, e=janus.device.current():configure_serial(settings)
assert(not readout and e=="permission_denied")
local ro=assert(janus.serial.open("uart:read_only"))
local _,denied=ro:configure_serial(settings)
assert(denied=="permission_denied")
local tcp=assert(janus.tcp.connect("tcp:other"))
local _,unsupported=tcp:configure_serial(settings)
assert(unsupported=="unsupported")
local serial=assert(janus.serial.open("uart:editable"))
local applied=assert(serial:configure_serial(settings))
assert(applied.baud_rate==57600 and applied.data_bits==7 and applied.parity=="even" and applied.stop_bits==2)
assert(applied.flow_control==nil)
for _, flow in ipairs({"none","xon_xoff","rts_cts"}) do
    settings.flow_control=flow
    local readout=assert(serial:configure_serial(settings))
    assert(readout.flow_control==flow)
end
settings.baud_rate=12345
settings.flow_control="rts_cts"
local _, mismatched=serial:configure_serial(settings)
assert(mismatched=="invalid_response")
settings.baud_rate=57600
settings.flow_control="hardware"
local _, flow_error=serial:configure_serial(settings)
assert(flow_error=="invalid_argument")
settings.flow_control=true
local _, flow_type_error=serial:configure_serial(settings)
assert(flow_type_error=="invalid_argument")
settings.flow_control=nil
settings.dtr=true
local _,extra=serial:configure_serial(settings)
assert(extra=="invalid_argument")
settings.dtr=nil
settings.parity="mark"
local _,bad=serial:configure_serial(settings)
assert(bad=="invalid_argument")
local _,borrowed=janus.device.current():serial_line_status()
assert(borrowed=="permission_denied")
local _,read_only=ro:set_dtr(true)
assert(read_only=="permission_denied")
local _,non_uart=tcp:set_rts(true)
assert(non_uart=="unsupported")
local _,wrong=serial:set_dtr(1)
assert(wrong=="invalid_argument")
assert(serial:set_dtr(true) and serial:set_rts(false))
local lines=assert(serial:serial_line_status())
assert(lines.cts and not lines.dsr and lines.dcd and not lines.ri)
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.operations,
        [
            serde_json::json!({"baud_rate":57600,"data_bits":7,"parity":"even","stop_bits":2}),
            serde_json::json!({"baud_rate":57600,"data_bits":7,"parity":"even","stop_bits":2,"flow_control":"none"}),
            serde_json::json!({"baud_rate":57600,"data_bits":7,"parity":"even","stop_bits":2,"flow_control":"xon_xoff"}),
            serde_json::json!({"baud_rate":57600,"data_bits":7,"parity":"even","stop_bits":2,"flow_control":"rts_cts"}),
            serde_json::json!({"baud_rate":12345,"data_bits":7,"parity":"even","stop_bits":2,"flow_control":"rts_cts"}),
            serde_json::json!({"level":true}),
            serde_json::json!({"level":false}),
            serde_json::json!({"level":false})
        ]
    );
}

#[test]
fn tcp_listener_grants_bound_accept_and_cleanup() {
    use janus_automation_lua::Listener;
    #[derive(Default)]
    struct Server {
        opened: Vec<String>,
        accepted: Vec<String>,
        teardown: Vec<String>,
        wrote: Vec<String>,
    }
    impl Host for Server {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("not a peer")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("not a peer")
        }
        fn send_to(&mut self, id: &str, b: &[u8]) -> Result<u64, String> {
            assert_eq!(b, b"hello");
            self.wrote.push(id.into());
            Ok(7)
        }
        fn listen(&mut self, alias: &str, timeout_ms: u64) -> Result<Listener, String> {
            assert!(["listen:alpha", "listen:beta"].contains(&alias));
            assert!((1..=5000).contains(&timeout_ms));
            self.opened.push(alias.into());
            Ok(Listener {
                id: format!("L{}", self.opened.len()),
                local_addr: "127.0.0.1:6500".into(),
            })
        }
        fn accept(&mut self, id: &str, timeout_ms: u64) -> Result<Device, String> {
            assert!(["L1", "L2"].contains(&id));
            if timeout_ms == 10 {
                return Err("timeout".into());
            }
            self.accepted.push(id.into());
            Ok(Device {
                id: format!("P{}", self.accepted.len()),
                name: "remote peer".into(),
                transport: "tcp".into(),
                read: true,
                write: true,
            })
        }
        fn close_listener(&mut self, id: &str) -> Result<(), String> {
            self.teardown.push(id.into());
            if id == "L2" {
                Err("cleanup failure".into())
            } else {
                Ok(())
            }
        }
        fn close_device(&mut self, id: &str) -> Result<(), String> {
            self.teardown.push(id.into());
            Ok(())
        }
    }

    let options = Options {
        listen_aliases: ["listen:alpha", "listen:beta"].map(String::from).to_vec(),
        ..Options::default()
    };
    let mut server = Server::default();
    let e = run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
local aliases=janus.tcp.listen_aliases()
assert(#aliases==2 and aliases[1]=="listen:alpha")
aliases[1]="listen:ungranted"
assert(janus.tcp.listen_aliases()[1]=="listen:alpha")
local _, no_client=janus.device.connect("listen:alpha")
assert(no_client=="permission_denied")
local _, no=janus.tcp.listen("listen:ungranted")
assert(no=="permission_denied")
local _, bad=janus.tcp.listen("listen:alpha",{port=5})
assert(bad=="invalid_argument")
local a=assert(janus.tcp.listen("listen:alpha"))
assert(a==janus.tcp.listen("listen:alpha"))
assert(a:local_addr()=="127.0.0.1:6500")
local _, expired=a:accept({timeout_ms=10})
assert(expired=="timeout")
local peer=assert(a:accept())
assert(peer:info().id=="P1" and peer:send("hello")==7)
assert(a:close())
local _, closed=peer:send("hello")
assert(closed=="closed" and #janus.device.list()==1)
local _, bad_accept=a:accept()
assert(bad_accept=="closed")
local b=assert(janus.tcp.listen("listen:beta"))
local p=assert(b:accept({timeout_ms=2000}))
assert(p:info().id=="P2")
error("prior failure")
"#,
        &options,
        &AtomicBool::new(false),
        &mut server,
    )
    .unwrap_err();
    assert!(
        e.contains("prior failure") && !e.contains("cleanup failure"),
        "{e}"
    );
    assert_eq!(server.opened, ["listen:alpha", "listen:beta"]);
    assert_eq!(server.accepted, ["L1", "L2"]);
    assert_eq!(server.wrote, ["P1"]);
    assert_eq!(server.teardown, ["L1", "P2", "L2"]);
}

#[test]
fn ble_discovery_and_write_use_typed_transport_and_exact_paths() {
    const SERVICE: &str = "0000180f00001000800000805f9b34fb";
    const CHARACTERISTIC: &str = "00002a19-0000-1000-8000-00805f9b34fb";
    #[derive(Default)]
    struct BleHost {
        ops: Vec<String>,
    }
    impl Host for BleHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("must not fall back to raw send")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("must not fall back to raw read")
        }
        fn transport(
            &mut self,
            id: &str,
            op: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            assert_eq!(id, "ble");
            self.ops.push(op.into());
            match op {
                "ble_services" => {
                    assert_eq!(params, serde_json::json!({}));
                    Ok(
                        serde_json::json!([{"service_uuid":SERVICE,"characteristics":[{"characteristic_uuid":CHARACTERISTIC,"write":true}]}]),
                    )
                }
                "ble_write" => {
                    assert_eq!(params["path"]["service_uuid"], SERVICE);
                    assert_eq!(params["path"]["characteristic_uuid"], CHARACTERISTIC);
                    assert_eq!(params["body_hex"], "0081FF");
                    assert!(matches!(
                        params["mode"].as_str(),
                        Some("auto" | "with_response")
                    ));
                    Ok(serde_json::json!(71))
                }
                _ => panic!("unexpected operation"),
            }
        }
    }
    let device = |id: &str, transport: &str, read, write| Device {
        id: id.into(),
        name: id.into(),
        transport: transport.into(),
        read,
        write,
    };
    let options = Options {
        write: true,
        devices: vec![
            device("primary", "tcp", false, true),
            device("ble", "ble", true, true),
            device("denied", "ble", false, false),
        ],
        ..Options::default()
    };
    let mut host = BleHost::default();
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
local ble=assert(janus.device.attach("ble"))
local description=assert(ble:services())[1]
local selected={service_uuid=description.service_uuid,characteristic_uuid=description.characteristics[1].characteristic_uuid}
assert(ble:write_char(selected,"\000\129\255",{mode="auto"})==71)
assert(ble:write_char(selected,"\000\129\255",{mode="with_response"})==71)
local _,bad=ble:write_char(selected,"x",{mode="unknown"})
assert(bad=="unsupported")
local _,bad_path=ble:write_char({service_uuid="garbage",characteristic_uuid=selected.characteristic_uuid},"x")
assert(bad_path=="invalid_argument")
local _,denied=janus.device.attach("denied"):services()
assert(denied=="permission_denied")
local _,unsupported=janus.device.current():write_char(selected,"x")
assert(unsupported=="unsupported")
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    ).unwrap();
    assert_eq!(host.ops, ["ble_services", "ble_write", "ble_write"]);
}

#[test]
fn mqtt_subscription_control_is_run_owned_exact_and_clears_lua_rx() {
    #[derive(Default)]
    struct SubscriptionHost {
        calls: Vec<String>,
        state: u8,
    }
    impl Host for SubscriptionHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("unexpected raw write")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("borrowed device may not receive this script")
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            assert_eq!(alias, "mqtt:fixture");
            Ok(Device {
                id: "new-mqtt".into(),
                name: "fixture".into(),
                transport: "mqtt".into(),
                read: true,
                write: false,
            })
        }
        fn close_device(&mut self, id: &str) -> Result<(), String> {
            assert_eq!(id, "new-mqtt");
            Ok(())
        }
        fn read_from(&mut self, id: &str, _: usize, _: u64) -> Result<Vec<u8>, String> {
            assert_eq!(id, "new-mqtt");
            match self.state {
                0 => {
                    self.state = 1;
                    Ok(b"old".to_vec())
                }
                1 | 2 => Ok(vec![]),
                3 => {
                    self.state = 4;
                    Ok(b"fresh".to_vec())
                }
                _ => Ok(vec![]),
            }
        }
        fn transport(
            &mut self,
            id: &str,
            op: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            assert_eq!(id, "new-mqtt");
            assert_eq!(params["topic"], "fixture/rx");
            self.calls.push(op.into());
            match op {
                "mqtt_unsubscribe" => {
                    assert_eq!(
                        params,
                        serde_json::json!({"topic":"fixture/rx","timeout_ms":250})
                    );
                    self.state = 2;
                    Ok(serde_json::json!(true))
                }
                "mqtt_subscribe" => {
                    assert_eq!(
                        params,
                        serde_json::json!({"topic":"fixture/rx","timeout_ms":1000,"qos":1})
                    );
                    self.state = 3;
                    Ok(serde_json::json!(0))
                }
                _ => panic!("unexpected transport command"),
            }
        }
    }

    let options = Options {
        read: true,
        devices: vec![Device {
            id: "borrowed-mqtt".into(),
            name: "borrowed".into(),
            transport: "mqtt".into(),
            read: true,
            write: false,
        }],
        connect_aliases: vec!["mqtt:fixture".into()],
        ..Options::default()
    };
    let mut host = SubscriptionHost::default();
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
local _,blocked=janus.device.current():unsubscribe("fixture/rx")
assert(blocked=="permission_denied")
local peer=assert(janus.device.connect("mqtt:fixture"))
assert(peer:read(1)=="o") -- leaves "ld" inside the Lua buffer
local _,bad=peer:unsubscribe("fixture/rx",{qos=1})
assert(bad=="invalid_argument")
assert(peer:unsubscribe("fixture/rx",{timeout_ms=250}))
assert(peer:read_available()=="")
assert(peer:subscribe("fixture/rx",{qos=1})==0)
assert(peer:read(5)=="fresh")
assert(peer:close())
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.calls, ["mqtt_unsubscribe", "mqtt_subscribe"]);
}

#[test]
fn active_ble_read_requires_owned_rx_and_preserves_binary_bytes() {
    const SERVICE: &str = "0000180f00001000800000805f9b34fb";
    const RX: &str = "00002a19-0000-1000-8000-00805f9b34fb";
    const OTHER: &str = "00002a1a00001000800000805f9b34fb";
    #[derive(Default)]
    struct BleReadHost {
        authorized: usize,
        denied_routes: usize,
        notify_ops: Vec<String>,
        closed: Vec<String>,
    }
    impl Host for BleReadHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("active read must never send")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("active read must never consume passive RX")
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            assert!(["ble:owned", "ble:no_read", "ble:unsupported"].contains(&alias));
            Ok(Device {
                id: alias.into(),
                name: alias.into(),
                transport: "ble".into(),
                read: alias != "ble:no_read",
                write: false,
            })
        }
        fn close_device(&mut self, id: &str) -> Result<(), String> {
            self.closed.push(id.into());
            Ok(())
        }
        fn transport(
            &mut self,
            id: &str,
            op: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            use serde_json::json;
            if op.starts_with("ble_notify_") {
                assert_eq!(id, "ble:owned");
                assert_eq!(params["path"]["service_uuid"], SERVICE);
                if params["path"]["characteristic_uuid"] != RX {
                    return Err("permission_denied".into());
                }
                self.notify_ops.push(op.into());
                return Ok(match op {
                    "ble_notify_start" | "ble_notify_stop" => json!(true),
                    "ble_notify_next" if params["opts"]["timeout_ms"] == 100 => json!(null),
                    "ble_notify_next" => json!({"value_hex":"00FF00"}),
                    _ => panic!("unexpected notify operation"),
                });
            }
            assert_eq!(op, "ble_read");
            assert_eq!(params["path"]["service_uuid"], SERVICE);
            if id == "ble:unsupported" {
                return Err("unsupported".into());
            }
            assert_eq!(id, "ble:owned");
            match params["path"]["characteristic_uuid"].as_str().unwrap() {
                OTHER => {
                    self.denied_routes += 1;
                    return Err("permission_denied".into());
                }
                RX => {}
                _ => panic!("wrong route reached host"),
            }
            self.authorized += 1;
            match params["opts"]["timeout_ms"].as_u64().unwrap() {
                1000 => Ok(json!({"value_hex":"00FFFEC381"})),
                100 => Ok(json!({"value_hex":""})),
                50 => Ok(json!({"value_hex":"0X"})),
                _ => panic!("invalid timeout or options reached host"),
            }
        }
    }
    let options = Options {
        transport: "ble".into(),
        read: true,
        connect_aliases: ["ble:owned", "ble:no_read", "ble:unsupported"]
            .map(String::from)
            .to_vec(),
        ..Options::default()
    };
    let mut host = BleReadHost::default();
    run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
local path = {
    service_uuid="0000180f00001000800000805f9b34fb",
    characteristic_uuid="00002a19-0000-1000-8000-00805f9b34fb"
}
local value, why=janus.device.current():read_char(path)
assert(not value and why=="permission_denied")
local no_read=assert(janus.ble.connect("ble:no_read"))
local _, denied=no_read:read_char(path)
assert(denied=="permission_denied")
local ble=assert(janus.ble.connect("ble:owned"))
assert(ble:set_encoding("GBK"))
assert(ble:read_char(path)==string.char(0,255,254,195,129))
assert(ble:read_char(path,{timeout_ms=100})=="")
local _, malformed=ble:read_char(path,{timeout_ms=50})
assert(malformed=="invalid_response")
for _,invalid in ipairs({{timeout_ms=0},{timeout_ms=1.5},{timeout_ms="100"},{timeout_ms=600001},{retry=true}}) do
    local _,bad=ble:read_char(path,invalid)
    assert(bad=="invalid_argument")
end
local _, wrong_path=ble:read_char({service_uuid=path.service_uuid,characteristic_uuid="invalid-uuid"})
assert(wrong_path=="invalid_argument")
local _, missing_path=ble:read_char()
assert(missing_path=="invalid_argument")
local _, denied_route=ble:read_char({
    service_uuid=path.service_uuid,characteristic_uuid="00002a1a00001000800000805f9b34fb"
})
assert(denied_route=="permission_denied")
local unsupported=assert(janus.ble.connect("ble:unsupported"))
local _, platform=unsupported:read_char(path)
assert(platform=="unsupported")
local _, denied=janus.device.current():subscribe_notifications(path)
assert(denied=="permission_denied")
local _, denied=no_read:subscribe_notifications(path)
assert(denied=="permission_denied")
local _, denied=ble:subscribe_notifications({
    service_uuid=path.service_uuid, characteristic_uuid="00002a1a00001000800000805f9b34fb"
})
assert(denied=="permission_denied")
local _, invalid=ble:subscribe_notifications(path,{timeout_ms=15001})
assert(invalid=="invalid_argument")
assert(ble:subscribe_notifications(path))
assert(ble:next_secondary_notification(path)==string.char(0,255,0))
local idle, why=ble:next_secondary_notification(path,{timeout_ms=100})
assert(idle==nil and why==nil)
assert(ble:unsubscribe_notifications(path))
assert(ble:close())
local _,closed=ble:read_char(path)
assert(closed=="closed")
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.authorized, 3);
    assert_eq!(
        host.notify_ops,
        [
            "ble_notify_start",
            "ble_notify_next",
            "ble_notify_next",
            "ble_notify_stop"
        ]
    );
    assert_eq!(host.denied_routes, 1);
    assert_eq!(host.closed, ["ble:owned", "ble:unsupported", "ble:no_read"]);
}

// Typed profiles are independent of legacy raw RX/TX permission.
#[test]
fn typed_profiles_modbus_udp_and_strict_replies() {
    use janus_automation_lua::TypedPurpose;
    use serde_json::{Value, json};
    #[derive(Default)]
    struct TypedHost {
        calls: usize,
        udp_reads: usize,
        closed: Vec<String>,
    }
    impl Host for TypedHost {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("raw send forbidden")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("raw read forbidden")
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            let transport = alias.split(':').next().unwrap();
            Ok(Device {
                id: alias.into(),
                name: alias.into(),
                transport: transport.into(),
                read: false,
                write: false,
            })
        }
        fn close_device(&mut self, id: &str) -> Result<(), String> {
            self.closed.push(id.into());
            Ok(())
        }
        fn transport(&mut self, id: &str, op: &str, params: Value) -> Result<Value, String> {
            self.calls += 1;
            match op {
                "modbus_read" => {
                    assert!(id.starts_with("modbus_tcp:"));
                    match params["address"].as_u64().unwrap() {
                        0 => {
                            assert_eq!(
                                params,
                                json!({"unit":255,"function":3,"address":0,"quantity":2,"timeout_ms":1000})
                            );
                            Ok(json!({"kind":"registers","values":[0,65535]}))
                        }
                        1 => Ok(json!({"kind":"registers","values":[65536]})),
                        2 => Ok(json!({"kind":"exception","code":2})),
                        _ => panic!("invalid modbus request reached host"),
                    }
                }
                "udp_send" => {
                    assert_eq!(id, "udp:fixed");
                    let hex = params["value_hex"].as_str().unwrap();
                    Ok(json!(hex.len() / 2))
                }
                "udp_read" => {
                    self.udp_reads += 1;
                    match self.udp_reads {
                        1 => Ok(json!({"source":"127.0.0.1:12","value_hex":""})),
                        2 => Ok(json!({"source":"[::1]:13","value_hex":"00FF"})),
                        3 => Ok(Value::Null),
                        4 => Err("udp_receive_overflow".into()),
                        5 => Ok(json!({"source":"example.com:3","value_hex":"FF"})),
                        6 => Ok(json!({"source":"127.0.0.1:23","value_hex":"AA".repeat(65507)})),
                        _ => panic!("unexpected read"),
                    }
                }
                _ => panic!("unknown op {op}"),
            }
        }
    }
    let options = Options {
        read: true,
        write: true,
        connect_aliases: vec![
            "modbus_tcp:test".into(),
            "udp:fixed".into(),
            "udp:rx".into(),
            "modbus_rtu:test".into(),
        ],
        typed_aliases: [
            ("modbus_tcp:test".into(), TypedPurpose::ModbusTcpRead),
            ("modbus_rtu:test".into(), TypedPurpose::ModbusRtuRead),
            ("udp:fixed".into(), TypedPurpose::UdpFixedPeer),
            ("udp:rx".into(), TypedPurpose::UdpReceiveOnly),
        ]
        .into(),
        ..Options::default()
    };
    let mut host = TypedHost::default();
    let report = run(
        Path::new(env!("CARGO_BIN_EXE_janus-automation-lua")),
        r#"
assert(janus.api_version()=="1.3")
local current=janus.device.current()
assert(not current:modbus_read(1,3,0,1))
local m=assert(janus.modbus.connect("modbus_tcp:test"))
assert(not m:send("raw") and not m:read(1))
assert(not m:modbus_read(1,5,0,1))
assert(not m:modbus_read(1,3,65535,2))
assert(not m:modbus_read(1,1,0,2001))
assert(not m:modbus_read(1,3,0,126))
local reply=assert(m:modbus_read(255,3,0,2))
assert(reply.kind=="registers" and reply.values[1]==0 and reply.values[2]==65535)
local invalid,why=m:modbus_read(1,3,1,1)
assert(not invalid and why=="invalid_response")
local ex=assert(m:modbus_read(1,3,2,1))
assert(ex.kind=="exception" and ex.code==2)
local rtu=assert(janus.modbus.connect("modbus_rtu:test"))
assert(not rtu:modbus_read(255,3,0,1))
local rx=assert(janus.udp.open("udp:rx"))
assert(not rx:udp_send("x"))
local udp=assert(janus.udp.open("udp:fixed"))
assert(not udp:send("raw") and not udp:read(1))
assert(udp:udp_send("")==0)
assert(udp:udp_send("00 ff","hex")==2)
local large="x"
for i=1,16 do large=large..large end
assert(#large==65536)
assert(udp:udp_send(large:sub(1,65507))==65507)
assert(not udp:udp_send(large:sub(1,65508)))
local p=assert(rx:udp_read()); assert(p.source=="127.0.0.1:12" and #p.bytes==0)
p=assert(udp:udp_read()); assert(p.source=="[::1]:13" and janus.to_hex(p.bytes)=="00FF")
local n,e=udp:udp_read(); assert(not n and e=="timeout")
n,e=udp:udp_read(); assert(not n and e=="udp_receive_overflow")
n,e=udp:udp_read(); assert(not n and e=="invalid_response")
p=assert(udp:udp_read()); assert(#p.bytes==65507)
janus.result("ok",true)
"#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(report.results["ok"], true);
    assert_eq!(host.calls, 12);
    assert_eq!(host.closed.len(), 4);
}
#[test]
fn modbus_write_and_simulator_require_independent_run_grants() {
    use janus_automation_lua::TypedPurpose;
    use serde_json::{Value, json};
    #[derive(Default)]
    struct H {
        ops: Vec<String>,
    }
    impl Host for H {
        fn set_deadline(&mut self, _: Instant) {}
        fn send(&mut self, _: &[u8]) -> Result<u64, String> {
            panic!("raw send denied")
        }
        fn read(&mut self, _: usize, _: u64) -> Result<Vec<u8>, String> {
            panic!("raw read denied")
        }
        fn connect(&mut self, alias: &str, _: u64) -> Result<Device, String> {
            Ok(Device {
                id: alias.into(),
                name: alias.into(),
                transport: alias.split(':').next().unwrap().into(),
                read: false,
                write: false,
            })
        }
        fn close_device(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn transport(&mut self, id: &str, op: &str, p: Value) -> Result<Value, String> {
            self.ops.push(op.into());
            match op {
                "modbus_prepare_write" => {
                    assert_eq!(id, "modbus_tcp_write:x");
                    assert_eq!(
                        p,
                        json!({"unit":1,"function":16,"address":4,"values":[0,65535],"timeout_ms":1000})
                    );
                    Ok(json!(42))
                }
                "modbus_write_status" => {
                    assert_eq!(p, json!({"ticket":42}));
                    Ok(json!({"phase":"pending"}))
                }
                "modbus_cancel_write" => Ok(json!(true)),
                "simulator_start" => {
                    assert_eq!(id, "modbus_simulator");
                    assert_eq!(p, json!({"unit":1,"size":256}));
                    Ok(json!("127.0.0.1:12345"))
                }
                "simulator_set_local" => {
                    assert_eq!(p, json!({"table":"coils","address":0,"value":true}));
                    Ok(json!(true))
                }
                "simulator_page" => match (p["table"].as_str(), p["address"].as_u64()) {
                    (Some("coils"), Some(0)) => Ok(json!([true])),
                    (Some("coils"), Some(1)) => Ok(json!([1])),
                    (Some("holding_registers"), Some(0)) => Ok(json!([65535])),
                    (Some("holding_registers"), Some(1)) => Ok(json!([false])),
                    _ => panic!("invalid page reached host"),
                },
                "simulator_stop" => Ok(json!(true)),
                _ => panic!("unexpected {op}"),
            }
        }
    }
    let worker = Path::new(env!("CARGO_BIN_EXE_janus-automation-lua"));
    let mut host = H::default();
    let options = Options {
        read: true,
        write: true,
        connect_aliases: vec!["modbus_tcp:r".into()],
        typed_aliases: [("modbus_tcp:r".into(), TypedPurpose::ModbusTcpRead)].into(),
        ..Options::default()
    };
    run(
        worker,
        r#"
        local d=assert(janus.modbus.connect("modbus_tcp:r"))
        assert(not d:modbus_prepare_write(1,6,0,{123}))
        assert(not janus.modbus.connect("modbus_tcp_write:x"))
        assert(not janus.modbus.simulator.start())
    "#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert!(host.ops.is_empty());
    let options = Options {
        connect_aliases: vec!["modbus_tcp_write:x".into()],
        typed_aliases: [("modbus_tcp_write:x".into(), TypedPurpose::ModbusTcpWrite)].into(),
        modbus_simulator: true,
        ..Options::default()
    };
    run(
        worker,
        r#"
        local d=assert(janus.modbus.connect("modbus_tcp_write:x"))
        assert(not d:send("raw") and not d:read(1))
        assert(not d:modbus_prepare_write(1,15,65535,{true,false}))
        assert(not d:modbus_prepare_write(1,6,0,{65536}))
        assert(not d:modbus_prepare_write(1,3,0,{1}))
        local t=assert(d:modbus_prepare_write(1,16,4,{0,65535}))
        assert(t==42 and d:modbus_write_status(t).phase=="pending")
        assert(d.modbus_confirm_write==nil)
        assert(d:modbus_cancel_write(t))
        local s=janus.modbus.simulator
        assert(not s.start(0,256) and not s.start(1,4097))
        assert(s.start()=="127.0.0.1:12345")
        assert(s.set_local("coils",0,true))
        assert(s.page("coils",0,1)[1]==true)
        assert(s.page("holding_registers",0,1)[1]==65535)
        local bad,why=s.page("coils",1,1)
        assert(not bad and why=="invalid_response")
        bad,why=s.page("holding_registers",1,1)
        assert(not bad and why=="invalid_response")
        bad,why=s.page("coils",4096,1)
        assert(not bad and why=="invalid_argument")
        bad,why=s.page("holding_registers",4095,2)
        assert(not bad and why=="invalid_argument")
        bad,why=s.page("coils",0,257)
        assert(not bad and why=="invalid_argument")
        bad,why=s.set_local("coils",4096,true)
        assert(not bad and why=="invalid_argument")
        assert(s.stop())
    "#,
        &options,
        &AtomicBool::new(false),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.ops,
        [
            "modbus_prepare_write",
            "modbus_write_status",
            "modbus_cancel_write",
            "simulator_start",
            "simulator_set_local",
            "simulator_page",
            "simulator_page",
            "simulator_page",
            "simulator_page",
            "simulator_stop"
        ]
    );
}
