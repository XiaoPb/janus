//! MCP stdio: default-off synthetic fixture, or an explicit Windows paired adapter for one locally granted scope; no arbitrary device commands, endpoints, or automation plans.

use serde::{Deserialize, Deserializer, de};
use serde_json::{Map, Value, json};
use std::{
    env,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

#[cfg(windows)]
#[path = "janus-mcp/windows_live.rs"]
mod windows_live;
#[cfg(windows)]
#[path = "janus-mcp/windows_prompt.rs"]
mod windows_prompt;

const CURRENT: &str = "2026-07-28";
const LEGACY: &str = janus_tools::mcp_local_rpc::VERSION;
const PROTOCOL: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const INFO: &str = "io.modelcontextprotocol/serverInfo";
const MAX_POLICY: u64 = 4096;
const MAX_DEPTH: usize = 32;
const MAX_REFERENCE: u16 = 4095;
const CALLS_PER_SECOND: u16 = 128;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    schema_version: u16,
    enabled: bool,
    transport: String,
    protocol_version: String,
    source: String,
    grant_id: Option<String>,
    #[serde(default)]
    allow_demo_write: bool,
    #[serde(default)]
    allow_legacy2025: bool,
    max_request_bytes: usize,
    max_response_bytes: usize,
    max_window_bins: usize,
    timeout_ms: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            schema_version: 1,
            enabled: false,
            transport: "stdio".into(),
            protocol_version: CURRENT.into(),
            source: "demo".into(),
            grant_id: None,
            allow_demo_write: false,
            allow_legacy2025: false,
            max_request_bytes: 16_384,
            max_response_bytes: 65_536,
            max_window_bins: 600,
            timeout_ms: 2_000,
        }
    }
}

impl Policy {
    fn load(path: &Path) -> Result<Self, ()> {
        let meta = std::fs::symlink_metadata(path).map_err(|_| ())?;
        if !meta.is_file() || meta.len() > MAX_POLICY {
            return Err(());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|_| ())?
            .take(MAX_POLICY + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if bytes.len() as u64 > MAX_POLICY {
            return Err(());
        }
        let policy: Self = serde_json::from_slice(&bytes).map_err(|_| ())?;
        if policy.schema_version != 1
            || policy.transport != "stdio"
            || policy.protocol_version != CURRENT
            || policy.source != "demo"
            || policy.grant_id.is_some()
            || !(256..=16_384).contains(&policy.max_request_bytes)
            || !(2048..=65_536).contains(&policy.max_response_bytes)
            || !(1..=600).contains(&policy.max_window_bins)
            || !(1..=2000).contains(&policy.timeout_ms)
        {
            return Err(());
        }
        Ok(policy)
    }
    fn legacy(&self) -> bool {
        self.enabled && self.allow_legacy2025
    }
    fn may_write(&self) -> bool {
        self.enabled && self.allow_demo_write
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Era {
    Modern,
    Legacy,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Handshake {
    #[default]
    Idle,
    AwaitingInitialized,
    Ready,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    jsonrpc: String,
    #[serde(default, deserialize_with = "present")]
    id: Option<Value>,
    method: String,
    #[serde(default, deserialize_with = "present")]
    params: Option<Value>,
}
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    strict(d).map(Some)
}
/// Do not let serde_json::Value collapse duplicate nested keys before
/// protocol metadata and typed arguments are checked.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        strict(d).map(Self)
    }
}
fn strict<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    struct ValueVisitor;
    impl<'de> de::Visitor<'de> for ValueVisitor {
        type Value = Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON value without duplicate object members")
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_seq<T: de::SeqAccess<'de>>(self, mut seq: T) -> Result<Value, T::Error> {
            let mut items = Vec::new();
            while let Some(Strict(v)) = seq.next_element()? {
                items.push(v);
            }
            Ok(Value::Array(items))
        }
        fn visit_map<T: de::MapAccess<'de>>(self, mut input: T) -> Result<Value, T::Error> {
            let mut items = Map::new();
            while let Some((key, Strict(v))) = input.next_entry()? {
                if items.insert(key, v).is_some() {
                    return Err(de::Error::custom("duplicate JSON member"));
                }
            }
            Ok(Value::Object(items))
        }
    }
    d.deserialize_any(ValueVisitor)
}
fn id_ok(id: &Value) -> bool {
    id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 128)
}
fn server_info() -> Value {
    json!({"name":"janus-mcp","version":env!("CARGO_PKG_VERSION")})
}
fn ok(id: Value, mut result: Value, era: Era) -> Value {
    if era == Era::Modern {
        result["resultType"] = "complete".into();
        result["_meta"] = json!({INFO:server_info()});
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: Value, code: i64, message: &'static str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn unsupported(id: Value, requested: &str, supported: &[&str]) -> Value {
    let mut out = error(id, -32022, "Unsupported protocol version");
    out["error"]["data"] = json!({"supported":supported,"requested":requested});
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tool {
    Inspect,
    SetReference,
}
impl Tool {
    const ALL: [Self; 2] = [Self::Inspect, Self::SetReference];
    fn name(self) -> &'static str {
        match self {
            Self::Inspect => "demo_inspect",
            Self::SetReference => "demo_set_reference",
        }
    }
    fn visible(self, policy: &Policy) -> bool {
        policy.enabled && (self == Self::Inspect || policy.may_write())
    }
    fn schema(self) -> Value {
        let (description, properties, required) = match self {
            Self::Inspect => (
                "Read the Janus synthetic fixture summary, never a physical device.",
                json!({}),
                json!([]),
            ),
            Self::SetReference => (
                "Set the synthetic reference value only if the fixture revision matches. No device I/O.",
                json!({"reference":{"type":"integer","minimum":0,"maximum":MAX_REFERENCE},
                       "expectedRevision":{"type":"integer","minimum":0,"maximum":u32::MAX}}),
                json!(["reference", "expectedRevision"]),
            ),
        };
        json!({"name":self.name(),"description":description,
               "inputSchema":{"type":"object","additionalProperties":false,"properties":properties,
                              "required":required},
               "annotations":{"readOnlyHint":self == Self::Inspect,"destructiveHint":self == Self::SetReference,
                              "idempotentHint":true,"openWorldHint":false}})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SetReference {
    reference: u16,
    expected_revision: u32,
}
enum Action {
    Inspect,
    SetReference(SetReference),
}
#[derive(Default)]
struct Fixture {
    reference: u16,
    revision: u32,
}
struct Execution {
    response: Value,
    update: Option<Fixture>,
}
fn tool_error(code: &'static str, message: &'static str) -> Execution {
    Execution {
        response: json!({"isError":true,"content":[{"type":"text","text":message}],
                                 "structuredContent":{"code":code}}),
        update: None,
    }
}

impl Fixture {
    fn execute(&self, action: Action, policy: &Policy) -> Execution {
        match action {
            Action::Inspect => Execution {
                response: self.result(policy),
                update: None,
            },
            Action::SetReference(input) => {
                if !policy.may_write() {
                    return tool_error("notAuthorized", "Synthetic writes are disabled.");
                }
                if input.reference > MAX_REFERENCE {
                    return tool_error("invalidArguments", "Reference is out of range.");
                }
                if input.expected_revision != self.revision {
                    return tool_error(
                        "staleRevision",
                        "Read the fixture revision before setting the reference.",
                    );
                }
                let Some(revision) = self.revision.checked_add(1) else {
                    return tool_error("revisionExhausted", "Restart the synthetic fixture.");
                };
                let next = Fixture {
                    reference: input.reference,
                    revision,
                };
                Execution {
                    response: next.result(policy),
                    update: Some(next),
                }
            }
        }
    }
    fn result(&self, policy: &Policy) -> Value {
        let samples: Vec<_> = [1, 4, 2, 7, 3, 6]
            .into_iter()
            .take(policy.max_window_bins)
            .collect();
        let summary = json!({"synthetic":true,"reference":self.reference,"revision":self.revision,"samples":samples});
        json!({"isError":false,"structuredContent":summary,
              "content":[{"type":"text","text":summary.to_string()}]})
    }
}

#[derive(Default)]
struct State {
    #[cfg(windows)]
    live: Option<windows_live::Live>,
    handshake: Handshake,
    fixture: Fixture,
    rate_start: Option<Instant>,
    count: u16,
}
impl State {
    fn allows_legacy(&self, policy: &Policy) -> bool {
        #[cfg(windows)]
        if self.live.is_some() {
            return true;
        }
        policy.legacy()
    }

    fn versions(&self, policy: &Policy) -> &'static [&'static str] {
        if self.allows_legacy(policy) {
            &[CURRENT, LEGACY]
        } else {
            &[CURRENT]
        }
    }

    fn allow_call(&mut self, now: Instant) -> bool {
        if self
            .rate_start
            .is_none_or(|start| now.duration_since(start) >= Duration::from_secs(1))
        {
            self.rate_start = Some(now);
            self.count = 0;
        }
        if self.count >= CALLS_PER_SECOND {
            return false;
        }
        self.count += 1;
        true
    }

    fn dispatch(&mut self, req: Envelope, policy: &Policy) -> Option<(Value, Option<Fixture>)> {
        let start = Instant::now();
        let id = match req.id {
            Some(id) if !id_ok(&id) => {
                return Some((error(Value::Null, -32600, "Invalid request"), None));
            }
            Some(id) => id,
            None => {
                #[cfg(windows)]
                if let Some(live) = self.live.as_ref()
                    && req.jsonrpc == "2.0"
                    && req.method == "notifications/cancelled"
                    && let Some(params) = req.params.as_ref().and_then(Value::as_object)
                    && params
                        .keys()
                        .all(|k| matches!(k.as_str(), "requestId" | "reason" | "_meta"))
                    && params.get("reason").is_none_or(Value::is_string)
                    && let Some(id) = params.get("requestId").filter(|id| id_ok(id))
                {
                    // Never log or display the optional untrusted reason.
                    live.cancel(id);
                    return None;
                }
                if req.jsonrpc == "2.0"
                    && req.method == "notifications/initialized"
                    && self.allows_legacy(policy)
                    && self.handshake == Handshake::AwaitingInitialized
                    && req
                        .params
                        .as_ref()
                        .is_none_or(|params| params.as_object().is_some_and(Map::is_empty))
                {
                    self.handshake = Handshake::Ready;
                }
                return None;
            }
        };
        let reply = |out| Some((out, None));
        if req.jsonrpc != "2.0" || req.method.is_empty() {
            return reply(error(id, -32600, "Invalid request"));
        }
        let mut params = match req.params {
            Some(Value::Object(params)) => params,
            None => Map::new(),
            _ => return reply(error(id, -32602, "Invalid params")),
        };
        let meta = params.remove("_meta");
        if req.method == "initialize" {
            if !self.allows_legacy(policy) {
                return reply(error(id, -32601, "Method not found"));
            }
            let Some(version) = params.get("protocolVersion").and_then(Value::as_str) else {
                return reply(error(id, -32602, "Invalid params"));
            };
            // Legacy initialize may counter-offer only the legacy revision we
            // implement. It never selects the stateless modern revision or
            // changes the independent local policy/grant.
            if !janus_tools::mcp_local_rpc::valid_version_proposal(version)
                || !params.get("capabilities").is_some_and(Value::is_object)
                || !params
                    .get("clientInfo")
                    .and_then(|info| info.get("name"))
                    .is_some_and(Value::is_string)
                || !params
                    .get("clientInfo")
                    .and_then(|info| info.get("version"))
                    .is_some_and(Value::is_string)
                || self.handshake != Handshake::Idle
            {
                return reply(error(
                    id,
                    -32602,
                    "Unsupported or invalid legacy initialization",
                ));
            }
            self.handshake = Handshake::AwaitingInitialized;
            return reply(ok(
                id,
                json!({"protocolVersion":LEGACY,"serverInfo":server_info(),
                                      "capabilities":{"tools":{}}}),
                Era::Legacy,
            ));
        }
        let era = if let Some(meta) = meta {
            let Some(version) = meta.get(PROTOCOL).and_then(Value::as_str) else {
                // Older clients can include context-only legacy metadata after initialize.
                if self.handshake == Handshake::Ready
                    && self.allows_legacy(policy)
                    && meta.is_object()
                {
                    return self.dispatch_legacy(id, &req.method, &params, policy, start);
                }
                return reply(error(id, -32602, "Missing protocol version"));
            };
            if version.len() > 32 {
                return reply(error(id, -32602, "Invalid protocol version"));
            }
            if version != CURRENT {
                return reply(unsupported(id, version, self.versions(policy)));
            }
            if !meta.get(CAPABILITIES).is_some_and(Value::is_object) {
                return reply(error(id, -32602, "Missing client capabilities"));
            }
            Era::Modern
        } else if self.handshake == Handshake::Ready && self.allows_legacy(policy) {
            Era::Legacy
        } else {
            return reply(error(id, -32602, "Missing protocol version"));
        };
        self.method(id, &req.method, &params, policy, start, era)
    }

    fn dispatch_legacy(
        &mut self,
        id: Value,
        method: &str,
        params: &Map<String, Value>,
        policy: &Policy,
        start: Instant,
    ) -> Option<(Value, Option<Fixture>)> {
        self.method(id, method, params, policy, start, Era::Legacy)
    }

    fn method(
        &mut self,
        id: Value,
        method: &str,
        params: &Map<String, Value>,
        policy: &Policy,
        start: Instant,
        era: Era,
    ) -> Option<(Value, Option<Fixture>)> {
        let reply = |out| Some((out, None));
        match method {
            "server/discover" if era == Era::Modern && params.is_empty() => reply(ok(
                id,
                json!({
                    "supportedVersions":self.versions(policy),"capabilities":{"tools":{}},"ttlMs":0,"cacheScope":"private"
                }),
                era,
            )),
            "server/discover" if era == Era::Modern => reply(error(id, -32602, "Invalid params")),
            "ping" if era == Era::Legacy && params.is_empty() => reply(ok(id, json!({}), era)),
            "tools/list" if params.is_empty() => {
                let synthetic = || {
                    Value::Array(
                        Tool::ALL
                            .into_iter()
                            .filter(|tool| tool.visible(policy))
                            .map(Tool::schema)
                            .collect(),
                    )
                };
                #[cfg(windows)]
                let tools = self
                    .live
                    .as_ref()
                    .map_or_else(synthetic, |live| windows_live::tools(live.scope()));
                #[cfg(not(windows))]
                let tools = synthetic();
                let mut result = json!({"tools":tools});
                if era == Era::Modern {
                    result["ttlMs"] = 0.into();
                    result["cacheScope"] = "private".into();
                }
                reply(ok(id, result, era))
            }
            "tools/list" => reply(error(id, -32602, "Invalid params")),
            "tools/call" => {
                if params
                    .keys()
                    .any(|k| !matches!(k.as_str(), "name" | "arguments"))
                {
                    return reply(error(id, -32602, "Invalid params"));
                }
                #[cfg(windows)]
                if let Some(live) = self.live.as_ref() {
                    let scope = live.scope();
                    let empty = Map::new();
                    let arguments = match params.get("arguments") {
                        Some(Value::Object(args)) => args,
                        None => &empty,
                        _ => return reply(error(id, -32602, "Invalid arguments object")),
                    };
                    let Some(request) = params
                        .get("name")
                        .and_then(Value::as_str)
                        .and_then(|name| windows_live::request(name, arguments, scope))
                    else {
                        return reply(error(id, -32602, "Unknown tool or invalid arguments"));
                    };
                    if !self.allow_call(start) {
                        return reply(ok(
                            id,
                            tool_error("rateLimited", "Too many local Janus requests.").response,
                            era,
                        ));
                    }
                    return match self
                        .live
                        .as_ref()
                        .unwrap()
                        .enqueue(request, id.clone(), era)
                    {
                        Ok(()) => None,
                        Err(unavailable) => reply(ok(id, unavailable.response(), era)),
                    };
                }
                let Some(tool) = params.get("name").and_then(Value::as_str).and_then(|name| {
                    Tool::ALL
                        .into_iter()
                        .find(|tool| tool.name() == name && tool.visible(policy))
                }) else {
                    return reply(error(id, -32602, "Unknown tool"));
                };
                if !self.allow_call(start) {
                    return reply(ok(
                        id,
                        tool_error("rateLimited", "Too many fixture calls.").response,
                        era,
                    ));
                }
                let empty = Map::new();
                let args = match params.get("arguments") {
                    Some(Value::Object(args)) => args,
                    None => &empty,
                    _ => return reply(error(id, -32602, "Invalid arguments object")),
                };
                let action = match tool {
                    Tool::Inspect if args.is_empty() => Some(Action::Inspect),
                    Tool::SetReference => serde_json::from_value(Value::Object(args.clone()))
                        .ok()
                        .map(Action::SetReference),
                    _ => None,
                };
                let execution = match action {
                    Some(action) => self.fixture.execute(action, policy),
                    None => tool_error(
                        "invalidArguments",
                        "Tool arguments do not match its schema.",
                    ),
                };
                if start.elapsed() >= Duration::from_millis(policy.timeout_ms) {
                    return reply(ok(
                        id,
                        tool_error("timeout", "Fixture request timed out.").response,
                        era,
                    ));
                }
                Some((ok(id, execution.response, era), execution.update))
            }
            _ => reply(error(id, -32601, "Method not found")),
        }
    }
}

enum Frame {
    Eof,
    Complete,
    Unterminated,
    TooLarge,
}
fn read_frame(reader: &mut impl BufRead, buffer: &mut Vec<u8>, max: usize) -> io::Result<Frame> {
    buffer.clear();
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok(if buffer.is_empty() {
                Frame::Eof
            } else {
                Frame::Unterminated
            });
        }
        let delimiter = bytes.iter().position(|&b| b == b'\n');
        let count = delimiter.unwrap_or(bytes.len());
        if buffer.len() + count > max {
            // Close rather than buffer/discard an unbounded, perhaps unterminated line.
            return Ok(Frame::TooLarge);
        }
        buffer.extend_from_slice(&bytes[..count]);
        reader.consume(count + usize::from(delimiter.is_some()));
        if delimiter.is_some() {
            return Ok(Frame::Complete);
        }
    }
}
fn bounded_depth(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return false;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

fn run(
    mut reader: impl BufRead,
    mut writer: impl Write,
    policy: &Policy,
    mut state: State,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    loop {
        let (reply, close) = match read_frame(&mut reader, &mut bytes, policy.max_request_bytes)? {
            Frame::Eof => return Ok(()),
            Frame::TooLarge => (
                Some((
                    error(Value::Null, -32600, "Request exceeds frame limit"),
                    None,
                )),
                true,
            ),
            Frame::Unterminated => (
                Some((error(Value::Null, -32700, "Unterminated request"), None)),
                true,
            ),
            Frame::Complete if !bounded_depth(&bytes) => (
                Some((
                    error(Value::Null, -32600, "Request exceeds nesting limit"),
                    None,
                )),
                false,
            ),
            Frame::Complete => {
                let result = match serde_json::from_slice::<Envelope>(&bytes) {
                    Ok(req) => state.dispatch(req, policy),
                    Err(err) => {
                        let (code, message) = if err.is_data() {
                            (-32600, "Invalid request")
                        } else {
                            (-32700, "Invalid JSON")
                        };
                        Some((error(Value::Null, code, message), None))
                    }
                };
                (result, false)
            }
        };
        if let Some((response, update)) = reply {
            let mut encoded = serde_json::to_vec(&response)?;
            if encoded.len() >= policy.max_response_bytes {
                encoded = serde_json::to_vec(&error(
                    response["id"].clone(),
                    -32603,
                    "Response exceeds configured budget",
                ))?;
            } else if let Some(next) = update {
                state.fixture = next;
            }
            encoded.push(b'\n');
            writer.write_all(&encoded)?;
            writer.flush()?;
        }
        if close {
            return Ok(());
        }
    }
}

#[cfg(windows)]
fn live_stdio(prompt: windows_live::Prompt) -> io::Result<()> {
    use std::sync::{Arc, Mutex};
    // Serialize complete JSON lines; never hold the lock while awaiting consent.
    struct Output(Arc<Mutex<io::Stdout>>);
    impl Write for Output {
        fn write(&mut self, line: &[u8]) -> io::Result<usize> {
            self.write_all(line)?;
            Ok(line.len())
        }
        fn write_all(&mut self, line: &[u8]) -> io::Result<()> {
            let mut stream = self
                .0
                .lock()
                .map_err(|_| io::Error::other("MCP output unavailable"))?;
            stream.write_all(line)?;
            stream.flush()
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let output = Arc::new(Mutex::new(io::stdout()));
    let mut worker = Output(output.clone());
    let live = windows_live::Live::start(prompt, move |response| {
        let mut bytes = serde_json::to_vec(&response)?;
        if bytes.len() >= Policy::default().max_response_bytes {
            return Err(io::Error::other("MCP response too large"));
        }
        bytes.push(b'\n');
        worker.write_all(&bytes)
    });
    run(
        io::stdin().lock(),
        Output(output),
        &Policy::default(),
        State {
            live: Some(live),
            ..State::default()
        },
    )
}

#[cfg(all(windows, test))]
#[allow(dead_code)] // Called only by the separate harness=false fixture entry.
pub(crate) fn owned_fixture_stdio() -> ExitCode {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle},
    };

    // The renamed test fixture receives an owned read-only anonymous pipe in
    // its otherwise unused stderr slot. It must never write to that slot.
    // SAFETY: GetStdHandle reads the live process startup handle table.
    let Ok(input) = (unsafe { GetStdHandle(STD_ERROR_HANDLE) }) else {
        return ExitCode::FAILURE;
    };
    if input.is_invalid() || input == INVALID_HANDLE_VALUE {
        return ExitCode::FAILURE;
    }
    // SAFETY: this is the dedicated fixture process. Clear its standard
    // handle table entry before letting File close the unique read endpoint,
    // so a later unrelated diagnostic cannot target a recycled handle value.
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, INVALID_HANDLE_VALUE) }.is_err() {
        return ExitCode::FAILURE;
    }
    let input = unsafe { File::from_raw_handle(input.0) };
    match live_stdio(windows_live::Prompt::Owned(Some(input))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
fn status(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Janus MCP stream closed with an I/O error.");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let policy = match (args.next(), args.next(), args.next()) {
        (None, None, None) => Ok(Policy::default()),
        (Some(flag), Some(path), None) if flag == "--policy" => Policy::load(Path::new(&path)),
        #[cfg(windows)]
        (Some(flag), None, None) if flag == "--live-windows" => {
            return status(live_stdio(windows_live::Prompt::Native));
        }
        _ => Err(()),
    };
    let Ok(policy) = policy else {
        eprintln!("Janus MCP policy is invalid or unavailable.");
        return ExitCode::FAILURE;
    };
    status(run(
        io::stdin().lock(),
        io::stdout().lock(),
        &policy,
        State::default(),
    ))
}
