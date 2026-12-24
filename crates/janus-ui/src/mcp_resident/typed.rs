//! Explicit opt-in typed debug capabilities; no legacy raw route aliases.
use super::*;
use janus_services::{
    ModbusMode as Mode, ModbusOperation as Operation, ModbusReadFunction as ReadFunction,
    ModbusReadRequest as ReadRequest, ModbusReply,
};
use std::net::SocketAddr;

const MAX_DATAGRAMS: usize = 16;

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        "udp_status"
            | "udp_read"
            | "udp_send"
            | "udp_poll"
            | "modbus_read"
            | "modbus_status"
            | "modbus_prepare_write"
            | "modbus_write_status"
            | "modbus_cancel_write"
    )
}

pub(super) fn allowed(perms: Permissions, mask: u32, method: &str) -> bool {
    let p = Direct::route_permissions(mask, perms);
    match method {
        "udp_open" => p.connections && p.udp && (p.receive || p.send),
        "modbus_rtu_open" | "modbus_tcp_open" => {
            p.connections && p.modbus_read && p.receive && p.send
        }
        "modbus_rtu_write_open" | "modbus_tcp_write_open" => {
            p.connections && p.modbus_write && p.receive && p.send
        }
        _ => p.allows(method),
    }
}

pub(super) fn tools(permissions: Permissions, mask: u32) -> Vec<Value> {
    let number = |min: u64, max: u64| json!({"type":"integer","minimum":min,"maximum":max});
    let string = || json!({"type":"string"});
    let device = || number(1, u32::MAX.into());
    let request = || number(1, 9_007_199_254_740_991);
    let tool = |name: &str, description: &str, required: &[&str], properties: Value| {
        let mut result = json!({
            "name":name,"description":description,
            "inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
        });
        if name == "modbus_prepare_write" {
            result["inputSchema"]["oneOf"] = json!([
                {"properties":{"function":{"const":5},"values":{"type":"array","minItems":1,"maxItems":1,"items":{"type":"boolean"}}}},
                {"properties":{"function":{"const":6},"values":{"type":"array","minItems":1,"maxItems":1,"items":number(0,65535)}}},
                {"properties":{"function":{"const":15},"values":{"type":"array","minItems":1,"maxItems":1968,"items":{"type":"boolean"}}}},
                {"properties":{"function":{"const":16},"values":{"type":"array","minItems":1,"maxItems":123,"items":number(0,65535)}}}
            ]);
        }
        result
    };
    [
        tool("udp_open", "Open a dedicated fixed-peer UDP session, or an exact loopback receive-only socket. No dynamic destination.", &["mode","bind"], json!({
            "mode":{"enum":["fixed_peer","loopback_receive"]},"bind":string(),"peer":string()
        })),
        tool("udp_status", "Report this dedicated UDP socket, peer and counters.", &["device"], json!({"device":device()})),
        tool("udp_read", "Consume one whole UDP datagram (up to 2048 bytes), with source metadata and overflow counts; oversized datagrams return metadata only, never partial payload.", &["device"], json!({"device":device()})),
        tool("udp_send", "Queue one UDP datagram of up to 2048 bytes to the immutable configured peer; empty datagrams allowed.", &["device","hex"], json!({
            "device":device(),"hex":{"type":"string","maxLength":MAX_BYTES*2}
        })),
        tool("udp_poll", "Check the local send acknowledgement; it is not a remote delivery receipt.", &["device","id"], json!({"device":device(),"id":request()})),
        tool("modbus_rtu_open", "Open a dedicated Modbus RTU read-only UART connection.", &["port"], json!({
            "port":string(),"baud_rate":number(1,u32::MAX.into()),"data_bits":{"type":"integer","const":8},"parity":{"enum":["none","even","odd"]},
            "stop_bits":number(1,2),"flow_control":{"enum":["none","rts_cts"]}
        })),
        tool("modbus_tcp_open", "Open a dedicated Modbus TCP read-only connection.", &["host","port"], json!({"host":string(),"port":number(1,65535)})),
        tool("modbus_rtu_write_open", "Open an explicit Modbus RTU write-capable lease; every write requires local operator confirmation.", &["port"], json!({
            "port":string(),"baud_rate":number(1,u32::MAX.into()),"data_bits":{"type":"integer","const":8},"parity":{"enum":["none","even","odd"]},
            "stop_bits":number(1,2),"flow_control":{"enum":["none","rts_cts"]}
        })),
        tool("modbus_tcp_write_open", "Open an explicit Modbus TCP write-capable lease; every write requires local operator confirmation.", &["host","port"], json!({"host":string(),"port":number(1,65535)})),
        tool("modbus_prepare_write", "Prepare an immutable single Modbus FC5/6/15/16 write for local operator confirmation. No automatic retry or remote confirmation.", &["device","unit","function","address","values"], json!({
            "device":device(),"unit":{"type":"integer","anyOf":[{"minimum":1,"maximum":247},{"const":255}]},"function":{"enum":[5,6,15,16]},"address":number(0,65535),"values":{"type":"array","minItems":1,"maxItems":1968,"items":{"anyOf":[{"type":"boolean"},number(0,65535)]}},"timeout_ms":number(1,60000)
        })),
        tool("modbus_write_status", "Poll the exact write approval ticket; submitted does not mean the device applied it.", &["device","ticket"], json!({"device":device(),"ticket":request()})),
        tool("modbus_cancel_write", "Cancel an unsubmitted write approval ticket; cannot retract an admitted write.", &["device","ticket"], json!({"device":device(),"ticket":request()})),
        tool("modbus_simulator_start", "Start an owner-only loopback memory Modbus simulator. Network writes disabled; only local operator can enable.", &[], json!({"unit":number(1,247),"table_size":number(1,4096),"port":number(0,65535)})),
        tool("modbus_simulator_status", "Get the exact owned simulator status.", &["simulator"], json!({"simulator":request()})),
        tool("modbus_simulator_page", "Read up to 256 cells in an owned simulator memory table.", &["simulator","table","start","count"], json!({"simulator":request(),"table":{"enum":["coils","discrete_inputs","holding_registers","input_registers"]},"start":number(0,4095),"count":number(1,256)})),
        tool("modbus_simulator_set_local", "Set one cell in owned simulator memory only; not a device write.", &["simulator","table","address","value"], json!({"simulator":request(),"table":{"enum":["coils","discrete_inputs","holding_registers","input_registers"]},"address":number(0,4095),"value":{"anyOf":[{"type":"boolean"},number(0,65535)]}})),
        tool("modbus_simulator_stop", "Stop only the exact simulator owned by this client.", &["simulator"], json!({"simulator":request()})),
        tool("modbus_read", "Queue a single function 1–4 read on this dedicated Modbus session. No writes or automatic retry.", &["device","unit","function","address","quantity"], json!({
            "device":device(),"unit":{"type":"integer","anyOf":[{"minimum":1,"maximum":247},{"const":255}],"description":"255 is TCP only"},"function":{"enum":[1,2,3,4]},"address":number(0,65535),"quantity":{"type":"integer","minimum":1,"maximum":2000,"description":"FC1/2: 1-2000 bits; FC3/4: 1-125 registers"},"timeout_ms":number(1,60000)
        })),
        tool("modbus_status", "Poll the exact read request on this dedicated Modbus session.", &["device","request_id"], json!({"device":device(),"request_id":request()})),
    ].into_iter().filter(|t| allowed(permissions, mask, t["name"].as_str().unwrap_or_default())).collect()
}

pub(super) fn simulator_handles(method: &str) -> bool {
    matches!(
        method,
        "modbus_simulator_start"
            | "modbus_simulator_status"
            | "modbus_simulator_page"
            | "modbus_simulator_set_local"
            | "modbus_simulator_stop"
    )
}
pub(super) struct SimulatorLease {
    id: u64,
    owner: janus_services::ModbusSimulatorOwner,
}
impl Drop for SimulatorLease {
    fn drop(&mut self) {
        self.owner.revoke();
    }
}
fn simulator_status(id: u64, s: janus_services::ModbusSimulatorStatus) -> Value {
    output(
        json!({"simulator":id,"endpoint":s.endpoint.to_string(),"unit":s.config.unit_id,"table_size":s.config.table_size,"allow_writes":s.config.allow_writes,"running":s.stats.running,"active_clients":s.stats.active_clients,"accepted_clients":s.stats.accepted_clients,"rejected_clients":s.stats.rejected_clients,"requests":s.stats.requests,"exceptions":s.stats.exceptions,"writes":s.stats.writes}),
    )
}
pub(super) fn simulator_execute(
    slot: &mut Option<SimulatorLease>,
    generation: &mut u64,
    app: &mut janus_services::AppService,
    method: &str,
    args: &Args,
    deadline: Instant,
) -> Value {
    use janus_services::{
        ModbusSimulatorConfig, ModbusSimulatorOwner, ModbusSimulatorTable as Table,
        ModbusSimulatorValue as Cell,
    };
    let only = |keys: &[&str]| args.keys().all(|k| keys.contains(&k.as_str()));
    if method == "modbus_simulator_start" {
        if !only(&["unit", "table_size", "port"]) {
            return failure("Invalid simulator arguments");
        }
        if let Some(existing) = slot.as_ref() {
            if app.owned_modbus_simulator_status(&existing.owner).is_ok() {
                return failure("Simulator already started");
            }
            *slot = None;
        }
        let Some(unit) =
            direct_number::<u8>(args, "unit", Some(1)).filter(|v| (1..=247).contains(v))
        else {
            return failure("Invalid unit");
        };
        let Some(table_size) =
            direct_number::<u16>(args, "table_size", Some(256)).filter(|v| (1..=4096).contains(v))
        else {
            return failure("Invalid table size");
        };
        let Some(port) = direct_number::<u16>(args, "port", Some(0)) else {
            return failure("Invalid port");
        };
        let Some(id) = generation
            .checked_add(1)
            .filter(|id| *id <= 9_007_199_254_740_991)
        else {
            return failure("Simulator ID exhausted");
        };
        let owner = ModbusSimulatorOwner::new(
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            deadline,
        );
        let config = ModbusSimulatorConfig {
            bind: SocketAddr::from(([127, 0, 0, 1], port)),
            unit_id: unit,
            table_size,
            allow_writes: false,
        };
        return match app.owned_modbus_simulator_start(&owner, config) {
            Ok(status) => {
                *generation = id;
                *slot = Some(SimulatorLease { id, owner });
                simulator_status(id, status)
            }
            Err(_) => failure("Simulator start rejected"),
        };
    }
    let Some(lease) = slot
        .as_ref()
        .filter(|l| args.get("simulator").and_then(Value::as_u64) == Some(l.id))
    else {
        return failure("Simulator not owned or stale handle");
    };
    let table = || {
        Some(match args.get("table")?.as_str()? {
            "coils" => Table::Coils,
            "discrete_inputs" => Table::DiscreteInputs,
            "holding_registers" => Table::HoldingRegisters,
            "input_registers" => Table::InputRegisters,
            _ => return None,
        })
    };
    match method {
        "modbus_simulator_status" if only(&["simulator"]) => app
            .owned_modbus_simulator_status(&lease.owner)
            .map(|s| simulator_status(lease.id, s))
            .unwrap_or_else(|_| failure("Simulator unavailable")),
        "modbus_simulator_stop" if only(&["simulator"]) => {
            match app.owned_modbus_simulator_stop(&lease.owner) {
                Ok(()) => {
                    *slot = None;
                    output(json!({"status":"stopped"}))
                }
                Err(_) => failure("Simulator stop rejected"),
            }
        }
        "modbus_simulator_page" if only(&["simulator", "table", "start", "count"]) => {
            let Some((table, start, count)) = table()
                .zip(direct_number::<u16>(args, "start", None))
                .zip(direct_number::<u16>(args, "count", None))
                .map(|((a, b), c)| (a, b, c))
            else {
                return failure("Invalid page");
            };
            match app.owned_modbus_simulator_page(&lease.owner, table, start, count) {
                Ok(values) => output(
                    json!({"values":values.into_iter().map(|v|match v {Cell::Bit(v)=>json!(v),Cell::Register(v)=>json!(v)}).collect::<Vec<_>>()}),
                ),
                Err(_) => failure("Simulator page rejected"),
            }
        }
        "modbus_simulator_set_local" if only(&["simulator", "table", "address", "value"]) => {
            let Some((table, address)) = table().zip(direct_number::<u16>(args, "address", None))
            else {
                return failure("Invalid cell");
            };
            let Some(value) = args.get("value").and_then(|v| match table {
                Table::Coils | Table::DiscreteInputs => v.as_bool().map(Cell::Bit),
                _ => v
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .map(Cell::Register),
            }) else {
                return failure("Invalid value");
            };
            match app.owned_modbus_simulator_set_local(&lease.owner, table, address, value) {
                Ok(()) => output(json!({"status":"updated"})),
                Err(_) => failure("Simulator cell rejected"),
            }
        }
        _ => failure("Invalid simulator arguments"),
    }
}

type Args = serde_json::Map<String, Value>;

pub(super) fn target(
    method: &str,
    args: &Args,
    allow_public: bool,
) -> Result<connection::Target, &'static str> {
    use janus_services::{DialScope, UdpConfig};
    let only = |keys: &[&str]| args.keys().all(|key| keys.contains(&key.as_str()));
    match method {
        "udp_open" if only(&["mode", "bind", "peer"]) => {
            let bind: SocketAddr = direct_string(args, "bind", None, 96)
                .and_then(|s| s.parse().ok())
                .ok_or("Invalid UDP bind")?;
            if bind.ip().is_unspecified()
                || !DialScope::Local.allows(bind.ip())
                || bind.ip().to_canonical() != bind.ip()
            {
                return Err("Invalid UDP bind");
            }
            let (peer, scope) = match args.get("mode").and_then(Value::as_str) {
                Some("fixed_peer") => {
                    let peer: SocketAddr = direct_string(args, "peer", None, 96)
                        .and_then(|s| s.parse().ok())
                        .ok_or("Invalid UDP peer")?;
                    let scope = if DialScope::Local.allows(peer.ip()) {
                        DialScope::Local
                    } else {
                        DialScope::Public
                    };
                    if (scope == DialScope::Public && !allow_public)
                        || !scope.allows(peer.ip())
                        || peer.ip().to_canonical() != peer.ip()
                    {
                        return Err("UDP peer is not authorized");
                    }
                    (Some(peer), scope)
                }
                Some("loopback_receive")
                    if bind.ip().is_loopback() && !args.contains_key("peer") =>
                {
                    (None, DialScope::Local)
                }
                _ => return Err("Invalid UDP mode"),
            };
            let config = UdpConfig {
                bind,
                peer,
                receive_from_peer_only: peer.is_some(),
            };
            config.validate().map_err(|_| "Invalid UDP configuration")?;
            Ok(connection::Target::Udp(config, scope))
        }
        "modbus_rtu_open" | "modbus_rtu_write_open"
            if only(&[
                "port",
                "baud_rate",
                "data_bits",
                "parity",
                "stop_bits",
                "flow_control",
            ]) =>
        {
            let port = direct_string(args, "port", None, 256)
                .filter(|s| !s.is_empty())
                .ok_or("Invalid serial port")?;
            let serial = direct_serial(args, port).ok_or("Invalid serial parameters")?;
            if serial.data_bits != 8
                || serial.flow_control == janus_core::SerialFlowControl::XonXoff
            {
                return Err("Invalid Modbus RTU serial parameters");
            }
            Ok(connection::Target::ModbusUart(
                serial,
                method == "modbus_rtu_write_open",
            ))
        }
        "modbus_tcp_open" | "modbus_tcp_write_open" if only(&["host", "port"]) => {
            let (host, scope) = direct_string(args, "host", None, 253)
                .and_then(|host| connection::direct_host(host, allow_public))
                .ok_or("Use a permitted TCP host or address")?;
            let port = direct_number::<u16>(args, "port", None)
                .filter(|p| *p != 0)
                .ok_or("Invalid TCP port")?;
            Ok(connection::Target::ModbusTcp(
                host,
                port,
                scope,
                method == "modbus_tcp_write_open",
            ))
        }
        _ => Err("Invalid typed connection arguments"),
    }
}

#[derive(Default)]
pub(super) struct Datagrams {
    packets: VecDeque<Value>,
    overflow: u64,
    oversized: u64,
}

impl Datagrams {
    pub(super) fn push(&mut self, packet: &janus_services::Packet) {
        let janus_services::Route::UdpPeer(source) = packet.route else {
            return;
        };
        let size = packet.payload.len();
        let omitted = size > MAX_BYTES;
        if omitted {
            self.oversized = self.oversized.saturating_add(1);
        }
        let mut value = json!({
            "source":source.to_string(),"timestamp_unix_ms":janus_core::time::unix_ms_at_capture(packet.timestamp),
            "length":size,"omitted":omitted
        });
        if !omitted {
            let hex: String = packet.payload.iter().map(|b| format!("{b:02x}")).collect();
            value["hex"] = Value::String(hex);
        }
        if self.packets.len() >= MAX_DATAGRAMS {
            self.overflow = self.overflow.saturating_add(1);
            return;
        }
        self.packets.push_back(value);
    }

    fn read(&mut self) -> Value {
        json!({"packet":self.packets.pop_front(),"overflow":self.overflow,"oversized":self.oversized})
    }
}

fn parse_read(args: &Args, mode: Mode) -> Option<(ReadRequest, u64)> {
    if !args.keys().all(|k| {
        matches!(
            k.as_str(),
            "unit" | "function" | "address" | "quantity" | "timeout_ms"
        )
    }) {
        return None;
    }
    let function = match direct_number::<u8>(args, "function", None)? {
        1 => ReadFunction::Coils,
        2 => ReadFunction::DiscreteInputs,
        3 => ReadFunction::HoldingRegisters,
        4 => ReadFunction::InputRegisters,
        _ => return None,
    };
    let request = ReadRequest {
        unit: direct_number(args, "unit", None)?,
        function,
        address: direct_number(args, "address", None)?,
        quantity: direct_number(args, "quantity", None)?,
    };
    request.validate(mode).ok()?;
    let timeout =
        direct_number(args, "timeout_ms", Some(1000_u64)).filter(|n| (1..=60_000).contains(n))?;
    Some((request, timeout))
}

fn parse_write(args: &Args, mode: Mode) -> Option<(janus_services::ModbusWriteRequest, u64)> {
    use janus_services::{ModbusWriteRequest, ModbusWriteValues::*};
    if !args.keys().all(|k| {
        matches!(
            k.as_str(),
            "unit" | "function" | "address" | "values" | "timeout_ms"
        )
    }) {
        return None;
    }
    let values = args.get("values")?.as_array()?;
    let function = direct_number::<u8>(args, "function", None)?;
    let register = |v: &Value| u16::try_from(v.as_u64()?).ok();
    let values = match (function, values.len()) {
        (5, 1) => SingleCoil(values[0].as_bool()?),
        (6, 1) => SingleRegister(register(&values[0])?),
        (15, 1..=1968) => MultipleCoils(
            values
                .iter()
                .map(Value::as_bool)
                .collect::<Option<Vec<_>>>()?,
        ),
        (16, 1..=123) => {
            MultipleRegisters(values.iter().map(register).collect::<Option<Vec<_>>>()?)
        }
        _ => return None,
    };
    let request = ModbusWriteRequest {
        unit: direct_number(args, "unit", None)?,
        address: direct_number(args, "address", None)?,
        values,
    };
    request.validate(mode).ok()?;
    Some((
        request,
        direct_number(args, "timeout_ms", Some(1000_u64)).filter(|n| (1..=60_000).contains(n))?,
    ))
}

pub(super) fn execute(
    state: &mut RouteState,
    job: &connection::Job,
    app: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: &Args,
    active: impl Fn() -> bool + Send + Sync + 'static,
) -> Value {
    if !active()
        || !state.owned
        || !state.scope.special()
        || !state.permissions.allows(method)
        || !job
            .handle
            .is_some_and(|(_, key)| Some(key) == state.binding)
    {
        return failure("Typed device capability not enabled");
    }
    let Some(key) = state.binding else {
        return failure("Device session closed");
    };
    if !app.is_typed_lua_session(key) {
        return failure("Typed connection lease unavailable");
    }
    if let Scope::Udp { local, .. } = &state.scope {
        if job.udp_local(app).ok() != Some(*local) {
            return failure("UDP connection lease unavailable");
        }
    }
    let now = Instant::now();
    match (&state.scope, method) {
        (Scope::Udp { local, peer }, "udp_status") if args.is_empty() => {
            let Some(view) = app.live_session(key).filter(|s| {
                s.state == TransportState::Open
                    && s.capabilities.boundary == janus_services::Boundary::Datagram
            }) else {
                return failure("Device session closed");
            };
            output(
                json!({"local":local.to_string(),"peer":peer.map(|p|p.to_string()),"rx_bytes":view.rx_bytes,"tx_bytes":view.tx_bytes,"pending":state.udp.packets.len(),"overflow":state.udp.overflow,"oversized":state.udp.oversized}),
            )
        }
        (Scope::Udp { .. }, "udp_read") if args.is_empty() => output(state.udp.read()),
        (Scope::Udp { peer: Some(_), .. }, "udp_send") if args.len() == 1 => {
            state.requests.retain(|p| now < p.until);
            if state.requests.len() >= MAX_REQUESTS {
                return failure("Request limit reached");
            }
            let Some(hex) = args.get("hex").and_then(Value::as_str) else {
                return failure("Invalid hex bytes");
            };
            let bytes = if hex.is_empty() {
                Some(Vec::new())
            } else {
                parse_hex(hex)
            };
            let Some(bytes) = bytes else {
                return failure("Invalid hex bytes");
            };
            let result = job
                .udp_send(app, bytes.clone(), &active)
                .map_err(|_| janus_services::Error::Operation("UDP send rejected".into()));
            let accepted = result.is_ok();
            let response = track(state, client, result, now);
            if accepted {
                state
                    .requests
                    .last_mut()
                    .expect("tracked UDP send")
                    .udp_payload = Some(bytes);
            }
            response
        }
        (Scope::Udp { .. }, "udp_poll") if args.len() == 1 => {
            state.requests.retain(|p| now < p.until);
            let Some(id) = args.get("id").and_then(Value::as_u64) else {
                return failure("Invalid request ID");
            };
            let Some(p) = state
                .requests
                .iter()
                .find(|p| p.id == id && p.client == client)
            else {
                return failure("Request not found");
            };
            output(json!({"status":p.state}))
        }
        (Scope::Modbus { mode, .. }, "modbus_read") => {
            let Some((request, timeout)) = parse_read(args, *mode) else {
                return failure("Invalid Modbus read request");
            };
            match job.modbus_read(app, request, timeout, &active) {
                Ok(id) => output(json!({"queued":id})),
                Err(_) => failure("Modbus request rejected"),
            }
        }
        (
            Scope::Modbus {
                mode,
                writable: true,
            },
            "modbus_prepare_write",
        ) => {
            let Some((request, timeout)) = parse_write(args, *mode) else {
                return failure("Invalid Modbus write request");
            };
            match job.modbus_prepare_write(app, request, timeout, active) {
                Ok(preview) => {
                    output(json!({"ticket":preview.id,"status":"pending_local_confirmation"}))
                }
                Err(_) => failure("Modbus write preparation rejected"),
            }
        }
        (Scope::Modbus { writable: true, .. }, "modbus_cancel_write") if args.len() == 1 => {
            let Some(id) = args.get("ticket").and_then(Value::as_u64) else {
                return failure("Invalid ticket");
            };
            match job.modbus_cancel_write(app, id) {
                Ok(true) => output(json!({"status":"cancelled"})),
                _ => failure("Ticket not pending or not found"),
            }
        }
        (Scope::Modbus { writable: true, .. }, "modbus_write_status") if args.len() == 1 => {
            let Some(id) = args.get("ticket").and_then(Value::as_u64) else {
                return failure("Invalid ticket");
            };
            use janus_services::RemoteModbusWriteStatus::*;
            match job.modbus_write_status(app, id) {
                Ok(Pending) => output(json!({"status":"pending_local_confirmation"})),
                Ok(Cancelled) => output(json!({"status":"cancelled"})),
                Ok(Failed) => output(json!({"status":"failed"})),
                Ok(Submitted(request_id)) => {
                    // A queued write is not a success receipt. Require exact wire operation match.
                    let status = job.modbus_status(app).ok().flatten().filter(|s| {
                        s.request_id == Some(request_id) && matches!(s.request, Operation::Write(_))
                    });
                    let mut result = json!({"status":"submitted","phase":"outcome_unknown"});
                    if let Some(s) = status {
                        use janus_services::ModbusPhase::*;
                        result["phase"] = json!(match s.phase {
                            Queued => "queued",
                            Transmitted => "transmitted",
                            Matched => "matched",
                            Exception => "exception",
                            TimedOut => "timed_out",
                            Failed => "failed",
                            Cancelled => "cancelled",
                            ReconnectRequired => "reconnect_required",
                        });
                        result["reconnect_required"] = json!(s.reconnect_required);
                        if let Some(ModbusReply::Exception(code)) = s.reply {
                            result["exception"] = json!(code)
                        }
                    }
                    output(result)
                }
                Err(_) => failure("Ticket not found"),
            }
        }
        (Scope::Modbus { .. }, "modbus_status") if args.len() == 1 => {
            let Some(id) = args.get("request_id").and_then(Value::as_u64) else {
                return failure("Invalid request ID");
            };
            let Ok(Some(status)) = job.modbus_status(app) else {
                return failure("Modbus request not found");
            };
            if !active()
                || status.request_id != Some(id)
                || !matches!(status.request, Operation::Read(_))
            {
                return failure("Modbus request not found");
            }
            use janus_services::ModbusPhase::*;
            let phase = match status.phase {
                Queued => "queued",
                Transmitted => "transmitted",
                Matched => "matched",
                Exception => "exception",
                TimedOut => "timed_out",
                Failed => "failed",
                Cancelled => "cancelled",
                ReconnectRequired => "reconnect_required",
            };
            let reply = match status.reply {
                Some(ModbusReply::Bits(bits)) => json!({"bits":bits}),
                Some(ModbusReply::Registers(registers)) => json!({"registers":registers}),
                Some(ModbusReply::Exception(code)) => json!({"exception":code}),
                None => Value::Null,
                _ => return failure("Modbus request not found"),
            };
            output(
                json!({"request_id":id,"phase":phase,"transaction_id":status.transaction_id,"elapsed_ms":status.elapsed_ms,"reconnect_required":status.reconnect_required,"reply":reply}),
            )
        }
        _ => failure("Invalid or unauthorized typed operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn datagrams_keep_empty_and_oversize_distinct_and_bound_queue() {
        let mut q = Datagrams::default();
        let p = |bytes: Vec<u8>| janus_services::Packet {
            timestamp: Instant::now(),
            direction: janus_core::Direction::Rx,
            route: janus_services::Route::UdpPeer("127.0.0.1:1234".parse().unwrap()),
            boundary: janus_services::Boundary::Datagram,
            payload: Arc::from(bytes),
            retain: false,
            mqtt_qos: None,
        };
        assert!(q.read()["packet"].is_null());
        q.push(&p(vec![]));
        q.push(&p(vec![7; MAX_BYTES + 1]));
        assert_eq!(q.read()["packet"]["hex"], "");
        let omitted = q.read();
        assert_eq!(omitted["packet"]["omitted"], true);
        assert_eq!(omitted["packet"]["length"], MAX_BYTES + 1);
        assert!(omitted["packet"].get("hex").is_none());
        for _ in 0..MAX_DATAGRAMS + 2 {
            q.push(&p(vec![1]))
        }
        assert_eq!(q.packets.len(), MAX_DATAGRAMS);
        assert_eq!(q.read()["overflow"], 2);
    }
    #[test]
    fn udp_tx_ack_requires_exact_datagram_peer_payload_and_pending_state() {
        let peer: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let other: SocketAddr = "127.0.0.1:1235".parse().unwrap();
        let key = SessionKey {
            session_id: 42,
            epoch: 1,
        };
        let now = Instant::now();
        let (client, _) = LocalAuth::default().issue(now).unwrap();
        let mut state = RouteState::new(
            key,
            Scope::Udp {
                local: other,
                peer: Some(peer),
            },
            Permissions {
                send: true,
                udp: true,
                ..Default::default()
            },
        );
        state.requests.push(Pending {
            client,
            id: 7,
            until: now + Duration::from_secs(30),
            state: "pending",
            lines: None,
            udp_payload: Some(vec![1, 2]),
        });
        use janus_services::{Boundary, Packet, Route};
        let ack = |session, route, boundary, bytes: &[u8]| AppEvent::Transport {
            session,
            sequence: 1,
            event: TransportEvent::Data {
                request_id: Some(7),
                packet: Packet {
                    timestamp: Instant::now(),
                    direction: janus_core::Direction::Tx,
                    route,
                    boundary,
                    payload: Arc::from(bytes),
                    retain: false,
                    mqtt_qos: None,
                },
            },
        };
        for bad in [
            ack(
                SessionKey { epoch: 2, ..key },
                Route::UdpPeer(peer),
                Boundary::Datagram,
                &[1, 2],
            ),
            ack(key, Route::UdpPeer(peer), Boundary::Stream, &[1, 2]),
            ack(key, Route::UdpPeer(other), Boundary::Datagram, &[1, 2]),
            ack(key, Route::UdpPeer(peer), Boundary::Datagram, &[1]),
            ack(key, Route::UdpPeer(peer), Boundary::Datagram, &[1, 3]),
            AppEvent::Transport {
                session: key,
                sequence: 1,
                event: TransportEvent::CommandCompleted {
                    request_id: 7,
                    result: Ok(()),
                },
            },
        ] {
            state.observe(&bad);
            assert_eq!(state.requests[0].state, "pending");
        }
        state.observe(&ack(key, Route::UdpPeer(peer), Boundary::Datagram, &[1, 2]));
        assert_eq!(state.requests[0].state, "completed");
        state.requests[0].state = "failed";
        state.observe(&ack(key, Route::UdpPeer(peer), Boundary::Datagram, &[1, 2]));
        assert_eq!(state.requests[0].state, "failed");
    }
    #[test]
    fn write_schema_requires_exact_scope_and_function_specific_values() {
        let p = Permissions {
            modbus_write: true,
            modbus_simulator: true,
            ..Level::Advanced.permissions()
        };
        let send_receive = Direct::Send.bit() | Direct::Receive.bit();
        let write = Direct::ModbusWrite.bit();
        assert!(
            tools(p, send_receive)
                .iter()
                .all(|t| t["name"] != "modbus_prepare_write")
        );
        assert!(
            tools(p, write | Direct::Send.bit())
                .iter()
                .all(|t| t["name"] != "modbus_prepare_write")
        );
        let schema = tools(p, write | send_receive)
            .into_iter()
            .find(|t| t["name"] == "modbus_prepare_write")
            .unwrap()["inputSchema"]
            .clone();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["required"],
            json!(["device", "unit", "function", "address", "values"])
        );
        assert!(schema["properties"].get("approved").is_none());
        let cases = schema["oneOf"].as_array().unwrap();
        assert_eq!(cases.len(), 4);
        for (case, (fc, max, kind)) in cases.iter().zip([
            (5, 1, "boolean"),
            (6, 1, "integer"),
            (15, 1968, "boolean"),
            (16, 123, "integer"),
        ]) {
            assert_eq!(case["properties"]["function"]["const"], fc);
            assert_eq!(case["properties"]["values"]["minItems"], 1);
            assert_eq!(case["properties"]["values"]["maxItems"], max);
            assert_eq!(case["properties"]["values"]["items"]["type"], kind);
        }
        assert!(
            tools(p, Direct::ModbusSimulator.bit())
                .iter()
                .any(|t| t["name"] == "modbus_simulator_start")
        );
        assert!(
            tools(p, Direct::ModbusSimulator.bit())
                .iter()
                .all(|t| t["name"] != "modbus_prepare_write")
        );
        assert!(
            tools(p, write | send_receive)
                .iter()
                .all(|t| t["name"] != "modbus_simulator_start")
        );
    }
    #[test]
    fn write_codec_rejects_noncanonical_or_overflowing_values() {
        let parse = |v: Value| parse_write(v.as_object().unwrap(), Mode::Rtu);
        for (function, values) in [
            (5, json!([true])),
            (6, json!([65535])),
            (15, json!([true, false])),
            (16, json!([0, 65535])),
        ] {
            assert!(
                parse(json!({"unit":1,"function":function,"address":0,"values":values})).is_some()
            );
        }
        for v in [
            json!({"unit":0,"function":5,"address":0,"values":[true]}),
            json!({"unit":1,"function":5,"address":0,"values":[1]}),
            json!({"unit":1,"function":6,"address":0,"values":[true]}),
            json!({"unit":1,"function":6,"address":0,"values":[65536]}),
            json!({"unit":1,"function":15,"address":65535,"values":[true,false]}),
            json!({"unit":1,"function":16,"address":0,"values":[]}),
            json!({"unit":1,"function":6,"address":0,"values":[0],"approved":true}),
        ] {
            assert!(parse(v).is_none())
        }
    }
    #[test]
    fn udp_targets_are_fixed_or_explicit_loopback_receive_and_modbus_is_read_only() {
        let parse = |v: Value| target("udp_open", v.as_object().unwrap(), false);
        assert!(
            parse(json!({"mode":"fixed_peer","bind":"127.0.0.1:0","peer":"127.0.0.1:9"})).is_ok()
        );
        assert!(parse(json!({"mode":"loopback_receive","bind":"127.0.0.1:0"})).is_ok());
        for v in [
            json!({"mode":"fixed_peer","bind":"0.0.0.0:0","peer":"127.0.0.1:9"}),
            json!({"mode":"loopback_receive","bind":"192.168.1.1:0"}),
            json!({"mode":"loopback_receive","bind":"127.0.0.1:0","peer":"127.0.0.1:9"}),
            json!({"mode":"fixed_peer","bind":"127.0.0.1:0","peer":"8.8.8.8:9"}),
        ] {
            assert!(parse(v).is_err())
        }
        for function in [1, 2, 3, 4, 5, 6, 15, 16] {
            let args = json!({"unit":1,"function":function,"address":0,"quantity":1});
            assert_eq!(
                parse_read(args.as_object().unwrap(), Mode::Tcp).is_some(),
                function <= 4
            );
        }
    }
}
