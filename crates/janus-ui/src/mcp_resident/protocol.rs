//! Typed protocol operations on MCP-owned streams and exact MQTT topics. The protocol workspace
//! and any decoder selected there retain ownership of their own bindings.
use super::*;
use janus_services::{
    AppService, Gh3220Command, GhRpcCommand, MessageProtocol, ProtocolConfig, ProtocolRecord,
    StreamBinding, TypedPhase,
    line_rules::{LineField, LineKind, LineRule, LineSource, PayloadSelector, TextPayloadBase},
};

const METHODS: &[&str] = &[
    "protocol_catalog",
    "protocol_bind",
    "protocol_unbind",
    "protocol_status",
    "protocol_read",
    "protocol_commands",
    "protocol_query",
    "protocol_poll",
];
const MAX_READ: usize = 8;

pub(super) struct Access {
    binding: StreamBinding,
    query: Option<u64>,
    rebind: bool,
}
impl Access {
    pub(super) fn invalidate(&mut self, data: bool) {
        self.query = None;
        self.rebind |= data;
    }
}

pub(super) fn handles(method: &str) -> bool {
    METHODS.contains(&method)
}

pub(super) fn allows(global: Permissions, mask: u32, method: &str) -> bool {
    let scope = Direct::route_permissions(mask, global);
    if !handles(method)
        || !global.connections
        || !scope.receive
        || mask & Direct::Protocol.bit() == 0
    {
        return false;
    }
    if matches!(
        method,
        "protocol_query" | "protocol_poll" | "protocol_commands"
    ) {
        return scope.send && mask & Direct::ProtocolQuery.bit() != 0;
    }
    true
}

pub(super) fn tools(global: Permissions, mask: u32) -> Vec<Value> {
    let device = json!({"type":"integer","minimum":1});
    let generation = json!({"type":"integer","minimum":0});
    let mut list = Vec::new();
    for (name, description, requirements, options) in [
        (
            "protocol_catalog",
            "List available resident stream and MQTT message decoders.",
            vec![],
            json!({}),
        ),
        (
            "protocol_bind",
            "Bind a decoder to a stream or its exact MQTT subscription opened by this MCP client.",
            vec!["device", "protocol"],
            json!({
                "protocol":{"type":"string"},"topic":{"type":"string","description":"Required for MQTT, exact authorized RX topic"},"rule":{"type":"object","additionalProperties":false,"properties":{
                    "pointer":{"type":"string"},"channel":{"type":"string"},"delimiter":{"type":"string"},"pattern":{"type":"string"},"layout":{"type":"string"},"sync":{"type":"string"},
                    "fields":{"type":"array","maxItems":32,"items":{"type":"object","additionalProperties":false,"required":["index","name"],"properties":{
                        "index":{"type":"integer","minimum":0,"maximum":255},"name":{"type":"string"},"text":{"type":"boolean"}
                    }}}
                }}
            }),
        ),
        (
            "protocol_unbind",
            "Detach only this client's exact current decoder.",
            vec!["device", "generation"],
            json!({}),
        ),
        (
            "protocol_status",
            "Inspect decoder generation and bounded history counters.",
            vec!["device"],
            json!({}),
        ),
        (
            "protocol_read",
            "Read new decoded records after a caller-owned cursor.",
            vec!["device", "generation"],
            json!({
                "after":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":MAX_READ}
            }),
        ),
        (
            "protocol_commands",
            "List only the read-only commands available to this client on this protocol.",
            vec!["device", "generation"],
            json!({}),
        ),
        (
            "protocol_query",
            "Send a typed read-only command. A request ID is not a device reply.",
            vec!["device", "generation", "command"],
            json!({
                "command":{"type":"string"},"kind":{"type":"integer","minimum":0,"maximum":255},
                "address":{"type":"integer","minimum":0,"maximum":65535},"count":{"type":"integer","minimum":1,"maximum":16}
            }),
        ),
        (
            "protocol_poll",
            "Read the result of the caller's own typed query.",
            vec!["device", "generation", "request"],
            json!({
                "request":{"type":"integer","minimum":1}
            }),
        ),
    ] {
        if !allows(global, mask, name) {
            continue;
        }
        let mut options = options;
        if requirements.contains(&"device") {
            options["device"] = device.clone();
        }
        if requirements.contains(&"generation") {
            options["generation"] = generation.clone();
        }
        list.push(json!({"name":name,"description":description,"inputSchema":{
            "type":"object","additionalProperties":false,"required":requirements,"properties":options
        }}));
    }
    list
}

// Registering a decoder in the workspace does not add an MCP binding contract.
// Both discovery and admission use the same explicit v1 set.
fn rule_required(id: &str) -> Option<bool> {
    match id {
        "plain-text" | "gh-uprotocol" | "gh-rpc" | "wave-text" | "justfloat" => Some(false),
        "json-lines" | "line-regex" | "line-delimited" | "wave-regex" | "wave-binary" => Some(true),
        _ => None,
    }
}

pub(super) fn catalog(app: &AppService) -> Value {
    let protocols = app
        .protocol_catalog()
        .iter()
        .filter(|d| d.version == 1)
        .filter_map(|d| {
            let required = rule_required(d.id)?;
            Some(json!({
                "id": d.id, "version": d.version, "name": d.name,
                "mqtt_topic": MessageProtocol::supports(d.id),
                "rule_required": required
            }))
        })
        .collect::<Vec<_>>();
    output(json!({"protocols": protocols, "transports":["uart","tcp","ble","mqtt"]}))
}

type Args = serde_json::Map<String, Value>;

fn only(args: &Args, keys: &[&str]) -> bool {
    args.keys().all(|k| keys.contains(&k.as_str()))
}

fn config(args: &Args) -> Option<ProtocolConfig> {
    let id = direct_string(args, "protocol", None, 32)?;
    let required = rule_required(id)?;
    let rule = match args.get("rule") {
        None if required => return None,
        None => None,
        Some(data) => {
            let obj = data.as_object()?;
            Some(match id {
                "json-lines" if only(obj, &["pointer", "channel"]) => LineRule::TextPayload {
                    selector: PayloadSelector::Whole,
                    base: TextPayloadBase::Json {
                        pointer: direct_string(obj, "pointer", None, 256)?.to_owned(),
                        channel: direct_string(obj, "channel", None, 64)?.to_owned(),
                    },
                },
                "wave-regex" if only(obj, &["pattern"]) => LineRule::WaveRegex {
                    pattern: direct_string(obj, "pattern", None, 2048)?.to_owned(),
                },
                "wave-binary" if only(obj, &["layout", "sync"]) => LineRule::WaveBinary {
                    layout: direct_string(obj, "layout", None, 1024)?.to_owned(),
                    sync: direct_string(obj, "sync", None, 256)?.to_owned(),
                },
                "line-delimited" if only(obj, &["delimiter", "fields"]) => LineRule::Delimited {
                    delimiter: direct_string(obj, "delimiter", None, 16)?.to_owned(),
                    fields: fields(obj, false)?,
                },
                "line-regex" if only(obj, &["pattern", "fields"]) => LineRule::Regex {
                    pattern: direct_string(obj, "pattern", None, 2048)?.to_owned(),
                    fields: fields(obj, true)?,
                },
                _ => return None,
            })
        }
    };
    Some(ProtocolConfig {
        id: id.to_owned(),
        version: 1,
        line: rule,
    })
}

fn fields(obj: &Args, captures: bool) -> Option<Vec<LineField>> {
    let entries = obj.get("fields")?.as_array()?;
    if entries.is_empty() || entries.len() > 32 {
        return None;
    }
    entries
        .iter()
        .map(|entry| {
            let o = entry.as_object()?;
            if !only(o, &["index", "name", "text"]) {
                return None;
            }
            let n = direct_number::<usize>(o, "index", None)
                .filter(|n| *n <= 255 && (!captures || *n > 0))?;
            let alias = direct_string(o, "name", None, 64)?.to_owned();
            let kind = match o.get("text") {
                None | Some(Value::Bool(false)) => LineKind::Number,
                Some(Value::Bool(true)) => LineKind::Text,
                _ => return None,
            };
            Some(LineField {
                source: if captures {
                    LineSource::Group(n)
                } else {
                    LineSource::Column(n)
                },
                alias,
                kind,
            })
        })
        .collect()
}

fn routes_match(service: &AppService, state: &RouteState, binding: StreamBinding) -> bool {
    match &state.scope {
        Scope::Uart => binding.transport == janus_services::TransportType::Serial,
        Scope::Tcp => binding.transport == janus_services::TransportType::Tcp,
        Scope::Rtt { .. } => binding.transport == janus_services::TransportType::Rtt,
        Scope::Ble { rx, tx, .. } => {
            binding.transport == janus_services::TransportType::BleNative
                && service.protocol_ble_paths(binding) == Some([*rx, *tx])
        }
        Scope::Mqtt { .. } | Scope::Udp { .. } | Scope::Modbus { .. } => false,
    }
}

pub(super) fn execute(
    state: &mut RouteState,
    app: &mut AppService,
    name: &str,
    args: &Args,
    may_query: bool,
) -> Value {
    if !state.owned || !state.permissions.receive {
        return failure("Protocol tools require a readable connection opened by this client");
    }
    let Some(key) = state.binding else {
        return failure("Device session ended");
    };
    if matches!(state.scope, Scope::Mqtt { .. }) {
        return mqtt_execute(state, name, args);
    }
    let Ok(current) = app.stream_binding(key.session_id) else {
        return failure("Protocol tools require UART, TCP or BLE");
    };
    if app.session_key(key.session_id) != Some(key) || !routes_match(app, state, current) {
        return failure("Protocol stream or BLE routes changed");
    }
    if name == "protocol_bind" && only(args, &["protocol", "rule"]) {
        if state.protocol_seed != Some(current)
            && !state
                .protocol
                .as_ref()
                .is_some_and(|p| p.binding == current)
        {
            return failure("Decoder is controlled by Janus, not this client");
        }
        let Some(config) = config(args) else {
            return failure("Invalid or unsupported protocol rule");
        };
        let next = match state.scope {
            Scope::Ble { rx, tx, .. } => {
                app.bind_ble_protocol(current, [rx, tx], config, None, None)
            }
            _ => app.bind_protocol_config(current, config),
        };
        let Ok(binding) = next else {
            return failure(
                "Could not bind protocol; check decoder options and active recording or commands",
            );
        };
        state.protocol_seed = None;
        state.protocol = Some(Access {
            binding,
            query: None,
            rebind: false,
        });
        return output(
            json!({"protocol":binding.protocol.id,"generation":binding.generation,"after":0}),
        );
    }
    let Some(access) = state.protocol.as_mut().filter(|p| p.binding == current) else {
        return failure("No current protocol binding owned by this client");
    };
    if name == "protocol_status" && args.is_empty() {
        if access.rebind {
            return output(json!({"protocol":current.protocol.id,"requires_rebind":true}));
        }
        let Ok(status) = app.protocol_summary(current) else {
            return failure("Protocol binding expired");
        };
        return output(
            json!({"protocol":current.protocol.id,"generation":current.generation,
            "records":status.records,"cached":status.cached_frames,"dropped":status.dropped,
            "oldest_after":status.records.saturating_sub(status.cached_frames),
            "parse_errors":status.errors,"replies":status.replies,"unmatched":status.unmatched}),
        );
    }
    if args.get("generation").and_then(Value::as_u64) != Some(current.generation) {
        return failure("Protocol generation changed; refresh protocol_status");
    }
    if name == "protocol_unbind" && only(args, &["generation"]) {
        let Ok(raw) = app.unbind_protocol(current) else {
            return failure("Cannot detach active protocol recording or command");
        };
        state.protocol = None;
        state.protocol_seed = Some(raw);
        return output(json!({"protocol":"raw"}));
    }
    if access.rebind {
        return failure("Bind the decoder again after changing access");
    }
    match name {
        "protocol_read" if only(args, &["generation", "after", "limit"]) => {
            let Some(after) = direct_number(args, "after", Some(0_u64)) else {
                return failure("Invalid protocol cursor");
            };
            let Some(limit) =
                direct_number(args, "limit", Some(MAX_READ)).filter(|n| (1..=MAX_READ).contains(n))
            else {
                return failure("Invalid decoded record limit");
            };
            read(app, current, after, limit)
        }
        "protocol_commands" if may_query && only(args, &["generation"]) => {
            output(json!({"queries":queries(current.protocol.id)}))
        }
        "protocol_query" if may_query => submit(app, access, args),
        "protocol_poll" if may_query && only(args, &["generation", "request"]) => {
            let Some(request) = access
                .query
                .filter(|n| Some(*n) == args.get("request").and_then(Value::as_u64))
            else {
                return failure("Unknown protocol request");
            };
            let Some(status) = app
                .typed_status(current)
                .filter(|s| s.request_id == request)
            else {
                return failure("Protocol request no longer available");
            };
            let name = match status.phase {
                TypedPhase::Queued => "queued",
                TypedPhase::Transmitted => "transmitted",
                TypedPhase::Matched => "matched",
                TypedPhase::Rejected => "rejected",
                TypedPhase::Failed => "failed",
                TypedPhase::TimedOut => "timed_out",
                TypedPhase::Cancelled => "cancelled",
                TypedPhase::SentWithoutReply => "sent_without_reply",
            };
            let payload = status
                .value
                .as_deref()
                .filter(|_| status.phase == TypedPhase::Matched);
            let bytes = payload.map(|p| {
                p.iter()
                    .take(1024)
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            });
            let version_text = payload
                .filter(|_| status.id == "gh3220.version")
                .and_then(|p| std::str::from_utf8(p).ok())
                .map(|s| {
                    s.trim_end_matches('\0')
                        .chars()
                        .take(256)
                        .collect::<String>()
                });
            output(
                json!({"request":request,"status":name,"elapsed_ms":status.elapsed_ms,"value_hex":bytes,
                "version_text":version_text,"truncated":payload.is_some_and(|p|p.len()>1024)}),
            )
        }
        _ => failure("Invalid or unauthorized protocol method"),
    }
}

const MQTT_CACHE: usize = 24;

pub(super) struct MqttDecoder {
    codec: MessageProtocol,
    topic: String,
    generation: u64,
    bound_at: Instant,
    errors: u64,
    unmatched: u64,
    messages: u64,
    oversized: u64,
    latest: u64,
    records: VecDeque<Value>,
}

impl MqttDecoder {
    pub(super) fn observe(&mut self, packet: &janus_services::Packet) {
        use janus_services::{Boundary, Route};
        if packet.boundary != Boundary::Message
            || !matches!(&packet.route, Route::Topic(topic) if topic == &self.topic)
            || packet.direction != janus_core::Direction::Rx
            || packet.timestamp < self.bound_at
        {
            return;
        }
        self.messages = self.messages.saturating_add(1);
        if packet.payload.len() > MAX_BYTES {
            self.oversized = self.oversized.saturating_add(1);
            return;
        }
        let time_ms = packet
            .timestamp
            .saturating_duration_since(self.bound_at)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let (errors, unmatched) = self.codec.receive(&packet.payload, |fields, text| {
            if self.records.len() == MQTT_CACHE {
                self.records.pop_front();
            }
            self.latest = self.latest.saturating_add(1);
            self.records.push_back(record(&ProtocolRecord {
                rpc: None,
                gh: None,
                metadata: Vec::new(),
                seq: self.latest,
                time_ms,
                route: String::new(),
                fields,
                text,
            }));
        });
        self.errors = self.errors.saturating_add(errors);
        self.unmatched = self.unmatched.saturating_add(unmatched);
    }

    fn oldest(&self) -> u64 {
        self.latest.saturating_sub(self.records.len() as u64)
    }
}

fn mqtt_execute(state: &mut RouteState, name: &str, args: &Args) -> Value {
    let Scope::Mqtt { rx, .. } = &state.scope else {
        return failure("Expected an MQTT device");
    };
    if rx.is_empty() {
        return failure("MQTT device has no exact receive topic");
    }
    if name == "protocol_bind" && only(args, &["protocol", "rule", "topic"]) {
        if args.get("topic").and_then(Value::as_str) != Some(rx.as_str()) {
            return failure("Bind only the exact MQTT topic granted to this device");
        }
        let Some(codec) = config(args).and_then(|config| MessageProtocol::open(config).ok()) else {
            return failure("Invalid protocol rule or unsupported MQTT message protocol");
        };
        let Some(generation) = state.mqtt_generation.checked_add(1) else {
            return failure("MQTT protocol generation exhausted");
        };
        let protocol = codec.id();
        state.mqtt_generation = generation;
        state.mqtt_protocol = Some(MqttDecoder {
            codec,
            topic: rx.clone(),
            generation,
            bound_at: Instant::now(),
            errors: 0,
            unmatched: 0,
            messages: 0,
            oversized: 0,
            latest: 0,
            records: VecDeque::new(),
        });
        return output(json!({"protocol":protocol,"topic":rx,"generation":generation,"after":0}));
    }
    let Some(active) = state
        .mqtt_protocol
        .as_ref()
        .filter(|binding| binding.topic == *rx)
    else {
        return failure("No current MQTT protocol binding owned by this client");
    };
    let oldest = active.oldest();
    if name == "protocol_status" && args.is_empty() {
        return output(json!({
            "protocol":active.codec.id(),"topic":rx,"generation":active.generation,
            "messages":active.messages,"records":active.latest,"cached":active.records.len(),
            "dropped":oldest,"oldest_after":oldest,"parse_errors":active.errors,
            "oversized":active.oversized,"unmatched":active.unmatched
        }));
    }
    if args.get("generation").and_then(Value::as_u64) != Some(active.generation) {
        return failure("Protocol generation changed; refresh protocol_status");
    }
    match name {
        "protocol_unbind" if only(args, &["generation"]) => {
            state.mqtt_protocol = None;
            output(json!({"protocol":"raw","topic":rx}))
        }
        "protocol_read" if only(args, &["generation", "after", "limit"]) => {
            let Some(after) =
                direct_number(args, "after", Some(0_u64)).filter(|n| *n <= active.latest)
            else {
                return failure("Invalid protocol cursor");
            };
            let Some(limit) =
                direct_number(args, "limit", Some(MAX_READ)).filter(|n| (1..=MAX_READ).contains(n))
            else {
                return failure("Invalid decoded record limit");
            };
            if after < oldest {
                return output(
                    json!({"status":"cursor_expired","oldest_after":oldest,"latest":active.latest}),
                );
            }
            let rows: Vec<_> = active
                .records
                .iter()
                .skip((after - oldest) as usize)
                .take(limit)
                .collect();
            output(
                json!({"status":"ok","topic":rx,"generation":active.generation,
                "after":after + rows.len() as u64,"records":rows}),
            )
        }
        _ => failure("MQTT decoders are passive; typed commands require a supported byte stream"),
    }
}

fn read(app: &AppService, binding: StreamBinding, after: u64, limit: usize) -> Value {
    let Ok(s) = app.protocol_summary(binding) else {
        return failure("Protocol binding expired");
    };
    if after > s.records {
        return failure("Protocol cursor is ahead of the stream");
    }
    let oldest = s.records.saturating_sub(s.cached_frames);
    if after < oldest {
        return output(json!({"status":"cursor_expired","oldest_after":oldest,"latest":s.records}));
    }
    let mut cursor = after;
    let mut records = Vec::new();
    for _ in 0..limit {
        match app.protocol_next_record(binding, cursor) {
            Ok(Some(r)) => {
                cursor = r.seq;
                records.push(record(&r));
            }
            Ok(None) => break,
            Err(_) => return failure("Decoded record no longer available"),
        }
    }
    output(json!({"status":"ok","generation":binding.generation,"after":cursor,"records":records}))
}

fn record(row: &ProtocolRecord) -> Value {
    let bounded = |s: &str, n| s.chars().take(n).collect::<String>();
    let numeric = |values: &[(String, f64)]| {
        values
            .iter()
            .take(64)
            .map(|(name, value)| (bounded(name, 64), *value))
            .collect::<Vec<_>>()
    };
    json!({"seq":row.seq,"time_ms":row.time_ms,"gh":row.gh.map(|gh|json!({
        "function_id":gh.function_id,"frame_id":gh.frame_id,"ordinal":gh.ordinal,"channel_mask":gh.channel_mask
    })),"fields":numeric(&row.fields),"metadata":numeric(&row.metadata),
        "text":row.text.iter().take(4).map(|(key,text)|(bounded(key,64),bounded(text,160))).collect::<Vec<_>>(),
        "truncated":row.fields.len()>64 || row.metadata.len()>64 || row.text.len()>4
            || row.fields.iter().chain(&row.metadata).any(|(k,_)|k.chars().count()>64)
            || row.text.iter().any(|(k,v)|k.chars().count()>64 || v.chars().count()>160)})
}

fn queries(id: &str) -> &'static [&'static str] {
    match id {
        "gh-uprotocol" => &[
            "gh3220.version",
            "gh3220.max_len",
            "gh3220.opened_func",
            "gh3220.reg_read",
        ],
        "gh-rpc" => &["gh3036.link_status", "gh3036.reg_read"],
        _ => &[],
    }
}

fn submit(app: &mut AppService, access: &mut Access, args: &Args) -> Value {
    let binding = access.binding;
    let Some(id) = direct_string(args, "command", None, 48)
        .filter(|id| queries(binding.protocol.id).contains(id))
    else {
        return failure("Only listed read-only commands are available");
    };
    let ticket = match id {
        "gh3220.version" if only(args, &["generation", "command", "kind"]) => {
            let Some(kind) = direct_number(args, "kind", Some(1_u8)) else {
                return failure("Invalid version kind");
            };
            app.prepare_typed(binding, id, Some(kind))
        }
        "gh3220.max_len" | "gh3220.opened_func" if only(args, &["generation", "command"]) => {
            app.prepare_typed(binding, id, None)
        }
        "gh3036.link_status" if only(args, &["generation", "command"]) => {
            app.prepare_gh_rpc(binding, &GhRpcCommand::LinkStatus { kind: 0 })
        }
        "gh3220.reg_read" | "gh3036.reg_read"
            if only(args, &["generation", "command", "address", "count"]) =>
        {
            let (Some(addr), Some(count)) = (
                direct_number::<u16>(args, "address", None),
                direct_number(args, "count", Some(1_u8)).filter(|c| (1..=16).contains(c)),
            ) else {
                return failure("Invalid register query range");
            };
            if id == "gh3220.reg_read" {
                app.prepare_gh3220(binding, &Gh3220Command::RegRead { addr, count })
            } else {
                app.prepare_gh_rpc(binding, &GhRpcCommand::RegRead { addr, count })
            }
        }
        _ => return failure("Invalid read-only query arguments"),
    };
    let Ok(ticket) = ticket else {
        return failure("Query is not allowed or the protocol is busy");
    };
    let Ok(request) = app.submit_typed(ticket) else {
        return failure("Unable to submit typed query");
    };
    access.query = Some(request);
    output(json!({"request":request,"generation":binding.generation,"status":"queued"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn forged_legacy_scope_cannot_use_udp_protocol_binding() {
        use janus_services::TransportType;
        let (app, mut state, _peer) = tcp();
        let binding = app
            .stream_binding(state.binding.unwrap().session_id)
            .unwrap();
        assert!(routes_match(&app, &state, binding));
        let udp = StreamBinding {
            transport: TransportType::Udp,
            ..binding
        };
        for scope in [Scope::Tcp, Scope::Uart, Scope::Rtt { writable: true }] {
            state.scope = scope;
            assert!(!routes_match(&app, &state, udp));
        }
    }

    fn tcp() -> (AppService, RouteState, TcpStream) {
        let fixture = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let id = app.connect_tcp(fixture.local_addr().unwrap()).unwrap();
        let (peer, _) = fixture.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut state = RouteState::new(
            app.session_key(id).unwrap(),
            Scope::Tcp,
            Level::Advanced.permissions(),
        );
        state.owned = true;
        state.protocol_seed = app.stream_binding(id).ok();
        (app, state, peer)
    }

    fn call(app: &mut AppService, state: &mut RouteState, name: &str, args: Value) -> Value {
        execute(state, app, name, args.as_object().unwrap(), true)
    }

    fn body(reply: Value) -> Value {
        assert_ne!(
            reply.get("isError").and_then(Value::as_bool),
            Some(true),
            "{reply}"
        );
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn wait(app: &mut AppService, until: impl Fn(&AppService) -> bool) {
        let limit = Instant::now() + Duration::from_secs(3);
        while !until(app) {
            assert!(Instant::now() < limit, "local protocol event timed out");
            app.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn mqtt_broker_packet_reaches_only_the_bound_topic_decoder() {
        use janus_services::EventFilter;
        use std::sync::mpsc::sync_channel;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (ready, send) = sync_channel(1);
        let (done, hold) = sync_channel(1);
        let broker = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut hello = [0; 16];
            peer.read_exact(&mut hello).unwrap();
            assert_eq!(hello[0], 0x10);
            peer.write_all(&[0x20, 2, 0, 0]).unwrap();
            let mut subscribe = [0; 8];
            peer.read_exact(&mut subscribe).unwrap();
            assert_eq!(&subscribe, b"\x82\x06\0\x01\0\x01a\0");
            peer.write_all(&[0x90, 3, 0, 1, 0]).unwrap();
            send.recv_timeout(Duration::from_secs(4)).unwrap();
            for (topic, payload) in [
                (b'b', br#"{"x":99.9}"#.as_slice()),
                (b'a', br#"{"x":12.5}"#.as_slice()),
            ] {
                let mut bytes = vec![0x30, (payload.len() + 3) as u8, 0, 1, topic];
                bytes.extend_from_slice(payload);
                peer.write_all(&bytes).unwrap();
            }
            hold.recv_timeout(Duration::from_secs(4)).unwrap();
        });
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let events = app.subscribe(EventFilter::all());
        let key = app
            .connect_mqtt(address, "j1", Duration::from_secs(2))
            .unwrap();
        app.execute(key, Control::Subscribe("a".into())).unwrap();
        wait(&mut app, |app| {
            app.mqtt_snapshot_since(key, u64::MAX)
                .is_some_and(|s| s.granted_qos.contains_key("a"))
        });
        let mut state = RouteState::new(
            key,
            Scope::Mqtt {
                rx: "a".into(),
                tx: "b".into(),
            },
            Level::Advanced.permissions(),
        );
        state.owned = true;
        let bind =
            json!({"protocol":"json-lines","topic":"a","rule":{"pointer":"/x","channel":"value"}});
        assert_eq!(
            body(call(&mut app, &mut state, "protocol_bind", bind))["topic"],
            "a"
        );
        ready.send(()).unwrap();
        let limit = Instant::now() + Duration::from_secs(3);
        while state.mqtt_protocol.as_ref().unwrap().latest < 1 {
            assert!(Instant::now() < limit, "MQTT packet did not reach decoder");
            app.pump();
            while let Ok(event) = events.try_recv() {
                state.observe(&event);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let result = body(call(
            &mut app,
            &mut state,
            "protocol_read",
            json!({"generation":1}),
        ));
        assert_eq!(result["records"].as_array().unwrap().len(), 1);
        assert_eq!(result["records"][0]["fields"], json!([["value", 12.5]]));
        done.send(()).unwrap();
        broker.join().unwrap();
    }

    #[test]
    fn mqtt_requires_exact_topic_and_isolates_packets_cursors_and_generations() {
        use janus_core::Direction::{Rx, Tx};
        use janus_services::{Boundary, Packet, Route};
        let key = SessionKey {
            session_id: 1,
            epoch: 7,
        };
        let mut state = RouteState::new(
            key,
            Scope::Mqtt {
                rx: "fixture/in".into(),
                tx: "fixture/out".into(),
            },
            Level::Advanced.permissions(),
        );
        let mut app = AppService::with_mode(ServiceMode::Mock);
        let bind = |topic| json!({"protocol":"json-lines","topic":topic,"rule":{"pointer":"/x","channel":"temperature"}});
        assert_eq!(
            call(&mut app, &mut state, "protocol_bind", bind("fixture/in"))["isError"],
            true
        );
        state.owned = true;
        assert_eq!(
            call(&mut app, &mut state, "protocol_bind", bind("fixture/+"))["isError"],
            true
        );
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "protocol_bind",
                json!({"protocol":"gh-uprotocol","topic":"fixture/in"})
            )["isError"],
            true
        );
        let bound = body(call(
            &mut app,
            &mut state,
            "protocol_bind",
            bind("fixture/in"),
        ));
        assert_eq!(bound["generation"], 1);
        let event = |session, topic: &str, dir, bytes: &[u8]| AppEvent::Transport {
            session,
            sequence: 1,
            event: TransportEvent::Data {
                packet: Packet {
                    timestamp: Instant::now(),
                    direction: dir,
                    route: Route::Topic(topic.into()),
                    boundary: Boundary::Message,
                    payload: bytes.into(),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            },
        };
        state.observe(&event(key, "fixture/other", Rx, br#"{"x":99}"#));
        state.observe(&event(key, "fixture/in", Tx, br#"{"x":98}"#));
        state.observe(&event(
            SessionKey { epoch: 8, ..key },
            "fixture/in",
            Rx,
            br#"{"x":97}"#,
        ));
        state.observe(&event(key, "fixture/in", Rx, br#"{"x":"#));
        state.observe(&event(key, "fixture/in", Rx, b"12}"));
        state.observe(&event(key, "fixture/in", Rx, br#"{"x":27.5}"#));
        let read = |app: &mut AppService, state: &mut RouteState, after| {
            body(call(
                app,
                state,
                "protocol_read",
                json!({"generation":1,"after":after}),
            ))
        };
        let result = read(&mut app, &mut state, 0);
        assert_eq!(result["records"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["records"][0]["fields"],
            json!([["temperature", 27.5]])
        );
        state.observe(&event(key, "fixture/in", Rx, &vec![b'x'; MAX_BYTES + 1]));
        let status = body(call(&mut app, &mut state, "protocol_status", json!({})));
        assert_eq!(status["messages"], 4);
        assert_eq!(status["parse_errors"], 2);
        assert_eq!(status["oversized"], 1);
        for _ in 0..MQTT_CACHE {
            state.observe(&event(key, "fixture/in", Rx, br#"{"x":1}"#));
        }
        assert_eq!(read(&mut app, &mut state, 0)["status"], "cursor_expired");
        assert_eq!(read(&mut app, &mut state, 1)["after"], 9);
        assert_eq!(
            body(call(
                &mut app,
                &mut state,
                "protocol_bind",
                bind("fixture/in")
            ))["generation"],
            2
        );
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "protocol_read",
                json!({"generation":1})
            )["isError"],
            true
        );
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "protocol_commands",
                json!({"generation":2})
            )["isError"],
            true
        );
        body(call(
            &mut app,
            &mut state,
            "protocol_unbind",
            json!({"generation":2}),
        ));
        assert_eq!(
            call(&mut app, &mut state, "protocol_status", json!({}))["isError"],
            true
        );
    }

    #[test]
    fn protocol_tools_require_explicit_read_and_query_capabilities() {
        let global = Level::Advanced.permissions();
        let read = Direct::Protocol.bit() | Direct::Receive.bit();
        let query = read | Direct::ProtocolQuery.bit() | Direct::Send.bit();
        assert!(tools(global, 0).is_empty());
        assert!(allows(global, read, "protocol_bind"));
        assert!(!allows(global, read, "protocol_query"));
        assert!(allows(global, query, "protocol_query"));
        assert!(!allows(
            Level::ReadOnly.permissions(),
            query,
            "protocol_query"
        ));
        assert!(!queries("gh-uprotocol").contains(&"gh3220.reg_write"));
    }

    #[test]
    fn catalog_advertises_only_mcp_decoders_with_their_required_rules() {
        let app = AppService::new();
        // A workspace decoder can still exist without an MCP binding contract.
        assert!(
            app.protocol_catalog()
                .iter()
                .any(|d| d.id == "native-frame")
        );
        let response = body(catalog(&app));
        let entries = response["protocols"].as_array().unwrap();
        let expected = [
            ("plain-text", false),
            ("json-lines", true),
            ("gh-uprotocol", false),
            ("gh-rpc", false),
            ("line-delimited", true),
            ("line-regex", true),
            ("wave-text", false),
            ("justfloat", false),
            ("wave-regex", true),
            ("wave-binary", true),
        ];
        for (id, required) in expected {
            let item = entries.iter().find(|p| p["id"] == id).unwrap();
            assert_eq!(item["rule_required"], required, "{id}");
            assert_eq!(item["mqtt_topic"], MessageProtocol::supports(id), "{id}");
            let args = json!({"protocol":id});
            assert_eq!(
                config(args.as_object().unwrap()).is_none(),
                required,
                "{id}"
            );
        }
        assert!(!entries.iter().any(|p| p["id"] == "native-frame"));
        assert_eq!(entries.len(), expected.len());
    }

    #[test]
    fn native_frame_refusal_preserves_seed_and_existing_decoder() {
        let (mut app, mut state, mut peer) = tcp();
        let seed = state.protocol_seed.unwrap();
        let denied = json!({"protocol":"native-frame"});
        assert_eq!(
            call(&mut app, &mut state, "protocol_bind", denied.clone())["isError"],
            true
        );
        assert_eq!(state.protocol_seed, Some(seed));
        assert_eq!(app.stream_binding(seed.device_id).unwrap(), seed);
        let accepted = body(call(
            &mut app,
            &mut state,
            "protocol_bind",
            json!({"protocol":"json-lines","rule":{"pointer":"/volts","channel":"V"}}),
        ));
        let binding = state.protocol.as_ref().unwrap().binding;
        for args in [
            denied,
            json!({"protocol":"native-frame","rule":{"framing":"cobs","mapping":"msgpack;ax:x"}}),
            json!({"protocol":"native-frame","rule":{"layout":"i16","sync":"AA"}}),
        ] {
            assert!(config(args.as_object().unwrap()).is_none(), "{args}");
            assert_eq!(
                call(&mut app, &mut state, "protocol_bind", args)["isError"],
                true
            );
            assert_eq!(state.protocol.as_ref().unwrap().binding, binding);
            assert_eq!(app.stream_binding(seed.device_id).unwrap(), binding);
        }
        peer.write_all(b"{\"volts\":1.25}\n").unwrap();
        wait(&mut app, |app| {
            app.protocol_summary(binding).unwrap().records == 1
        });
        let read = body(call(
            &mut app,
            &mut state,
            "protocol_read",
            json!({"generation":accepted["generation"]}),
        ));
        assert_eq!(read["records"][0]["fields"], json!([["V", 1.25]]));
    }

    #[test]
    fn local_tcp_binding_reads_numbers_and_rejects_other_owner_and_old_generation() {
        let (mut app, mut state, mut peer) = tcp();
        let reply = body(call(
            &mut app,
            &mut state,
            "protocol_bind",
            json!({
                "protocol":"line-delimited","rule":{"delimiter":",","fields":[{"index":0,"name":"sample"},{"index":1,"name":"note","text":true}]}
            }),
        ));
        let g = reply["generation"].as_u64().unwrap();
        let key = state.binding.unwrap();
        peer.write_all(b"42,valid\n").unwrap();
        wait(&mut app, |app| {
            app.stream_binding(key.session_id)
                .ok()
                .and_then(|b| app.protocol_summary(b).ok())
                .is_some_and(|s| s.records == 1)
        });
        let data = body(call(
            &mut app,
            &mut state,
            "protocol_read",
            json!({"generation":g,"after":0}),
        ));
        assert_eq!(data["after"], 1);
        assert_eq!(data["records"][0]["fields"], json!([["sample", 42.0]]));
        assert_eq!(data["records"][0]["text"], json!([["note", "valid"]]));
        let mut other = RouteState::new(key, Scope::Tcp, state.permissions);
        let invalid = call(
            &mut app,
            &mut other,
            "protocol_bind",
            json!({"protocol":"plain-text"}),
        );
        assert_eq!(invalid["isError"], true);
        let wrong = call(
            &mut app,
            &mut state,
            "protocol_read",
            json!({"generation":g+1,"after":0}),
        );
        assert_eq!(wrong["isError"], true);
        state.protocol.as_mut().unwrap().invalidate(true);
        let revoked = call(
            &mut app,
            &mut state,
            "protocol_read",
            json!({"generation":g,"after":0}),
        );
        assert_eq!(revoked["isError"], true);
        assert_eq!(
            body(call(
                &mut app,
                &mut state,
                "protocol_unbind",
                json!({"generation":g})
            ))["protocol"],
            "raw"
        );
    }

    #[test]
    fn json_pointer_can_read_a_value_but_an_external_rebind_cannot_be_taken_over() {
        let (mut app, mut state, mut peer) = tcp();
        let bind = json!({"protocol":"json-lines","rule":{"pointer":"/x","channel":"CH0"}});
        let g = body(call(&mut app, &mut state, "protocol_bind", bind.clone()))["generation"]
            .as_u64()
            .unwrap();
        let key = state.binding.unwrap();
        peer.write_all(b"{\"x\":1.25,\"other\":9}\n").unwrap();
        wait(&mut app, |app| {
            app.stream_binding(key.session_id)
                .ok()
                .and_then(|b| app.protocol_summary(b).ok())
                .is_some_and(|s| s.records == 1)
        });
        assert_eq!(
            body(call(
                &mut app,
                &mut state,
                "protocol_read",
                json!({"generation":g})
            ))["records"][0]["fields"],
            json!([["CH0", 1.25]])
        );
        let mine = state.protocol.as_ref().unwrap().binding;
        let external = app
            .bind_protocol_config(
                mine,
                ProtocolConfig {
                    id: "plain-text".into(),
                    version: 1,
                    line: None,
                },
            )
            .unwrap();
        assert_eq!(
            call(&mut app, &mut state, "protocol_bind", bind)["isError"],
            true
        );
        assert_eq!(app.stream_binding(key.session_id).unwrap(), external);
    }

    #[test]
    fn gh3220_query_transmits_a_typed_version_request_but_wire_echo_is_not_a_reply() {
        let (mut app, mut state, mut peer) = tcp();
        let g = body(call(
            &mut app,
            &mut state,
            "protocol_bind",
            json!({"protocol":"gh-uprotocol"}),
        ))["generation"]
            .as_u64()
            .unwrap();
        let wrong = call(
            &mut app,
            &mut state,
            "protocol_query",
            json!({"generation":g,"command":"gh3220.reg_write"}),
        );
        assert_eq!(wrong["isError"], true);
        let request = body(call(
            &mut app,
            &mut state,
            "protocol_query",
            json!({"generation":g,"command":"gh3220.version","kind":1}),
        ))["request"]
            .as_u64()
            .unwrap();
        let mut frame = [0_u8; 6];
        peer.read_exact(&mut frame).unwrap();
        assert_eq!(frame, janus_services::gh3220_version_query());
        peer.write_all(&frame).unwrap();
        let key = state.binding.unwrap();
        wait(&mut app, |app| {
            app.stream_binding(key.session_id)
                .ok()
                .and_then(|b| app.typed_status(b))
                .is_some_and(|s| s.phase == TypedPhase::Transmitted)
        });
        let poll = body(call(
            &mut app,
            &mut state,
            "protocol_poll",
            json!({"generation":g,"request":request}),
        ));
        assert_eq!(poll["status"], "transmitted");
        assert!(poll["value_hex"].is_null());
        peer.write_all(&[0xaa, 0x11, 0x19, 3, 1, 1, 0x41, 0x46])
            .unwrap();
        wait(&mut app, |app| {
            app.stream_binding(key.session_id)
                .ok()
                .and_then(|b| app.typed_status(b))
                .is_some_and(|s| s.phase == TypedPhase::Matched)
        });
        let matched = body(call(
            &mut app,
            &mut state,
            "protocol_poll",
            json!({"generation":g,"request":request}),
        ));
        assert_eq!(matched["status"], "matched");
        assert_eq!(matched["value_hex"], "41");
        assert_eq!(matched["version_text"], "A");
        assert_eq!(
            call(
                &mut app,
                &mut state,
                "protocol_poll",
                json!({"generation":g,"request":request+1})
            )["isError"],
            true
        );
    }
}
