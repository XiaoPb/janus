use crate::mcp_local_auth::{ClientToken, IssueError, LocalAuth};
use std::{num::NonZeroU16, time::Instant};

/// Clipboard configurations for a local MCP client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalMcpClient {
    Codex,
    ClaudeCode,
    VsCode,
}

impl LocalMcpClient {
    /// Use only for an explicit local copy action. The result contains a
    /// new credential: write it to the clipboard, not the UI or diagnostics.
    pub fn issue_configuration(
        self,
        auth: &mut LocalAuth,
        port: NonZeroU16,
        now: Instant,
    ) -> Result<String, IssueError> {
        let (_, token) = auth.issue(now)?;
        Ok(self.configuration(port, &token))
    }

    fn configuration(self, port: NonZeroU16, token: &ClientToken) -> String {
        let url = format!("http://127.0.0.1:{port}/mcp");
        let authorization = format!("Bearer {}", token.expose());
        match self {
            Self::Codex => format!(
                "[mcp_servers.janus]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{authorization}\" }}\n"
            ),
            Self::ClaudeCode => serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "janus": { "type": "http", "url": url, "headers": { "Authorization": authorization } }
                }
            }))
            .expect("fixed JSON template"),
            Self::VsCode => serde_json::to_string_pretty(&serde_json::json!({
                "servers": {
                    "janus": { "type": "http", "url": url, "headers": { "Authorization": authorization } }
                }
            }))
            .expect("fixed JSON template"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_local_auth::{Decision, MAX_CLIENTS};
    use std::{collections::HashSet, time::Duration};

    fn authorization(client: LocalMcpClient, config: &str, port: NonZeroU16) -> String {
        let url = format!("http://127.0.0.1:{port}/mcp");
        match client {
            LocalMcpClient::Codex => {
                assert!(config.starts_with(&format!("[mcp_servers.janus]\nurl = \"{url}\"\n")));
                let header = config.lines().nth(2).unwrap();
                assert!(config.contains("http_headers = { Authorization = \"Bearer "));
                header
                    .strip_prefix("http_headers = { Authorization = \"")
                    .and_then(|header| header.strip_suffix("\" }"))
                    .unwrap()
                    .to_owned()
            }
            _ => {
                let json: serde_json::Value = serde_json::from_str(config).unwrap();
                let group = if client == LocalMcpClient::ClaudeCode {
                    "mcpServers"
                } else {
                    "servers"
                };
                let entry = &json[group]["janus"];
                assert_eq!(entry["url"], url);
                assert_eq!(entry["type"], "http");
                assert!(json.get("inputs").is_none());
                entry["headers"]["Authorization"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
        }
    }

    #[test]
    fn templates_pin_local_endpoint_and_copy_fresh_tokens_requiring_trust() {
        let port = NonZeroU16::new(34567).unwrap();
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let mut unique = HashSet::new();
        for client in [
            LocalMcpClient::Codex,
            LocalMcpClient::ClaudeCode,
            LocalMcpClient::VsCode,
        ] {
            for _ in 0..2 {
                let config = client.issue_configuration(&mut auth, port, now).unwrap();
                let header = authorization(client, &config, port);
                assert_eq!(header.len(), "Bearer ".len() + 64);
                assert!(unique.insert(header.clone()), "copied token was reused");
                let Decision::FirstUse(id) = auth.authorize(&header, now) else {
                    panic!("copied token must be a valid, untrusted invitation");
                };
                assert_eq!(auth.authorize(&header, now), Decision::AwaitingApproval);
                assert!(auth.approve(id, now));
                assert_eq!(auth.authorize(&header, now), Decision::Trusted(id));
                assert!(auth.revoke(id));
                assert_eq!(auth.authorize(&header, now), Decision::Denied);
            }
        }
    }

    #[test]
    fn expired_copies_and_issuance_limit_preserve_authorization_boundaries() {
        let port = NonZeroU16::new(34567).unwrap();
        let now = Instant::now();
        let client = LocalMcpClient::Codex;
        let mut auth = LocalAuth::default();
        let mut last = String::new();
        for _ in 0..MAX_CLIENTS {
            last = client.issue_configuration(&mut auth, port, now).unwrap();
        }
        assert!(matches!(
            client.issue_configuration(&mut auth, port, now),
            Err(IssueError::Limit)
        ));
        let later = now + Duration::from_secs(120);
        assert_eq!(
            auth.authorize(&authorization(client, &last, port), later),
            Decision::Denied
        );
        assert!(client.issue_configuration(&mut auth, port, later).is_ok());
    }

    #[tokio::test]
    async fn copied_config_authenticates_on_real_loopback_http_after_approval() {
        use crate::mcp_local_http::{Listener, Reply};
        use crate::mcp_local_rpc::LocalRpc;
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = Listener::bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = NonZeroU16::new(addr.port()).unwrap();
        let auth = Arc::new(Mutex::new(LocalAuth::default()));
        let pending = Arc::new(Mutex::new(None));
        let (stop, done) = tokio::sync::oneshot::channel();
        let rpc = Mutex::new(LocalRpc::default());
        let auth_on_request = auth.clone();
        let pending_on_request = pending.clone();
        let task = tokio::spawn(listener.serve(
            move |token| {
                match auth_on_request
                    .lock()
                    .unwrap()
                    .authorize(&format!("Bearer {token}"), Instant::now())
                {
                    Decision::FirstUse(id) => {
                        *pending_on_request.lock().unwrap() = Some(id);
                        None
                    }
                    Decision::Trusted(id) => Some(id),
                    _ => None,
                }
            },
            move |client, call| {
                let result = rpc.lock().unwrap().handle(
                    client,
                    call.session_id.as_deref(),
                    call.body,
                    Instant::now(),
                    &serde_json::json!([]),
                    |_, _| unreachable!(),
                );
                std::future::ready(Ok(Reply {
                    body: result.body,
                    session_id: result.session_id,
                }))
            },
            done,
        ));
        let request = |header: String| async move {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"loopback-test","version":"1"}}}"#;
            let wire = format!(
                "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {header}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let mut peer = tokio::net::TcpStream::connect(addr).await.unwrap();
            peer.write_all(wire.as_bytes()).await.unwrap();
            let mut response = String::new();
            tokio::time::timeout(Duration::from_secs(3), peer.read_to_string(&mut response))
                .await
                .unwrap()
                .unwrap();
            response
        };
        for client in [
            LocalMcpClient::Codex,
            LocalMcpClient::ClaudeCode,
            LocalMcpClient::VsCode,
        ] {
            let config = client
                .issue_configuration(&mut auth.lock().unwrap(), port, Instant::now())
                .unwrap();
            let header = authorization(client, &config, port);
            assert!(request(header.clone()).await.starts_with("HTTP/1.1 401"));
            let id = pending.lock().unwrap().take().unwrap();
            assert!(auth.lock().unwrap().approve(id, Instant::now()));
            let response = request(header.clone()).await;
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(
                response
                    .lines()
                    .any(|line| line.starts_with("mcp-session-id: "))
            );
            assert!(response.contains(r#""protocolVersion":"2025-11-25""#));
            assert!(auth.lock().unwrap().revoke(id));
            assert!(request(header).await.starts_with("HTTP/1.1 401"));
        }
        stop.send(()).unwrap();
        task.await.unwrap().unwrap();
    }
}
