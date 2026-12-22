# Janus MCP tool reference

## Access and permission levels

Start **Settings → MCP** in the running Janus desktop app. The listener is off on first use and restores its last on/off setting on restart; it uses Streamable HTTP at `http://127.0.0.1:37387/mcp`, not stdio. It rejects external and browser-origin traffic. Janus saves only token verifiers, trust dates and permission settings in the local user profile. It does not save live device sessions or MQTT credentials for MCP. The MCP client may send tool results to its model provider; grant only the data you intend to share.

| Level | Capabilities |
| --- | --- |
| Trusted only (initial default) | Pair the client; no device tools are available. |
| Read only | List granted devices, see status and read received data. |
| Device debugging | Read-only capabilities plus send data and open or close locally approved connection profiles. |
| Advanced | Device debugging capabilities plus reading UART modem inputs and changing UART DTR/RTS. |
| Custom | Choose capabilities individually; the tool list reflects the enabled switches. |

An access level limits what clients may do. Enable capabilities separately for each trusted client. Changing or revoking access blocks later calls; a command already handed to a device cannot be recalled. Refresh the client tool list or reconnect after changing levels.

## Connect an AI client

The status card counts trusted clients. Copy instructions and Copy endpoint do not include tokens. Clicking Codex, Claude Code, or VS Code instead issues a fresh token for that configuration, puts it in the Authorization header, and copies the result to the local clipboard. There is no separate token-generation step. Each click makes a separate invitation without revoking trusted clients.

1. Enable MCP, select an access level, and click the client button. Merge the result into the client's local personal configuration. Preserve unrelated servers and remove old authentication fields from the same Janus entry.
2. Start or reload the client and approve first use in Janus within two minutes, then reconnect. If the invitation expires, copy a fresh configuration to replace it. Select the client and enable only the capabilities it needs.
3. The copied configuration contains a plaintext token. Do not paste it into chats, command lines, logs, shared settings, or repositories. The separate token button is for manual configuration; copied instructions remain token-free.
4. A trusted token works across restarts. After 15 days from the last approval, the next request is blocked until you confirm renewal in Janus. Renewal keeps the same token and permissions for another 15 days; declining does not renew it. The client may need to retry or reconnect after approval.
5. Switching MCP off pauses access without deleting trusted clients. Revoke this client token or Revoke all client tokens permanently removes access for the affected tokens. On Windows, minimizing to the tray keeps the listener running; restore the window to approve a first-time request or renewal. Restarting never reopens devices automatically.

| Client | Merge the copied configuration into |
| --- | --- |
| Codex | `[mcp_servers.janus]` in the local personal TOML; `http_headers.Authorization` carries the token. |
| Claude Code | `mcpServers.janus` in the local personal MCP JSON; `headers.Authorization` carries the token. |
| VS Code | `servers.janus` in the user-level MCP JSON; `headers.Authorization` carries the token. |

![Local MCP settings](../images/mcp.jpg)

*Choose the access level under Local MCP before connecting a client; do not share the invitation token.*

## Direct discovery and connections

Under the selected trusted client, enable **Direct discovery and connections**. The global Manage connections switch is still required. Discovery, opening, and direct read/send/line control are separate. When enabled, a capability does not require ticking individual ports or hosts. The settings page does not have a per-device approval list; use the enabled capability to open a new connection. RFC 2217 uses the TCP switch and accepts an IP address or localhost.

- Serial: discover local ports, then choose one exact port and optional settings (115200, 8N1 by default).
- BLE (Windows native): scan, poll results, and optionally run GATT inspection for one result. Inspection does not subscribe or write. Open with exact RX/TX characteristic UUIDs or leave both blank for one unambiguous route. Scan results expire after 60 seconds; an inspection result is available for one read.
- TCP/RFC 2217/MQTT: loopback and private addresses by default. Public access needs the separate public-network capability. DNS results are filtered before dialing; TLS still authenticates the original host. Direct public MQTT requires TLS/WSS. MQTT TCP/WS accepts an explicit broker and a single optional WebSocket path; TLS/WSS uses a unique local saved profile for the CA and TLS identity. Choose at least one exact RX or TX topic. TX and RX require their corresponding direct permissions. A new RX connection is not available before a positive SUBACK.
- For authenticated MQTT, select the saved TLS/WSS profile in the MQTT editor, fill the masked credential fields, then click **Grant current MQTT credentials** for the chosen MCP client. Call mqtt_open with profile_name and authenticated=true. Credentials stay in Janus memory, are scoped to that profile and never returned by MCP. Revoking the grant retires connections using it.
- For every direct open, poll with the returned profile handle. On success, use the device handle with the existing data tools. Close with connection_close. Removing a capability retires only the relevant client-owned connections; bytes already submitted cannot be recalled. Agent-created profiles are not saved.

## Tools and arguments

Each argument list below describes a JSON object. No unknown fields are allowed. A `device` is a positive integer from `devices_list`. It is optional only when the client has exactly one granted route. A `profile` is a positive integer from `connection_profiles`; it is not a device handle. Handles are local to the client and invalidated by revocation, regrant or device reconnection. Every transport tool must match the selected handle's transport.

| Tool | Capability | Arguments | Result |
| --- | --- | --- | --- |
| `uart_discover` | Serial discovery | `{}` | Local port names, manufacturer and product. |
| `uart_open` | Open serial | `{port, baud_rate?, data_bits?, parity?, stop_bits?}` | Pending profile. |
| `ble_scan` | Scan BLE | `{seconds?}` | Scan ID, range 1–20 seconds. |
| `ble_scan_results` | Scan BLE | `{scan}` | Status or peer IDs, display names, MAC if available, RSSI. |
| `ble_inspect` | Connect BLE | `{scan, peer}` | GATT inspection ID. |
| `ble_inspect_result` | Connect BLE | `{inspection}` | Service and characteristic UUIDs and properties. |
| `ble_open` | Connect BLE | `{scan, peer, rx_uuid?, tx_uuid?}` | Pending profile. |
| `ble_characteristics` | Connect BLE | `{device}` | Characteristics of an owned live BLE connection. |
| `tcp_open` | Connect TCP | `{host, port}` | Pending profile. |
| `rfc2217_open` | Connect TCP | `{host, port, baud_rate?, data_bits?, parity?, stop_bits?}` | Pending RFC 2217 client profile (data tools use tcp_*). |
| `mqtt_subscribe`, `mqtt_unsubscribe` | Connect MQTT + read direct connections | `{device}` | Enable or disable the exact RX subscription declared in `mqtt_open`; returns a `queued` request when a broker round trip is needed. |
| `mqtt_subscription_status` | Connect MQTT + read direct connections | `{device, id?}` | Local `active`, last confirmed `broker_subscribed` and `granted_qos`; the queued ID reports `pending`, `completed` or `failed`. |
| `mqtt_open` | Connect MQTT | `{host?, port?, version?, ws_path?, profile_name?, rx_topic?, tx_topic?, authenticated?, subscription?}` | Pending profile; specify a host and port or saved profile, not both. |
| `protocol_catalog` | Bind and read protocols | `{}` | Decoder IDs and rule requirements. |
| `protocol_bind` | Bind and read protocols | `{device, protocol, topic?, rule?}` | Bind a decoder and return its generation and initial cursor. |
| `protocol_unbind` | Bind and read protocols | `{device, generation}` | Detach this client's decoder only. |
| `protocol_status` | Bind and read protocols | `{device}` | Decoder generation, history counts and errors. |
| `protocol_read` | Bind and read protocols | `{device, generation, after?, limit?}` | Read up to eight decoded records; explicit cursor expiry. |
| `protocol_commands` | Protocol query | `{device, generation}` | Read-only commands supported by this binding. |
| `protocol_query` | Protocol query | `{device, generation, command, kind?, address?, count?}` | Submit a typed read-only query; returns a request ID. |
| `protocol_poll` | Protocol query | `{device, generation, request}` | Read only the submitting client's matching reply or status. |
| `automation_start_timer` | Run device automation | `{device, hex, every_ms, count, immediate?}` | Periodic send: 10–60000 ms, 1–100 sends, under 10 minutes total. |
| `automation_run_sequence` | Run device automation | `{device, steps}` | Up to 32 steps: `{kind:"send",hex}`, `{kind:"wait",ms}`, or `{kind:"expect",mode,pattern,timeout_ms}`. |
| `automation_start_reply` | Run device automation | `{device, rules, duration_ms}` | Match authorized RX only. Up to eight `{mode,pattern,hex,limit,cooldown_ms?,delay_ms?}` rules, up to 10 minutes. |
| `automation_status` | Run device automation | `{device, run}` | Read your run status and write/match counters on the original device. |
| `automation_stop` | Run device automation | `{device, run}` | Stop this run; already admitted transport writes may settle. |
| `devices_list` | Any device capability | `{}` | `devices` array of the caller’s live grants: `device`, `name`, `transport`, `status`, `owned`. |
| `connection_profiles` | Manage connections | `{}` | `profiles` array: `profile`, `name`, `transport`, `status` (`available`, `connecting`, `connected`), `device` (number or null). |
| `connection_open` | Manage connections | `{profile}` | `status: "connecting"` (or the already connected handle). |
| `connection_poll` | Manage connections | `{profile}` | `status: "connecting"` or `status: "connected"` with `device`. |
| `connection_close` | Manage connections | `{profile}` | Cancels a pending connection or closes the client-owned session; returns `status: "disconnected"`. |
| `uart_status`, `tcp_status` | Receive and status | `{device?}` | `rx_bytes`, `tx_bytes` for the live stream. |
| `ble_status`, `mqtt_status` | Receive and status | `{device?}` | `cached_bytes` for the granted receive route. |
| `uart_read`, `tcp_read` | Receive and status | `{device?}` | `hex`: up to the latest 2,048 received bytes after the grant; reading does not consume them. |
| `ble_read`, `mqtt_read` | Receive and status | `{device?}` | `hex`: the latest matching complete packet, at most 2,048 bytes, or an empty string. Oversized packets are not truncated or returned. |
| `uart_send`, `tcp_send`, `ble_send` | Send data | `{hex, device?}` | `queued` request ID. Use 2–4,096 hex digits, even length, with no spaces or prefix. |
| `uart_get_lines` | Serial line control | `{device?}` | `queued` request ID; poll for CTS, DSR, DCD, RI. |
| `uart_set_line` | Serial line control | `{line, level, device?}` | `queued` request ID. `line` is `"dtr"` or `"rts"`; `level` is a boolean. |
| `uart_poll` | Send data or Serial line control | `{id, device?}` | `status` is `pending`, `completed`, or `failed`; `lines` is null or an object with `cts`, `dsr`, `dcd`, `ri`. |
| `mqtt_send` | Send data | `{hex, device?, qos?, retain?}` | Publishes to the configured exact TX topic. Explicit QoS or retain requires a client-owned connection. |
| `tcp_poll`, `ble_poll`, `mqtt_poll` | Send data | `{id, device?}` | Same receipt format, with `lines: null`. |

Tool success is wrapped in MCP `content`; the text item contains JSON. A tool failure sets `isError` and returns an explanatory text item. Poll with the original client, handle and nonnegative integer request ID; receipts expire after 30 seconds and are bounded to 32 per route. Completion confirms local operation, not a device-level response.

### Connected RTT sessions

Enable **Access connected RTT sessions** for the client, and enable receive and/or send as needed. Open a local J-Link bridge or USB Direct session in Janus first. MCP does not scan or take over a USB probe, or open, close, or rebind this session on the operator’s behalf.

| Tool | Arguments | Result |
| --- | --- | --- |
| `rtt_discover` | `{}` | Live RTT sessions opened in Janus and their write availability. |
| `rtt_attach` | `{session}` | This client's `device` handle, without reconnecting. |
| `rtt_status` | `{device}` | Byte counters. |
| `rtt_read` | `{device}` | Recent primary Up bytes after authorization, in HEX. |
| `rtt_send` | `{device, hex}` | Queue a write to the selected Down channel; denied for read-only sessions. |
| `rtt_poll` | `{device, id}` | Poll the write result; it is not a firmware acknowledgment. |

Extra Up monitors do not feed the MCP primary-channel buffer. Closing the local session or revoking RTT access invalidates its handle. Ordinary TCP permissions do not grant RTT access.

### Advanced MQTT

- On `mqtt_open`, use `subscription: {"qos":1}` with an exact `rx_topic` on MQTT 3.1.1 or 5. MQTT 5 also accepts `identifier` (1–268435455), `no_local`, `retain_as_published`, `retain_handling` (`always`, `new_only`, `never`), and up to 16 ordered `user_properties` entries of `{"name":"key","value":"value"}` (256 UTF-8 bytes per field; repeated names allowed).
- MQTT 5 also supports `subscription: {"shared_group":"workers","qos":1}` with `rx_topic:"sensor/in"`. Janus sends `$share/workers/sensor/in` to the broker, but read, decoder and automation use the exact underlying topic `sensor/in`. Wildcards and `no_local:true` on a shared subscription are rejected. Janus always opens a fresh, non-resuming MQTT client; a saved profile does not reuse the UI client ID or session.
- On a client-owned connection, `mqtt_send` accepts `qos:0|1|2` and `retain:true|false`. Defaults remain QoS 0 and non-retained. `mqtt_poll` reports local send completion for QoS 0 and waits for PUBACK/PUBCOMP for QoS 1/2. It does not confirm subscriber processing. Retained messages may outlive the Janus connection; use `retain:true` only when intended.

- To pause receive without reconnecting, call `mqtt_unsubscribe` on the client-owned device, then poll `mqtt_subscription_status` with its `queued` ID. The local cache and protocol binding are cleared immediately, and any receive-dependent automation stops. If the broker refuses, receive stays off until unsubscribe is retried successfully. `mqtt_subscribe` then restores the same saved filter and options after positive SUBACK. It never restores the old decoder, messages or automation. Neither tool accepts a new topic or options; use a new connection to change them.

### Protocol bindings

The protocol tools work on a UART, TCP/RFC 2217, BLE or MQTT connection opened by the caller. They do not take over a UI decoder or replay RX received before binding. A BLE binding keeps its negotiated RX/TX pair. Enable **Bind and read protocols** and the direct receive capability. Typed stream queries also require **Send read-only protocol queries** and the direct send capability.

For MQTT, `protocol_bind` requires the exact RX `topic` acknowledged by the broker. Example: `{"device":1,"topic":"sensor/in","protocol":"json-lines","rule":{"pointer":"/temperature","channel":"temperature"}}`. Each message is decoded independently; text needs no trailing newline, and binary data must contain complete protocol frames. Messages over 2 KiB are counted as `oversized` rather than truncated. Each topic handle keeps 24 decoded records. The decoder adds no subscriptions, never joins multiple messages, and cannot issue typed GH commands over MQTT.

For JSON Lines, set pointer (a JSON Pointer) and channel. For delimiter or regex rules, supply field entries with index/name and optional text=true. Column indices are zero-based and regex captures are one-based. For waveform regex set pattern; for binary waveform set layout and sync. Pass the returned generation to reads and queries. If the cursor expired, use oldest_after to resume explicitly. Only use command IDs from protocol_commands. Firmware/version and register queries for GH3220, and link/register queries for GH RPC, do not include register writes, start/stop or OTA. A transmitted query is not a matched device reply.

## Route and connection limits

- **UART:** grant one live stream or approve a local UART configuration. Changing DTR or RTS can affect hardware; only enable Advanced when necessary.
- **TCP:** grant a client stream, one accepted server peer, or an RFC 2217 client data stream. An accepted peer does not grant its listener or other peers. Approved TCP and RFC 2217 client profiles can open without a prior connection. For RFC 2217, prepare the draft in Janus’s TCP/RFC 2217 page and approve it in MCP settings. Use `tcp_*` for data only; remote serial control and server administration are not exposed.
- **BLE (Windows):** grant exact RX/TX characteristic paths for a live connection, or approve a profile from Janus’s discovery cache. First scan in Janus and explicitly select both RX and TX characteristic UUIDs. Approval freezes the native device identity and requested UUIDs. On open, Janus resolves the full service/characteristic paths and prefers write with response when supported, otherwise write without response. The receive tool returns only the latest complete packet on the granted RX path. MCP does not autonomously scan.
- **MQTT:** borrowed routes keep their confirmed exact RX and configured exact TX, with QoS 0 and no retained publishing. Client-owned routes support the advanced options above. Subscribe/unsubscribe only toggles the original receive filter; changing it requires a new connection.
- Each client can hold up to eight live handles. A pending open has a 15-second budget; an owned connection lease lasts at most 24 hours. Closing by profile cannot close sessions manually opened in Janus.
- Protocol binding/decoding and protocol commands, MCP automation, plot access, factory and OTA are not in this catalog. The MCP endpoint exposes neither generic OS commands nor arbitrary files or device endpoints.

## Local test and troubleshooting

Use an isolated local TCP echo server or explicitly approved virtual serial pair, not a production device. With the Device debugging level and a locally approved profile, call `connection_profiles`, `connection_open` and `connection_poll`. Using the returned handle, send only a fixture payload such as `{"device":1,"hex":"50494e47"}` via `tcp_send` (replace 1 with the returned handle). Poll the receipt and call `tcp_read` to look for the echo. Close the fixture using the original profile handle.

| Symptom | Action |
| --- | --- |
| Connection refused | Open Janus and start Local MCP. Check that the client uses the exact loopback URL above. |
| Unauthorized | Open the Janus window to approve first use or renewal, then retry. A never-approved invitation expires in two minutes and must be replaced; a previously trusted token can renew in place unless revoked. |
| No tools or unknown tool | Check the current level/switches and refresh the tool list. |
| Unauthorized or stale device/profile | Confirm the calling client's grants; list the current handles again and specify the correct one. |
| Request not found or empty receive data | Poll promptly with the same client and handle; verify the actual route and whether data arrived after the grant. |
| Opening hangs or fails | Poll within 15 seconds; check endpoint availability, port ownership and the locally approved profile. |
