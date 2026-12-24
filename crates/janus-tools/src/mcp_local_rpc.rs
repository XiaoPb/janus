//! Legacy-version Streamable HTTP JSON-RPC state machine. The caller must
//! authenticate each HTTP request and apply Host/Origin and transport limits.
use crate::mcp_local_auth::ClientId;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const VERSION: &str = "2025-11-25";
/// Validate a date-shaped protocol *proposal*, not a support list. A valid
/// but unsupported proposal may receive our actually implemented legacy
/// revision as a counter-offer; aliases such as "latest" are not versions.
pub fn valid_version_proposal(version: &str) -> bool {
    let b = version.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, v)| i == 4 || i == 7 || v.is_ascii_digit())
    {
        return false;
    }
    // The ASCII/length check above makes these fixed offsets safe.
    let year = version[..4].parse::<u16>().unwrap_or(0);
    let month = version[5..7].parse::<u8>().unwrap_or(0);
    let day = version[8..].parse::<u8>().unwrap_or(0);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year != 0 && (1..=last).contains(&day)
}

const MAX_SESSIONS: usize = 32;
const MAX_SESSIONS_PER_CLIENT: usize = 8;
const MAX_TOOL_NAME: usize = 128;
const MAX_IDLE: Duration = Duration::from_secs(30 * 60);

pub struct RpcReply {
    pub status: u16,
    pub session_id: Option<String>,
    pub body: Option<Value>,
}

struct Session {
    client: ClientId,
    id: String,
    ready: bool,
    touched: Instant,
}

#[derive(Default)]
pub struct LocalRpc {
    sessions: Vec<Session>,
}

fn response(status: u16, body: Option<Value>) -> RpcReply {
    RpcReply {
        status,
        body,
        session_id: None,
    }
}

fn error(id: Value, code: i32, message: &str) -> RpcReply {
    response(
        200,
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})),
    )
}

fn result(id: Value, value: Value) -> RpcReply {
    response(200, Some(json!({"jsonrpc":"2.0","id":id,"result":value})))
}

impl LocalRpc {
    pub fn handle(
        &mut self,
        client: ClientId,
        session: Option<&str>,
        value: Value,
        now: Instant,
        tools: &Value,
        dispatch: impl FnOnce(&str, Value) -> Value,
    ) -> RpcReply {
        self.prune(now);
        let method = value.get("method").and_then(Value::as_str);
        let id = value.get("id").cloned().unwrap_or(Value::Null);
        let notification = value.get("id").is_none();
        let invalid_id =
            !notification && !(id.is_number() || id.as_str().is_some_and(|s| s.len() <= 128));
        let Some(method) = method.filter(|m| !m.is_empty() && m.len() <= 128) else {
            return error(Value::Null, -32600, "Invalid request");
        };
        if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || invalid_id
            || value.get("params").is_some_and(|p| !p.is_object())
        {
            return error(Value::Null, -32600, "Invalid request");
        }
        if method == "initialize" {
            if notification || session.is_some() {
                return error(id, -32600, "Invalid initialization");
            }
            let p = &value["params"];
            if !p["protocolVersion"]
                .as_str()
                .is_some_and(valid_version_proposal)
                || !p["capabilities"].is_object()
                || !p["clientInfo"]["name"].is_string()
                || !p["clientInfo"]["version"].is_string()
            {
                return error(id, -32602, "Invalid initialize parameters");
            }
            if self.sessions.len() >= MAX_SESSIONS
                || self.sessions.iter().filter(|s| s.client == client).count()
                    >= MAX_SESSIONS_PER_CLIENT
            {
                return response(429, None);
            }
            let mut bytes = [0u8; 32];
            if getrandom::fill(&mut bytes).is_err() {
                return response(503, None);
            }
            use std::fmt::Write as _;
            let mut key = String::with_capacity(64);
            for byte in bytes {
                let _ = write!(key, "{byte:02x}");
            }
            if self.sessions.iter().any(|s| s.id == key) {
                return response(503, None);
            }
            self.sessions.push(Session {
                client,
                id: key.clone(),
                ready: false,
                touched: now,
            });
            let mut reply = result(
                id,
                json!({
                    "protocolVersion":VERSION,
                    "capabilities":{"tools":{}},
                    "serverInfo":{"name":"janus","version":env!("CARGO_PKG_VERSION")}
                }),
            );
            reply.session_id = Some(key);
            return reply;
        }
        let Some(session) = session else {
            return response(400, None);
        };
        let Some(state) = self
            .sessions
            .iter_mut()
            .find(|s| s.client == client && s.id == session)
        else {
            return response(404, None);
        };
        state.touched = now;
        if notification {
            if method == "notifications/initialized" {
                state.ready = true;
            }
            return response(202, None);
        }
        if method == "ping" {
            return result(id, json!({}));
        }
        if !state.ready {
            return error(id, -32002, "Session is not initialized");
        }
        match method {
            "tools/list" => result(id, json!({"tools":tools})),
            "tools/call" => {
                let p = &value["params"];
                let Some(name) = p["name"].as_str().filter(|n| {
                    !n.is_empty()
                        && n.len() <= MAX_TOOL_NAME
                        && n.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                }) else {
                    return error(id, -32602, "Invalid tool name");
                };
                if !tools
                    .as_array()
                    .is_some_and(|a| a.iter().any(|t| t["name"].as_str() == Some(name)))
                {
                    return error(id, -32602, "Unknown tool");
                }
                let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return error(id, -32602, "Invalid tool arguments");
                }
                result(id, dispatch(name, args))
            }
            _ => error(id, -32601, "Method not found"),
        }
    }

    pub fn has_client_sessions(&self, client: ClientId) -> bool {
        self.sessions.iter().any(|s| s.client == client)
    }

    pub fn revoke_client(&mut self, client: ClientId) {
        self.sessions.retain(|s| s.client != client);
    }

    pub fn delete(&mut self, client: ClientId, session: &str, now: Instant) -> u16 {
        self.prune(now);
        let before = self.sessions.len();
        self.sessions
            .retain(|s| s.client != client || s.id != session);
        if self.sessions.len() == before {
            404
        } else {
            204
        }
    }

    fn prune(&mut self, now: Instant) {
        self.sessions
            .retain(|s| now.saturating_duration_since(s.touched) < MAX_IDLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_local_auth::LocalAuth;

    #[test]
    fn calendar_version_proposal_is_not_support_or_arbitrary_alias() {
        for version in [
            "2024-11-05",
            "2025-03-26",
            "2025-06-18",
            VERSION,
            "2026-07-28",
            "2000-02-29",
        ] {
            assert!(valid_version_proposal(version), "{version}");
        }
        for version in [
            "",
            "latest",
            "2025-1-01",
            "2025-11-25 ",
            "2025-02-29",
            "1900-02-29",
            "0000-01-01",
            "2025-13-01",
            "2025-00-01",
            "2025-04-31",
            "2025-03-00",
            "２０２５-11-25",
        ] {
            assert!(!valid_version_proposal(version), "{version}");
        }
    }

    #[test]
    fn one_client_cannot_exhaust_global_session_capacity() {
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let (client, _) = auth.issue(now).unwrap();
        let (other, _) = auth.issue(now).unwrap();
        let mut rpc = LocalRpc::default();
        let init = || {
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
            }})
        };
        let mut sessions = Vec::new();
        for _ in 0..8 {
            let reply = rpc.handle(client, None, init(), now, &json!([]), |_, _| unreachable!());
            assert_eq!(reply.status, 200);
            sessions.push(reply.session_id.unwrap());
        }
        let excess = rpc.handle(client, None, init(), now, &json!([]), |_, _| unreachable!());
        assert_eq!(excess.status, 429);
        let second = rpc.handle(other, None, init(), now, &json!([]), |_, _| unreachable!());
        assert_eq!(second.status, 200);
        assert_eq!(rpc.delete(other, &sessions[0], now), 404);
        assert_eq!(rpc.delete(client, &sessions[0], now), 204);
        assert_eq!(
            rpc.handle(client, None, init(), now, &json!([]), |_, _| unreachable!())
                .status,
            200
        );

        let before_idle = now + MAX_IDLE - Duration::from_millis(1);
        let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
        assert_eq!(
            rpc.handle(
                client,
                Some(&sessions[1]),
                ping.clone(),
                before_idle,
                &json!([]),
                |_, _| unreachable!()
            )
            .status,
            200
        );
        let after_idle = now + MAX_IDLE;
        assert_eq!(
            rpc.handle(
                client,
                Some(&sessions[2]),
                ping.clone(),
                after_idle,
                &json!([]),
                |_, _| unreachable!()
            )
            .status,
            404
        );
        assert_eq!(
            rpc.handle(
                client,
                Some(&sessions[1]),
                ping.clone(),
                after_idle,
                &json!([]),
                |_, _| unreachable!()
            )
            .status,
            200
        );
        rpc.revoke_client(client);
        assert_eq!(
            rpc.handle(
                client,
                Some(&sessions[1]),
                ping,
                after_idle,
                &json!([]),
                |_, _| unreachable!()
            )
            .status,
            404
        );
    }
    #[test]
    fn initialize_authorized_owner_and_allow_only_registered_tools() {
        let mut auth = LocalAuth::default();
        let now = Instant::now();
        let (client, _) = auth.issue(now).unwrap();
        let (other, _) = auth.issue(now).unwrap();
        let mut rpc = LocalRpc::default();
        let tools = json!([{"name":"serial_status"}]);
        let init = rpc.handle(client, None, serde_json::from_slice(br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#).unwrap(), now, &tools, |_,_| unreachable!());
        assert_eq!(init.status, 200);
        let session = init.session_id.as_deref();
        let call =
            br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"serial_status"}}"#;
        assert_eq!(
            rpc.handle(
                other,
                session,
                serde_json::from_slice(call).unwrap(),
                now,
                &tools,
                |_, _| unreachable!()
            )
            .status,
            404
        );
        assert_eq!(
            rpc.handle(
                client,
                session,
                serde_json::from_slice(call).unwrap(),
                now,
                &tools,
                |_, _| unreachable!()
            )
            .body
            .unwrap()["error"]["code"],
            -32002
        );
        let note = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert_eq!(
            rpc.handle(
                client,
                session,
                serde_json::from_slice(note).unwrap(),
                now,
                &tools,
                |_, _| unreachable!()
            )
            .status,
            202
        );
        let unknown =
            br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"unknown"}}"#;
        assert_eq!(
            rpc.handle(
                client,
                session,
                serde_json::from_slice(unknown).unwrap(),
                now,
                &tools,
                |_, _| unreachable!()
            )
            .body
            .unwrap()["error"]["code"],
            -32602
        );
        let reply = rpc.handle(
            client,
            session,
            serde_json::from_slice(call).unwrap(),
            now,
            &tools,
            |name, args| json!({"echo":name,"args":args}),
        );
        assert_eq!(reply.body.unwrap()["result"]["echo"], "serial_status");
        assert_eq!(rpc.delete(other, session.unwrap(), now), 404);
        assert_eq!(rpc.delete(client, session.unwrap(), now), 204);
    }
}
