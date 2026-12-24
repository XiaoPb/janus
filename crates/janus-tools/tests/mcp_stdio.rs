use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const CURRENT: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";

fn modern(id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion":CURRENT,
        "io.modelcontextprotocol/clientCapabilities":{}
    });
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

fn policy(write: bool, legacy: bool) -> Value {
    json!({"schemaVersion":1,"enabled":true,"transport":"stdio","protocolVersion":CURRENT,
           "source":"demo","grantId":null,"allowDemoWrite":write,"allowLegacy2025":legacy,
           "maxRequestBytes":16384,"maxResponseBytes":65536,"maxWindowBins":600,"timeoutMs":2000})
}

fn drive(config: Option<Value>, requests: &[Value]) -> Vec<Value> {
    let lines = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    raw(config, lines.as_bytes())
}

fn raw(config: Option<Value>, bytes: &[u8]) -> Vec<Value> {
    let root = tempfile::tempdir().unwrap();
    let policy = root.path().join("explicit-demo-policy.json");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_janus-mcp"));
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(config) = config {
        std::fs::write(&policy, serde_json::to_vec(&config).unwrap()).unwrap();
        cmd.arg("--policy").arg(policy);
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        // A fatal frame can close the pipe while the last bytes are still being written.
        if let Err(error) = stdin.write_all(bytes) {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        }
    }
    read_child(child)
}

fn read_child(mut child: Child) -> Vec<Value> {
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let pipe = |mut stream: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            bytes
        })
    };
    let out = pipe(Box::new(stdout));
    let err = pipe(Box::new(stderr));
    let until = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("MCP child did not exit within its fixture deadline");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let stderr = err.join().unwrap();
    assert!(
        status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&stderr)
    );
    assert!(stderr.is_empty());
    let stdout = out.join().unwrap();
    std::str::from_utf8(&stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn current_discovery_and_default_denial_are_framed_json_rpc() {
    let replies = drive(
        None,
        &[
            modern(1, "server/discover", json!({})),
            modern(2, "tools/list", json!({})),
            modern(
                3,
                "tools/call",
                json!({"name":"demo_inspect","arguments":{}}),
            ),
        ],
    );
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["result"]["supportedVersions"], json!([CURRENT]));
    assert_eq!(replies[0]["result"]["resultType"], "complete");
    assert_eq!(replies[1]["result"]["tools"], json!([]));
    assert_eq!(replies[1]["result"]["ttlMs"], 0);
    assert_eq!(replies[1]["result"]["cacheScope"], "private");
    assert_eq!(replies[2]["error"]["code"], -32602);
}

#[test]
fn explicit_synthetic_write_uses_revision_and_does_not_replay_invalid_calls() {
    let inspect = |id| {
        modern(
            id,
            "tools/call",
            json!({"name":"demo_inspect","arguments":{}}),
        )
    };
    let set = |id, args: Value| {
        modern(
            id,
            "tools/call",
            json!({"name":"demo_set_reference","arguments":args}),
        )
    };
    let replies = drive(
        Some(policy(true, false)),
        &[
            inspect(1),
            set(2, json!({"expectedRevision":0,"reference":9000})),
            set(3, json!({"expectedRevision":0,"reference":73})),
            set(4, json!({"expectedRevision":0,"reference":80})),
            inspect(5),
        ],
    );
    assert_eq!(replies[0]["result"]["structuredContent"]["revision"], 0);
    assert_eq!(replies[1]["result"]["isError"], true);
    assert_eq!(replies[2]["result"]["structuredContent"]["reference"], 73);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(replies[4]["result"]["structuredContent"]["reference"], 73);
    assert_eq!(replies[4]["result"]["structuredContent"]["revision"], 1);
}

#[test]
fn current_wire_fields_version_and_notification_semantics_follow_the_spec() {
    let mut unsupported = modern(3, "tools/list", json!({}));
    unsupported["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = "2000-01-01".into();
    let mut missing = modern(4, "tools/list", json!({}));
    missing["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove("io.modelcontextprotocol/clientCapabilities");
    let mut silent_mutation = modern(
        5,
        "tools/call",
        json!({"name":"demo_set_reference","arguments":{"expectedRevision":0,"reference":17}}),
    );
    silent_mutation.as_object_mut().unwrap().remove("id");
    let replies = drive(
        Some(policy(true, false)),
        &[
            modern(1, "tools/list", json!({})),
            modern(2, "server/discover", json!({})),
            unsupported,
            missing,
            silent_mutation,
            modern(
                6,
                "tools/call",
                json!({"name":"demo_inspect","arguments":{}}),
            ),
        ],
    );
    assert_eq!(
        replies.len(),
        5,
        "notifications produce no response and no mutation"
    );
    assert_eq!(
        replies[0]["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "janus-mcp"
    );
    assert_eq!(replies[0]["result"]["tools"].as_array().unwrap().len(), 2);
    assert_eq!(replies[1]["result"]["capabilities"], json!({"tools":{}}));
    assert_eq!(replies[2]["error"]["code"], -32022);
    assert_eq!(
        replies[2]["error"]["data"],
        json!({"supported":[CURRENT],"requested":"2000-01-01"})
    );
    assert_eq!(replies[3]["error"]["code"], -32602);
    assert_eq!(replies[4]["result"]["structuredContent"]["revision"], 0);
}

#[test]
fn legacy_is_explicit_and_requires_completed_handshake() {
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":LEGACY,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
    }});
    let list = |id| json!({"jsonrpc":"2.0","id":id,"method":"tools/list"});
    assert_eq!(
        drive(Some(policy(true, false)), std::slice::from_ref(&init))[0]["error"]["code"],
        -32601
    );
    let replies = drive(
        Some(policy(false, true)),
        &[
            init,
            list(2),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            list(3),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"demo_set_reference",
            "arguments":{"expectedRevision":0,"reference":9}}}),
            modern(5, "server/discover", json!({})),
        ],
    );
    assert_eq!(replies[0]["result"]["protocolVersion"], LEGACY);
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 1);
    assert!(replies[2]["result"].get("resultType").is_none());
    assert_eq!(
        replies[3]["error"]["code"], -32602,
        "legacy cannot bypass the synthetic write flag"
    );
    assert_eq!(
        replies[4]["result"]["supportedVersions"],
        json!([CURRENT, LEGACY])
    );
}

#[test]
fn legacy_negotiation_counteroffers_only_implemented_revision_after_valid_proposal() {
    let init = |id, version| {
        json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{
            "protocolVersion":version,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
        }})
    };
    let list = |id| json!({"jsonrpc":"2.0","id":id,"method":"tools/list"});
    let replies = drive(
        Some(policy(false, true)),
        &[
            init(1, "latest"),
            init(2, "2025-02-29"),
            init(3, "2025-06-18"),
            list(4),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            list(5),
            init(6, "2025-11-25"),
        ],
    );
    assert_eq!(replies[0]["error"]["code"], -32602);
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["result"]["protocolVersion"], LEGACY);
    assert_eq!(
        replies[3]["error"]["code"], -32602,
        "counter-offer did not complete initialization"
    );
    assert_eq!(replies[4]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(
        replies[5]["error"]["code"], -32602,
        "duplicate initialize accepted"
    );
    let disabled = drive(Some(policy(false, false)), &[init(1, "2025-06-18")]);
    assert_eq!(disabled[0]["error"]["code"], -32601);
    // Even a syntactically valid modern proposal sent using legacy
    // initialize does not select the stateless protocol.
    let modern_proposal = drive(Some(policy(false, true)), &[init(1, CURRENT)]);
    assert_eq!(modern_proposal[0]["result"]["protocolVersion"], LEGACY);
}

#[test]
fn malformed_and_deep_lines_recover_and_unterminated_lines_never_execute() {
    let valid = modern(7, "server/discover", json!({})).to_string();
    let deep = "[".repeat(40) + "{}" + &"]".repeat(40);
    let data = format!("{{broken\n{deep}\n{valid}\r\n{valid}");
    let replies = raw(None, data.as_bytes());
    assert_eq!(
        replies
            .iter()
            .map(|r| r["error"]["code"].as_i64())
            .collect::<Vec<_>>(),
        [Some(-32700), Some(-32600), None, Some(-32700)]
    );
    assert_eq!(replies[2]["id"], 7);
}

#[test]
fn oversized_unterminated_input_closes_without_waiting_for_client_eof() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("policy.json");
    let mut config = policy(false, false);
    config["maxRequestBytes"] = 256.into();
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_janus-mcp"))
        .args(["--policy", path.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut hold_input_open = child.stdin.take().unwrap();
    hold_input_open.write_all(&[b'x'; 257]).unwrap();
    // No newline and no EOF while waiting for a protocol error and exit.
    let replies = read_child(child);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["error"]["code"], -32600);
}

#[test]
fn duplicate_nested_keys_never_change_fixture() {
    let clean = modern(
        1,
        "tools/call",
        json!({"name":"demo_set_reference",
        "arguments":{"expectedRevision":0,"reference":91}}),
    )
    .to_string();
    let duplicated_arg = clean.replace("\"reference\":91", "\"reference\":92,\"reference\":91");
    let duplicated_meta = clean.replace("\"io.modelcontextprotocol/clientCapabilities\":{}",
        "\"io.modelcontextprotocol/clientCapabilities\":false,\"io.modelcontextprotocol/clientCapabilities\":{}");
    assert_ne!(clean, duplicated_arg);
    assert_ne!(clean, duplicated_meta);
    let inspect = modern(
        2,
        "tools/call",
        json!({"name":"demo_inspect","arguments":{}}),
    );
    let input = format!("{duplicated_arg}\n{duplicated_meta}\n{inspect}\n");
    let replies = raw(Some(policy(true, false)), input.as_bytes());
    assert_eq!(replies[0]["error"]["code"], -32600);
    assert_eq!(replies[1]["error"]["code"], -32600);
    assert_eq!(replies[2]["result"]["structuredContent"]["revision"], 0);
}

#[test]
fn explicit_null_legacy_initialized_does_not_activate_the_adapter() {
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":LEGACY,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
    }});
    let replies = drive(
        Some(policy(true, true)),
        &[
            init,
            json!({"jsonrpc":"2.0","method":"notifications/initialized","params":null}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        ],
    );
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 2);
}

#[cfg(windows)]
#[test]
fn explicit_live_mode_has_only_static_tools_and_unpaired_denial() {
    let root = tempfile::tempdir().unwrap();
    let isolated = root.path().join("janus-mcp.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_janus-mcp"), &isolated).unwrap();
    let mut child = Command::new(isolated)
        .arg("--live-windows")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        modern(1, "tools/list", json!({})),
        modern(
            2,
            "tools/call",
            json!({"name":"chart_summary","arguments":{}}),
        ),
        modern(
            3,
            "tools/call",
            json!({"name":"chart_pause","arguments":{"expectedRevision":0}}),
        ),
        modern(
            4,
            "tools/call",
            json!({"name":"demo_inspect","arguments":{}}),
        ),
        modern(
            5,
            "tools/call",
            json!({"name":"chart_pause","arguments":{"expectedRevision":1,"target":"COM9"}}),
        ),
        modern(
            6,
            "tools/call",
            json!({"name":"chart_statistics","arguments":{}}),
        ),
        modern(
            7,
            "tools/call",
            json!({"name":"factory_offline_run","arguments":{}}),
        ),
        modern(
            8,
            "tools/call",
            json!({"name":"uart_capture_start","arguments":{}}),
        ),
        modern(
            9,
            "tools/call",
            json!({"name":"gh_rpc_request_link_status","arguments":{}}),
        ),
        modern(
            10,
            "tools/call",
            json!({"name":"uart_request_close","arguments":{}}),
        ),
        modern(
            11,
            "tools/call",
            json!({"name":"uart_rehearsal_start","arguments":{}}),
        ),
        modern(
            12,
            "tools/call",
            json!({"name":"uart_request_open","arguments":{}}),
        ),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let replies = read_child(child);
    assert_eq!(
        replies[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["chart_summary", "chart_pause"]
    );
    for id in [1, 2] {
        assert_eq!(replies[id]["result"]["isError"], true);
        assert_eq!(
            replies[id]["result"]["structuredContent"]["code"],
            "notPaired"
        );
        assert!(replies[id]["result"]["structuredContent"]["revision"].is_null());
    }
    for id in [3, 4, 5, 6, 7, 8, 9, 10, 11] {
        assert_eq!(replies[id]["error"]["code"], -32602);
    }
}
