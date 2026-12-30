# Janus MCP tool reference

## Access and permission levels

The resident Streamable HTTP endpoint implements MCP 2025-11-25. A valid different initialize-version proposal can receive that actual supported version as a counter-offer; the client must accept it before use. After initialization, an explicit MCP-Protocol-Version header must match the negotiated version; an omitted header is inferred only from an identified session. Invalid/mismatching versions and unauthenticated/foreign sessions are rejected. The existing stdio adapter separately implements its modern 2026-07-28 path; its legacy path remains subject to the existing explicit configuration and authorization. These checks do not extend the tool or device permissions. Serial open tools accept a nonzero unsigned 32-bit baud rate (1–4294967295); actual driver/peer support and exact acknowledgement/readback still determine success.

Start **Settings → MCP** in the running Janus desktop app. The listener is off on first use and restores its last on/off setting on restart; it uses Streamable HTTP at `http://127.0.0.1:37387/mcp`, not stdio. It rejects external and browser-origin traffic. Janus saves only token verifiers, trust dates and permission settings in the local user profile. It does not save live device sessions or MQTT credentials for MCP. The MCP client may send tool results to its model provider; grant only the data you intend to share.

| Level | Capabilities |
| --- | --- |
| Trusted only (initial default) | Pair the client; no device tools are available. |
| Read only | List already granted devices, see status and read received data; no direct discovery or opening. |
| Device debugging | Read-only capabilities plus send data and manage connections, subject to per-client permissions. |
| Advanced | Device debugging capabilities plus reading UART modem inputs and changing UART DTR/RTS. |
| Custom | Choose capabilities individually; the tool list reflects the enabled switches. |

An access level limits what clients may do. Enable the required direct discovery, connection and data capabilities separately for each trusted client. Enabling a global level alone does not grant device access. Changing or revoking access blocks later calls; a command already handed to a device cannot be recalled. Refresh the client tool list or reconnect after changing levels.

## Connect an AI client

The status card counts trusted clients. Copy instructions and Copy endpoint do not include tokens. Clicking Codex, Claude Code, or VS Code instead issues a fresh token for that configuration, puts it in the Authorization header, and copies the result to the local clipboard. There is no separate token-generation step. Each click makes a separate invitation without revoking trusted clients.

1. Enable MCP, select an access level, and click the client button. Merge the result into the client's local personal configuration. Preserve unrelated servers and remove old authentication fields from the same Janus entry.
2. Start or reload the client and approve first use in Janus within two minutes, then reconnect. If the invitation expires, copy a fresh configuration to replace it. Select the client and enable only the capabilities it needs.
3. The copied configuration contains a plaintext token. Do not paste it into chats, command lines, logs, shared settings, or repositories. The separate token button is for manual configuration; copied instructions remain token-free.
4. A trusted token works across restarts. After 15 days from the last approval, the next request is blocked until you confirm renewal in Janus. Renewal keeps the same token and permissions for another 15 days; declining does not renew it. The client may need to retry or reconnect after approval. At expiry or revocation, existing automation stops admitting new device writes even if the client is silent or Janus is in the tray. Writes already admitted may settle; other clients and manually opened sessions are not closed. Renewal does not restart prior automation.
5. Switching MCP off pauses access without deleting trusted clients. Revoke this client token or Revoke all client tokens permanently removes access for the affected tokens. On Windows, minimizing to the tray keeps the listener running; restore the window to approve a first-time request or renewal. Restarting never reopens devices automatically.

| Client | Merge the copied configuration into |
| --- | --- |
| Codex | `[mcp_servers.janus]` in the local personal TOML; `http_headers.Authorization` carries the token. |
| Claude Code | `mcpServers.janus` in the local personal MCP JSON; `headers.Authorization` carries the token. |
| VS Code | `servers.janus` in the user-level MCP JSON; `headers.Authorization` carries the token. |

![Local MCP settings](../images/mcp.jpg)

*Choose the access level under Local MCP before connecting a client; do not share the invitation token.*

## MCP protocol session lifecycle

A trusted client may maintain up to eight MCP protocol sessions; the listener allows 32 sessions in total. These sessions are distinct from the device handles below. Each session expires after 30 minutes of inactivity. On normal shutdown, a compatible client can release its session by sending a bodyless HTTP `DELETE` to `/mcp`, with its own bearer authorization and the `Mcp-Session-Id` returned at initialization. The response is HTTP 204 on success, 404 for an unknown, expired or other client's session, or 401 when authorization is no longer valid. A 429 initialization response means the client or listener session limit has been reached; close an unused session or wait for idle expiry before retrying. Ending a protocol session does not close devices, cancel their owner leases, or revoke the client token. Use `connection_close` for devices owned by the client and the Janus settings for token revocation.

## Direct discovery and connections

Under the selected trusted client, enable **Direct discovery and connections**. The global Manage connections switch is still required. Discovery, opening, direct read/send/line control, protocol bindings, protocol queries, automation and existing RTT access are separate capabilities. When enabled, a capability does not require ticking individual ports or hosts. The settings page does not have a per-device approval list; use the enabled capability to open a new connection. RFC 2217 uses the TCP switch and accepts an IP address or localhost.

- Serial: discover local ports, then choose one exact port and optional settings (115200, 8N1 by default).
- BLE: scan and poll results using an available native adapter. MCP GATT inspection and direct connection currently require Windows (the peripheral-occupancy safety check is unavailable on macOS/Linux and fails closed). Inspection does not subscribe or write. Open with both exact characteristic UUIDs, one UUID plus a unique same-service counterpart, or omit both for the resolver's unambiguous default pair. Scan results expire after 60 seconds; an inspection result is available for one read.
- TCP/RFC 2217/MQTT: loopback and private addresses by default. Public access needs the separate public-network capability. DNS results are filtered before dialing; TLS still authenticates the original host. Direct public MQTT requires TLS/WSS. MQTT TCP/WS accepts an explicit broker and a single optional WebSocket path; TLS/WSS uses a unique local saved profile for the CA and TLS identity. Choose at least one exact RX or TX topic. TX and RX require their corresponding direct permissions. A new RX connection is not available before a positive SUBACK.
- For authenticated MQTT, select the saved TLS/WSS profile in the MQTT editor, fill the masked credential fields, then click **Grant current MQTT credentials** for the chosen MCP client. Call mqtt_open with profile_name and authenticated=true. Credentials stay in Janus memory, are scoped to that profile and never returned by MCP. Revoking the grant retires connections using it.
- For every direct open, poll with the returned profile handle. On success, use the device handle with the existing data tools. Close with `connection_close` using the original profile handle, not the device handle. The current settings page uses direct capabilities rather than a per-device approval list. `connection_profiles` lists established or pending profiles; `connection_open` is retained for compatibility and can report an existing open, but creating a new direct connection requires its transport's open tool. Removing a capability retires only the relevant client-owned connections; bytes already submitted cannot be recalled. Agent-created profiles are not saved.

## Tools and arguments

Each argument list below describes a JSON object. No unknown fields are allowed. A `device` is a positive integer from `devices_list`. For tools marked `{device?}` or whose arguments include `device?`, it may be omitted only when the client has exactly one granted route. Always supply `device` where the table lists it without `?`. A `profile` is a positive integer returned by a direct open or `connection_profiles`; it is not a device handle. Handles are local to the client and invalidated by revocation, regrant or device reconnection. Every transport tool must match the selected handle's transport.

| Tool | Capability | Arguments | Result |
| --- | --- | --- | --- |
| `uart_discover` | Serial discovery | `{}` | Local port names, manufacturer and product. |
| `uart_open` | Open serial | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | Pending profile. |
| `ble_scan` | Scan BLE | `{seconds?}` | Scan ID, range 1–20 seconds. |
| `ble_scan_results` | Scan BLE | `{scan}` | Status or peer IDs, display names, MAC if available, RSSI. |
| `ble_inspect` | Connect BLE | `{scan, peer}` | GATT inspection ID. |
| `ble_inspect_result` | Connect BLE | `{inspection}` | Service and characteristic UUIDs and properties. |
| `ble_open` | Connect BLE | `{scan, peer, rx_uuid?, tx_uuid?}` | Pending profile. |
| `ble_characteristics` | Connect BLE | `{device}` | Characteristics of an owned live BLE connection. |
| `tcp_open` | Connect TCP | `{host, port}` | Pending profile. |
| `rfc2217_open` | Connect TCP | `{host, port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | Pending RFC 2217 client profile (data tools use tcp_*). |
| `udp_open` | Independent UDP grant + manage connections | `{mode, bind, peer?}` | Pending profile; fixed-peer mode requires peer. |
| `udp_status` | Independent UDP grant + receive | `{device}` | Actual local endpoint and session status. |
| `udp_read` | Independent UDP grant + receive | `{device}` | One whole datagram with source, time and length, explicit overflow; null when empty. |
| `udp_send` | Independent UDP grant + send | `{device, hex}` | Send one datagram, including zero bytes, to the frozen peer; queued request ID. |
| `udp_poll` | Independent UDP grant + send | `{device, id}` | Local transmission outcome for that request, not peer delivery. |
| `modbus_rtu_open` | Independent Modbus read grant + manage connections | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | Pending dedicated RTU profile. |
| `modbus_tcp_open` | Independent Modbus read grant + manage connections | `{host, port}` | Pending dedicated TCP profile. |
| `modbus_read` | Independent Modbus read grant + receive and send | `{device, unit, function, address, quantity, timeout_ms?}` | Queue one FC01–04 query; request ID. |
| `modbus_status` | Independent Modbus read grant + receive and send | `{device, request_id}` | Exact request status and matched booleans, unsigned registers or exception code. |
| `modbus_rtu_write_open` | Independent Modbus write grant + manage connections + receive and send | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | Open a dedicated write-capable RTU profile. |
| `modbus_tcp_write_open` | Independent Modbus write grant + manage connections + receive and send | `{host, port}` | Open a dedicated write-capable TCP profile. |
| `modbus_prepare_write` | Independent Modbus write grant + manage connections + receive and send | `{device, unit, function, address, values, timeout_ms?}` | Prepare immutable ticket for local confirmation. |
| `modbus_write_status` | Independent Modbus write grant + manage connections + receive and send | `{device, ticket}` | Poll exact ticket and matching response status. |
| `modbus_cancel_write` | Independent Modbus write grant + manage connections + receive and send | `{device, ticket}` | Cancel an unsubmitted ticket. |
| `modbus_simulator_start` | Independent simulator grant + manage connections | `{unit?, table_size?, port?}` | Start loopback memory simulator and return handle. |
| `modbus_simulator_status` | Independent simulator grant + manage connections | `{simulator}` | Inspect the owned simulator. |
| `modbus_simulator_page` | Independent simulator grant + manage connections | `{simulator, table, start, count}` | Read a page of memory cells. |
| `modbus_simulator_set_local` | Independent simulator grant + manage connections | `{simulator, table, address, value}` | Set one memory cell; no device command. |
| `modbus_simulator_stop` | Independent simulator grant + manage connections | `{simulator}` | Stop only the owned simulator. |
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
| `connection_profiles` | Manage connections | `{}` | Client-owned profiles: `profiles` array: `profile`, `name`, `transport`, `status` (`available`, `connecting`, `connected`), `device` (number or null). |
| `connection_open` | Manage connections | `{profile}` | Compatibility tool to inspect an existing open; the current settings page does not create individually approved profiles. Direct connections start with their transport's open tool. Returns `status: "connecting"` or the already connected handle. |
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

`flow_control` optionally accepts `none` (default), `xon_xoff`, or `rts_cts`. Opening and confirming a connection includes the mode; unknown values are rejected. This does not grant new capabilities: RFC 2217 remains under the existing TCP permission, and RTS/CTS manages RTS automatically.

Tool success is wrapped in MCP `content`; the text item contains JSON. A tool failure sets `isError` and returns an explanatory text item. Poll with the original client, handle and nonnegative integer request ID; receipts expire after 30 seconds and are bounded to 32 per route. Completion confirms local operation, not a device-level response.

### Connected RTT sessions

Enable global **Manage connections** and **Access connected RTT sessions** for the client. For reads or sends, also enable the corresponding global permission and the client's **Read direct connections** or **Send on direct connections**. Open a local J-Link bridge or USB Direct session in Janus first. MCP does not scan or take over a USB probe, or open, close, or rebind this session on the operator’s behalf.

| Tool | Arguments | Result |
| --- | --- | --- |
| `rtt_discover` | `{}` | Live RTT sessions opened in Janus and their write availability. |
| `rtt_attach` | `{session}` | This client's `device` handle, without reconnecting. |
| `rtt_status` | `{device?}` | Byte counters. |
| `rtt_read` | `{device?}` | Recent primary Up bytes after authorization, in HEX. |
| `rtt_send` | `{device?, hex}` | Queue a write to the selected Down channel; denied for read-only sessions. |
| `rtt_poll` | `{device?, id}` | Poll the write result; it is not a firmware acknowledgment. |

Extra Up monitors do not feed the MCP primary-channel buffer. Closing the local session or revoking RTT access invalidates its handle. Ordinary TCP permissions do not grant RTT access.

### Advanced MQTT

- On `mqtt_open`, use `subscription: {"qos":1}` with an exact `rx_topic` on MQTT 3.1.1 or 5. MQTT 5 also accepts `identifier` (1–268435455), `no_local`, `retain_as_published`, `retain_handling` (`always`, `new_only`, `never`), and up to 16 ordered `user_properties` entries of `{"name":"key","value":"value"}` (256 UTF-8 bytes per field; repeated names allowed).
- MQTT 5 also supports `subscription: {"shared_group":"workers","qos":1}` with `rx_topic:"sensor/in"`. Janus sends `$share/workers/sensor/in` to the broker, but read, decoder and automation use the exact underlying topic `sensor/in`. Wildcards and `no_local:true` on a shared subscription are rejected. Janus always opens a fresh, non-resuming MQTT client; a saved profile does not reuse the UI client ID or session.
- On a client-owned connection, `mqtt_send` accepts `qos:0|1|2` and `retain:true|false`. Defaults remain QoS 0 and non-retained. `mqtt_poll` reports local send completion for QoS 0 and waits for PUBACK/PUBCOMP for QoS 1/2. It does not confirm subscriber processing. Retained messages may outlive the Janus connection; use `retain:true` only when intended.

- To pause receive without reconnecting, call `mqtt_unsubscribe` on the client-owned device, then poll `mqtt_subscription_status` with its `queued` ID. The local cache and protocol binding are cleared immediately, and any receive-dependent automation stops. If the broker refuses, receive stays off until unsubscribe is retried successfully. `mqtt_subscribe` then restores the same saved filter and options after positive SUBACK. It never restores the old decoder, messages or automation. Neither tool accepts a new topic or options; use a new connection to change them.

### Protocol bindings

The protocol tools work on a UART, TCP/RFC 2217, BLE or MQTT connection opened by the caller. They do not take over a UI decoder or replay RX received before binding. A BLE binding keeps its negotiated RX/TX pair. Enable **Bind and read protocols** and the direct receive capability. Typed stream queries also require **Send read-only protocol queries** and the direct send capability.

**Native frame boundary:** The application protocol page can receive `native-frame` (MessagePack, TLV or JSON over COBS/SLIP; multi-field JSON over LF/CRLF), but MCP `protocol_catalog` does not currently list it and `protocol_bind` does not accept its rules. Do not substitute another parser configuration to bind it. Dashboard layout and widget editing are not separate implemented MCP tools.

For MQTT, `protocol_bind` requires the exact RX `topic` acknowledged by the broker. Example: `{"device":1,"topic":"sensor/in","protocol":"json-lines","rule":{"pointer":"/temperature","channel":"temperature"}}`. Each message is decoded independently; text needs no trailing newline, and binary data must contain complete protocol frames. Messages over 2 KiB are counted as `oversized` rather than truncated. Each topic handle keeps 24 decoded records. The decoder adds no subscriptions, never joins multiple messages, and cannot issue typed GH commands over MQTT.

For JSON Lines, set pointer (a JSON Pointer) and channel. For delimiter or regex rules, supply field entries with index/name and optional text=true. Column indices are zero-based and regex captures are one-based. For waveform regex set pattern; for binary waveform set layout and sync. Pass the returned generation to reads and queries. If the cursor expired, use oldest_after to resume explicitly. Only use command IDs from protocol_commands. Read-only command IDs are `gh3220.version` (optional `kind`, default 1), `gh3220.max_len`, `gh3220.opened_func`, `gh3220.reg_read` and `gh3036.link_status`, `gh3036.reg_read`; register reads require `address` and accept optional `count` (1–16, default 1). They do not include register writes, start/stop or OTA. A transmitted query is not a matched device reply.

### Device automation

Enable global **Manage connections** and **Send data**, and the client's **Send on direct connections** and **Run device automation**. Auto-replies and sequence `expect` steps also require global receive and **Read direct connections** with an active matching receive route. Automation runs only on a writable connection opened by this client; it does not attach to borrowed sessions (including RTT) or replace a running app/Lua task. Runs have a bounded lifetime and scope: timer/sequence under the tool limits above, reply duration 100–600000 ms. Reply matching modes are `text`, `hex` and `regex`; each rule has a finite match limit (1–100), cooldown 100–60000 ms (default 250 ms), delay 0–60000 ms (default 0 ms). Revoking the route or releasing the connection drops its automation lease; admitted writes may still settle.

## Route and connection limits

### Dedicated UDP connections and datagrams

UDP does not inherit TCP access. Enable both the independent global custom capability and the selected trusted client's UDP grant, plus Manage connections and the corresponding receive/send grants. Old permission snapshots and every level preset leave UDP and Modbus off. Choose `mode:"fixed_peer"` (immutable numeric `peer`; receive only from that exact source) or `mode:"loopback_receive"` (no peer; loopback-only bind and sources). `bind` and `peer` are numeric socket addresses; bracket IPv6, e.g. `[::1]:0`. Port zero assigns a local port only. Bind a specified loopback or permitted private/ULA address, not a wildcard, multicast, broadcast, link-local or mapped address. An external fixed peer still requires the independent public-network grant. Poll `connection_poll` using the original profile, use its device with `udp_status/read/send/poll`, and close using the profile.

`udp_read` distinguishes no packet from a real empty datagram (length zero and empty hex). It retains source and length; the latest sender cannot change the destination. MCP sends up to 2048 bytes per datagram, including empty hex. Oversized received datagrams give an omission indicator with source and actual length, never a truncated data packet; queue overflow is counted explicitly. Use the local UI or granted Lua for larger complete datagrams. Successful local UDP send is not proof of receipt, order or deduplication; local counters do not measure network loss.

### Dedicated read-only Modbus master

Explicitly enable Modbus read access at both the global custom level and the selected client, in addition to existing Manage connections, Receive and Send grants. `modbus_rtu_open` / `modbus_tcp_open` create a fresh dedicated session; they cannot borrow ordinary UART/TCP, a UI Modbus session, another client, or history. RTU requires actual 8-bit framing without XON/XOFF; TCP uses the existing address-scope policy. Poll `connection_poll` by profile, then call `modbus_read` on the new device (FC01–04; unit 1–247 or TCP 255; zero-based address; 1–2000 bits or 1–125 registers; address + quantity ≤65536; timeout_ms 1–60000, default 1000). Poll `modbus_status` with the same request_id, not a queued status as proof of response. A matched response returns booleans, raw u16 registers or the standard exception code, not inferred sign or byte order. Close and reconnect after timeout or uncertain framing; no automatic retry.

A dedicated session is exclusive from opening. Generic raw send, protocol binding and automation cannot operate it; old UART/TCP permissions do not grant this new interface. Removing a capability, revoking or expiring trust retires relevant owned sessions, not other clients or manual connections. Already admitted bytes cannot be recalled. Write-capable connections and simulator management require separate grants below.

**Software loopback example:** Start the local Modbus simulator manually with a known register value and check its actual port. Call `modbus_tcp_open({"host":"127.0.0.1","port":PORT})` and poll `connection_poll({"profile":PROFILE})`. Call `modbus_read({"device":DEVICE,"unit":1,"function":3,"address":0,"quantity":1})` to obtain `{"queued":...}`. Poll `modbus_status({"device":DEVICE,"request_id":QUEUED_ID})`; a matched response has phase `matched` and reply like `{"registers":[4660]}`. Boolean replies use `{"bits":[true]}`; an exception uses `{"exception":CODE}`. Status also includes `transaction_id`, `elapsed_ms`, `reconnect_required`. Close the original profile. PORT/PROFILE/DEVICE/QUEUED_ID are placeholders for actual values, not a reason to scan other equipment.

Test UDP only against a controlled loopback peer: `udp_open({"mode":"loopback_receive","bind":"127.0.0.1:0"})` then inspect the actual `local` endpoint and send an empty or known binary packet from your test peer. `udp_read` returns `packet`, cumulative `overflow` and `oversized`. Actual packet fields are `source`, `timestamp_unix_ms`, `length`, `omitted`, plus `hex` when not omitted. A zero-byte packet has empty hex; no packet is null. Fixed-peer `udp_send` returns `queued`; `udp_poll({"device":DEVICE,"id":QUEUED_ID})` returns `pending/completed/failed`. A timeout or revocation does not prove an already-admitted datagram was not sent; do not automatically retry.

### Dedicated Modbus writes (local confirmation)

Enable **Modbus writes (confirm each)** globally and for this client, together with Manage connections, Receive and Send. Open a new lease using `modbus_rtu_write_open` or `modbus_tcp_write_open`, then poll the returned profile. Existing read-only connections cannot be upgraded, and old grants do not imply write access. Prepare one FC5/6/15/16 request with `modbus_prepare_write`: `values` is an array of one boolean for FC5, one unsigned 16-bit integer for FC6, 1–1968 booleans for FC15, or 1–123 unsigned 16-bit integers for FC16. Use unit 1–247 (TCP also 255), zero-based addresses, address + quantity ≤65536, timeout 1–60000 ms (default 1000).

The returned `ticket` has `status: pending_local_confirmation`; nothing has been sent. In the active Janus shell select **Review**, inspect the controlled requester source (MCP/Lua), local session number, exact target (actual connected numeric TCP peer, or UART port), RTU/TCP, unit, function, address, quantity, timeout and values, then **Confirm and send once** or **Reject**. The immutable ticket expires after 30 seconds (or earlier authorization/run expiry), and cannot be confirmed by MCP or Lua. Poll `modbus_write_status` with the original device and ticket. Status is `pending_local_confirmation`, `cancelled`, `failed` or `submitted`; when available, exact response phase is `matched`, `exception`, `queued`, `transmitted`, `timed_out`, `failed`, `cancelled` or `reconnect_required`. A superseded/unavailable exact result reports `outcome_unknown`; preparing another ticket may replace the previous ticket. Submitted or an unknown outcome does not establish device state. RTU FC5/6 reply may match local echo. Cancel before admission only; do not retry an uncertain write automatically. Revocation or connection loss prevents unadmitted writes; admitted bytes cannot be recalled.

### Owned local Modbus TCP simulator

Enable **Modbus local simulator** globally and for this client, plus Manage connections. The simulator is a single bounded local-memory server, separate from real hardware; it cannot be adopted from another owner. Start with optional `unit` (1–247, default 1), `table_size` (1–4096, default 256), and `port` (0–65535, default 0 for OS assignment). Use the returned simulator handle and endpoint. For `page`, `start` is zero-based and `count` is 1–256, limited by configured table size. `table` is `coils`, `discrete_inputs`, `holding_registers` or `input_registers`; `set_local` changes only memory, taking a boolean for bit tables and integer 0–65535 for register tables. Network write requests are disabled initially; only the local UI can enable them. The server binds loopback only, cannot bridge devices, and supports at most four clients. Stop explicitly or on owner expiry/revocation; existing manual/other-owner sessions are not adopted or stopped. Local UI can stop the simulator. No persistence of simulated values is implied.

### Other connections and common limits

- **UART:** use `uart_discover` and `uart_open` to establish a client-owned stream. Changing DTR or RTS can affect hardware; only enable Advanced when necessary.
- **TCP:** use `tcp_open` or `rfc2217_open` to establish a client-owned connection, then `tcp_*` for data only. Remote serial line control and listener/server administration are not exposed. Existing GUI-opened TCP sessions and accepted peers cannot be attached through the current MCP settings.
- **BLE (native scan; inspection and direct connection currently Windows only):** with **Scan BLE** and **Connect BLE** enabled for the client, call `ble_scan`, poll `ble_scan_results`, optionally inspect GATT with `ble_inspect` / `ble_inspect_result`, then `ble_open` using that client's scan/peer IDs. Supply exact UUIDs, or leave one blank only when its same-service counterpart can be resolved uniquely. Omitting both requires the resolver's unambiguous default pair. Janus resolves the full service/characteristic paths and prefers write with response when supported, otherwise write without response. The receive tool returns only the latest complete packet on the selected RX path. Direct scanning does not require a prior scan in Janus's UI.
- **MQTT:** create a client-owned connection with `mqtt_open`; existing GUI-opened MQTT connections are not attachable through the current settings. Client-owned routes use the advanced options above. Subscribe/unsubscribe only toggles the original receive filter; changing it requires a new connection.
- Each client can hold up to eight live handles. A pending open has a 15-second budget; an owned connection lease lasts at most 24 hours. Closing by profile cannot close sessions manually opened in Janus.
- Protocol binding, decoding, listed read-only queries and bounded device automation are available under the permissions and route restrictions described above. Plot access, recording/replay, Lua execution, factory and OTA tools are not in this resident catalog. The MCP endpoint exposes neither generic OS commands nor arbitrary file operations, and connections are restricted by the enabled capabilities and network scope.

## Local test and troubleshooting

Use an isolated local TCP echo server or explicitly approved virtual serial pair, not a production device. With the Device debugging level, enable **Connect TCP**, **Read direct connections** and **Send on direct connections** for the client. Call `tcp_open` (for example `{"host":"127.0.0.1","port":20550}` if your test server listens there), then poll `connection_poll` with the returned `profile`. Using the returned `device`, send only a fixture payload such as `{"device":1,"hex":"50494e47"}` via `tcp_send` (replace 1 with the returned device handle). Poll `tcp_poll` and call `tcp_read` to look for the echo. Close with `connection_close` using the original profile handle. Use `connection_profiles` to list the caller's existing or pending profile handles.

| Symptom | Action |
| --- | --- |
| Connection refused | Open Janus and start Local MCP. Check that the client uses the exact loopback URL above. |
| Unauthorized | Open the Janus window to approve first use or renewal, then retry. A never-approved invitation expires in two minutes and must be replaced; a previously trusted token can renew in place unless revoked. |
| HTTP 429 on initialize | Release an unused MCP protocol session or wait for idle expiry; do not repeatedly initialize without closing old sessions. |
| No tools or unknown tool | Check the current level/switches and refresh the tool list. |
| Unauthorized or stale device/profile | Confirm the calling client's grants; list the current handles again and specify the correct one. |
| Request not found or empty receive data | Poll promptly with the same client and handle; verify the actual route and whether data arrived after the grant. |
| Opening hangs or fails | Poll within 15 seconds; check endpoint availability, port ownership, network scope and the client's enabled capabilities. |

### Failed-call diagnostics

Failed tool results may include an additive `diagnostic_id`. Repeated failures of the same category in a short window reuse a receipt to prevent log flooding; existing failure messages and permissions are unchanged. Application logs exclude tokens, arguments, device addresses and payloads. See [application logs](settings.en.md#diagnose-an-error).
