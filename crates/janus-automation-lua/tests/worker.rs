#![cfg(feature = "worker")]
use janus_automation_lua::{Options, Preview, Report, run};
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
