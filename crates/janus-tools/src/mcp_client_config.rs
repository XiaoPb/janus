use std::num::NonZeroU16;

/// Templates for a local MCP client, with no actual bearer token in the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalMcpClient {
    Codex,
    ClaudeCode,
    VsCode,
}

impl LocalMcpClient {
    /// The caller passes the effective bound port, never an arbitrary URL.
    pub fn configuration(self, port: NonZeroU16) -> String {
        let url = format!("http://127.0.0.1:{port}/mcp");
        match self {
            Self::Codex => format!(
                "[mcp_servers.janus]\nurl = \"{url}\"\nbearer_token_env_var = \"JANUS_MCP_TOKEN\"\n"
            ),
            Self::ClaudeCode => serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "janus": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": "Bearer ${JANUS_MCP_TOKEN}" }
                    }
                }
            }))
            .expect("fixed JSON template"),
            Self::VsCode => serde_json::to_string_pretty(&serde_json::json!({
                "inputs": [{
                    "type": "promptString",
                    "id": "janus-mcp-token",
                    "description": "Janus MCP token",
                    "password": true
                }],
                "servers": {
                    "janus": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": "Bearer ${input:janus-mcp-token}" }
                    }
                }
            }))
            .expect("fixed JSON template"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_pin_local_endpoint_and_reference_secrets() {
        let port = NonZeroU16::new(34567).unwrap();
        let codex = LocalMcpClient::Codex.configuration(port);
        assert!(codex.contains("url = \"http://127.0.0.1:34567/mcp\""));
        assert!(codex.contains("bearer_token_env_var = \"JANUS_MCP_TOKEN\""));
        for (client, group, token) in [
            (
                LocalMcpClient::ClaudeCode,
                "mcpServers",
                "Bearer ${JANUS_MCP_TOKEN}",
            ),
            (
                LocalMcpClient::VsCode,
                "servers",
                "Bearer ${input:janus-mcp-token}",
            ),
        ] {
            let text = client.configuration(port);
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            let entry = &json[group]["janus"];
            assert_eq!(entry["url"], "http://127.0.0.1:34567/mcp");
            assert_eq!(entry["headers"]["Authorization"], token);
            if client == LocalMcpClient::VsCode {
                assert_eq!(json["inputs"][0]["password"], true);
            }
        }
    }
}
