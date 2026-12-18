# Janus MCP tool reference

## Access and permission levels

Start **Settings → MCP** in the running Janus desktop app. The listener is off by default; it uses Streamable HTTP at `http://127.0.0.1:37387/mcp`, not stdio. It rejects external and browser-origin traffic. Only the current process holds trust grants and credentials. The MCP client may send tool results to its model provider; grant only the data you intend to share.

| Level | Capabilities |
| --- | --- |
| Trusted only (default on start) | Pair the client; no device tools are available. |
| Read only | List granted devices, see status and read received data. |
| Device debugging | Read-only capabilities plus send data and open or close locally approved connection profiles. |
| Advanced | Device debugging capabilities plus reading UART modem inputs and changing UART DTR/RTS. |
| Custom | Choose capabilities individually; the tool list reflects the enabled switches. |

A level never grants a target. Select the trusted client and its devices/routes or connection profiles in Janus. Changing or revoking access blocks later calls; a command already handed to a device cannot be recalled. Refresh the client tool list or reconnect after changing levels.

## Connect an AI client

The status card reports the number of trusted clients, not the number of sockets or connected devices. Copy setup instructions for an assistant, or copy the endpoint and a template for manual setup. The copied text never includes the token.

1. Start the listener, pick the required level, and copy the client template in Janus. Merge it with the existing client configuration without replacing unrelated servers.
2. Generate a new client token. Supply it to Codex or Claude Code through the client process's `JANUS_MCP_TOKEN` environment variable, or to VS Code through its password-style input. Never paste the actual token into a chat, repository, shared configuration, command-line argument, or log. A fresh invitation expires after two minutes if not approved.
3. Start or reload the client. The first attempt is rejected pending the trust prompt in Janus; approve it there and reconnect. Choose the corresponding client in Janus and grant only the targets it needs.
4. Stop local MCP or revoke all tokens to end access. Trust is not persisted across service starts. On Windows, a successful minimize-to-tray keeps existing trusted sessions alive; reopen the UI before inviting a new client. If Windows cannot register the tray icon, the window stays visible.

| Client | Merge the copied configuration into |
| --- | --- |
| Codex | `[mcp_servers.janus]` in the Codex TOML configuration. The entry uses `url` and `bearer_token_env_var`. |
| Claude Code | The `janus` entry under `mcpServers` in the relevant MCP JSON configuration. The entry uses `type: "http"` and an Authorization header referencing the environment variable. |
| VS Code | The `janus` entry under `servers` and the matching password-style entry under `inputs` in the MCP JSON configuration. |

## Tools and arguments

Each argument list below describes a JSON object. No unknown fields are allowed. A `device` is a positive integer from `devices_list`. It is optional only when the client has exactly one granted route. A `profile` is a positive integer from `connection_profiles`; it is not a device handle. Handles are local to the client and invalidated by revocation, regrant or device reconnection. Every transport tool must match the selected handle's transport.

| Tool | Capability | Arguments | Result |
| --- | --- | --- | --- |
| `devices_list` | Any device capability | `{}` | `devices` array of the caller’s live grants: `device`, `name`, `transport`, `status`, `owned`. |
| `connection_profiles` | Manage connections | `{}` | `profiles` array: `profile`, `name`, `transport`, `status` (`available`, `connecting`, `connected`), `device` (number or null). |
| `connection_open` | Manage connections | `{profile}` | `status: "connecting"` (or the already connected handle). |
| `connection_poll` | Manage connections | `{profile}` | `status: "connecting"` or `status: "connected"` with `device`. |
| `connection_close` | Manage connections | `{profile}` | Cancels a pending connection or closes the client-owned session; returns `status: "disconnected"`. |
| `uart_status`, `tcp_status` | Receive and status | `{device?}` | `rx_bytes`, `tx_bytes` for the live stream. |
| `ble_status`, `mqtt_status` | Receive and status | `{device?}` | `cached_bytes` for the granted receive route. |
| `uart_read`, `tcp_read` | Receive and status | `{device?}` | `hex`: up to the latest 2,048 received bytes after the grant; reading does not consume them. |
| `ble_read`, `mqtt_read` | Receive and status | `{device?}` | `hex`: the latest matching complete packet, at most 2,048 bytes, or an empty string. Oversized packets are not truncated or returned. |
| `uart_send`, `tcp_send`, `ble_send`, `mqtt_send` | Send data | `{hex, device?}` | `queued` request ID. Use 2–4,096 hex digits, even length, with no spaces or prefix. |
| `uart_get_lines` | Serial line control | `{device?}` | `queued` request ID; poll for CTS, DSR, DCD, RI. |
| `uart_set_line` | Serial line control | `{line, level, device?}` | `queued` request ID. `line` is `"dtr"` or `"rts"`; `level` is a boolean. |
| `uart_poll` | Send data or Serial line control | `{id, device?}` | `status` is `pending`, `completed`, or `failed`; `lines` is null or an object with `cts`, `dsr`, `dcd`, `ri`. |
| `tcp_poll`, `ble_poll`, `mqtt_poll` | Send data | `{id, device?}` | Same receipt format, with `lines: null`. |

Tool success is wrapped in MCP `content`; the text item contains JSON. A tool failure sets `isError` and returns an explanatory text item. Poll with the original client, handle and nonnegative integer request ID; receipts expire after 30 seconds and are bounded to 32 per route. Completion confirms local operation, not a device-level response.

## Route and connection limits

- **UART:** grant one live stream or approve a local UART configuration. Changing DTR or RTS can affect hardware; only enable Advanced when necessary.
- **TCP:** grant a client stream, one accepted server peer, or an RFC 2217 client data stream. An accepted peer does not grant its listener or other peers. Approved TCP and RFC 2217 client profiles can open without a prior connection. For RFC 2217, prepare the draft in Janus’s TCP/RFC 2217 page and approve it in MCP settings. Use `tcp_*` for data only; remote serial control and server administration are not exposed.
- **BLE (Windows):** grant exact RX/TX characteristic paths for a live connection, or approve a profile from Janus’s discovery cache. First scan in Janus and explicitly select both RX and TX characteristic UUIDs. Approval freezes the native device identity and requested UUIDs. On open, Janus resolves the full service/characteristic paths and prefers write with response when supported, otherwise write without response. The receive tool returns only the latest complete packet on the granted RX path. MCP does not autonomously scan.
- **MQTT:** grant a confirmed exact RX subscription and configured exact TX topic. No wildcards, subscription management, retained publishing or active opening; publishing uses QoS 0.
- Each client can hold up to eight live grants and eight approved profiles. Approved UART, TCP client, RFC 2217 client and Windows BLE profiles are inert until opened. A pending open has a 15-second budget; an owned connection lease lasts at most 24 hours. Closing by profile cannot close sessions manually opened in Janus. Revoking a profile, disabling connection management or stopping service retires its owned connections.
- Protocol binding/decoding and protocol commands, MCP automation, plot access, factory and OTA are not in this catalog. The MCP endpoint exposes neither generic OS commands nor arbitrary files or device endpoints.

## Local test and troubleshooting

Use an isolated local TCP echo server or explicitly approved virtual serial pair, not a production device. With the Device debugging level and a locally approved profile, call `connection_profiles`, `connection_open` and `connection_poll`. Using the returned handle, send only a fixture payload such as `{"device":1,"hex":"50494e47"}` via `tcp_send` (replace 1 with the returned handle). Poll the receipt and call `tcp_read` to look for the echo. Close the fixture using the original profile handle.

| Symptom | Action |
| --- | --- |
| Connection refused | Open Janus and start Local MCP. Check that the client uses the exact loopback URL above. |
| Unauthorized on first use | Approve the new client in the visible Janus window and reconnect. If denied or expired, issue a fresh token. |
| No tools or unknown tool | Check the current level/switches and refresh the tool list. |
| Unauthorized or stale device/profile | Confirm the calling client's grants; list the current handles again and specify the correct one. |
| Request not found or empty receive data | Poll promptly with the same client and handle; verify the actual route and whether data arrived after the grant. |
| Opening hangs or fails | Poll within 15 seconds; check endpoint availability, port ownership and the locally approved profile. |
