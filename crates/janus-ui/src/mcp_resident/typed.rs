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
        "udp_status" | "udp_read" | "udp_send" | "udp_poll" | "modbus_read" | "modbus_status"
    )
}

pub(super) fn allowed(perms: Permissions, mask: u16, method: &str) -> bool {
    let p = Direct::route_permissions(mask, perms);
    match method {
        "udp_open" => p.connections && p.udp && (p.receive || p.send),
        "modbus_rtu_open" | "modbus_tcp_open" => {
            p.connections && p.modbus_read && p.receive && p.send
        }
        _ => p.allows(method),
    }
}

pub(super) fn tools(permissions: Permissions, mask: u16) -> Vec<Value> {
    let number = |min: u64, max: u64| json!({"type":"integer","minimum":min,"maximum":max});
    let string = || json!({"type":"string"});
    let device = || number(1, u32::MAX.into());
    let request = || number(1, 9_007_199_254_740_991);
    let tool = |name: &str, description: &str, required: &[&str], properties: Value| {
        json!({
            "name":name,"description":description,
            "inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
        })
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
            "port":string(),"baud_rate":number(1,4_000_000),"data_bits":{"type":"integer","const":8},"parity":{"enum":["none","even","odd"]},
            "stop_bits":number(1,2),"flow_control":{"enum":["none","rts_cts"]}
        })),
        tool("modbus_tcp_open", "Open a dedicated Modbus TCP read-only connection.", &["host","port"], json!({"host":string(),"port":number(1,65535)})),
        tool("modbus_read", "Queue a single function 1–4 read on this dedicated Modbus session. No writes or automatic retry.", &["device","unit","function","address","quantity"], json!({
            "device":device(),"unit":{"type":"integer","anyOf":[{"minimum":1,"maximum":247},{"const":255}],"description":"255 is TCP only"},"function":{"enum":[1,2,3,4]},"address":number(0,65535),"quantity":{"type":"integer","minimum":1,"maximum":2000,"description":"FC1/2: 1-2000 bits; FC3/4: 1-125 registers"},"timeout_ms":number(1,60000)
        })),
        tool("modbus_status", "Poll the exact read request on this dedicated Modbus session.", &["device","request_id"], json!({"device":device(),"request_id":request()})),
    ].into_iter().filter(|t| allowed(permissions, mask, t["name"].as_str().unwrap_or_default())).collect()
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
        "modbus_rtu_open"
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
            Ok(connection::Target::ModbusUart(serial))
        }
        "modbus_tcp_open" if only(&["host", "port"]) => {
            let (host, scope) = direct_string(args, "host", None, 253)
                .and_then(|host| connection::direct_host(host, allow_public))
                .ok_or("Use a permitted TCP host or address")?;
            let port = direct_number::<u16>(args, "port", None)
                .filter(|p| *p != 0)
                .ok_or("Invalid TCP port")?;
            Ok(connection::Target::ModbusTcp(host, port, scope))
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

pub(super) fn execute(
    state: &mut RouteState,
    job: &connection::Job,
    app: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: &Args,
    active: impl Fn() -> bool,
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
        (Scope::Modbus { mode }, "modbus_read") => {
            let Some((request, timeout)) = parse_read(args, *mode) else {
                return failure("Invalid Modbus read request");
            };
            match job.modbus_read(app, request, timeout, &active) {
                Ok(id) => output(json!({"queued":id})),
                Err(_) => failure("Modbus request rejected"),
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
