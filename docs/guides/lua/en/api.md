# Lua API Reference

[简体中文](../zh-CN/api.md) · [Janus Help](../../../help/en.md) · [User guide and runnable examples](README.md)

Signatures below use brackets for optional arguments. Timeouts are in milliseconds unless otherwise noted. Lua lists are 1-based. A `dev`, `listener`, or `proto` is an opaque run-scoped handle, not an address or reusable authorization. Handle methods return a value on success or typically `nil, reason` on an operational failure; invalid values can raise errors. Legacy top-level methods raise on denied capabilities. Defaults may be further bounded by the remaining run deadline.

## Runtime and data

| API | Contract |
|---|---|
| `janus.api_version()`, `janus.context()` | API version string and a snapshot of the starting device; modifying the returned table does not change the session or its grants. |
| `janus.param(name)`, `janus.now_ms()`, `janus.sleep(ms)` | Configured parameter (or nil), monotonic elapsed milliseconds, and a bounded pause. |
| `janus.encode(text, encoding)`, `janus.decode(bytes, encoding)` | Convert between UTF-8 Lua text and UTF-8, GBK, GB18030, Big5 or Shift-JIS bytes. Invalid text raises an error. |
| `janus.to_hex(bytes)`, `janus.from_hex(text)` | Convert bytes to HEX and back. Incomplete byte pairs are rejected, not zero-padded. |
| `janus.checksum(kind, bytes)`, `janus.verify_checksum(kind, bytes, value)` | Numeric SUM8, XOR or CRC16/MODBUS and comparison. Choose wire byte order from your protocol. |
| `janus.log(level, text)`, `janus.result(key, value)`, `janus.finish(ok[, code])` | Bounded logs, scalar report fields (UTF-8 text, integer, finite number, or boolean), and terminal status. Use HEX for binary report fields. |

![Lua editor and API reference entry point](../../../help/images/lua.jpg)

*Open the API reference from the Lua editor; execution remains separate from device permissions.*

## Devices and ownership

| API | Contract |
|---|---|
| `janus.device.current()` | Get the device chosen when the run started. Top-level send/read calls keep this target throughout the run. |
| `janus.device.list([filter])`, `janus.device.find(selector)` | List or look up authorized sessions, not scan hardware. Use an exact name, ID, opened alias or a filter table. A name matching multiple sessions yields `ambiguous`. Transport keys are `uart`, `ble`, `tcp`, `mqtt`; `type` is an alias for `transport` in filters. |
| `janus.device.attach(ref)`, `janus.device.aliases()` | Attach to a granted session (for example a descriptor from `find`); list pre-authorized active-connect alias strings. |
| `janus.device.connect(alias[, opts])` | Open a granted target with frozen configuration. `opts.timeout_ms` defaults to 5000 and bounds the wait. It does not take addresses or transport configuration from the script. |
| `dev:info()`, `dev:status()`, `dev:close()` | View metadata and live status, or release a handle. Closing a borrowed handle does not disconnect the user's session. The worker cleans up owned connections at exit. |
| `dev:get_encoding()`, `dev:set_encoding(name)` | Read or set the handle's text encoding without changing its device tab. Default UTF-8; explicit call encoding takes priority. |

## Common I/O and matching

| API | Contract |
|---|---|
| `dev:send(bytes)`, `dev:send_hex(hex)`, `dev:send_text(text[, eol[, encoding]])` | Write raw bytes, parsed HEX or encoded text with literal optional trailing bytes such as `"\r\n"`. Write grant required. A request ID is not a device ACK. |
| `dev:send_command("selected")` | Send the command frozen in the UI for the starting device only. |
| `dev:read(n[, ms])`, `dev:read_available()`, `dev:clear_rx()` | Consume exactly n bytes, the currently available bytes without blocking, or clear the script's buffer. Clearing does not clear the UI log. Read grant required for input. |
| `dev:read_line([ms])`, `dev:read_until(delimiter[, opts])`, `dev:read_text([opts])` | LF read including LF; exact delimiter read with optional `timeout_ms`, `max_bytes`, `include_delimiter` (default false); decoded read with optional `delimiter` (default LF) and `encoding`. Read waits default to 1000 ms. |
| `dev:expect(mode, pattern[, ms])`, `dev:expect_any(patterns[, ms])` | Exact `text` bytes or parsed `hex`; wait for one exact pattern or a list of byte strings. Hit table contains `bytes`, `index` and `captures` (no regex captures). Earliest end wins; at the same end, the first pattern wins. |
| `dev:rx_cursor()`, `janus.wait_any(cases[, timeout_ms])` | Get an RX byte cursor and wait across authorized handles. Conditions: `{device=dev, mode="text", pattern="ACK", after=cursor}`. Return `index`, `device` and `bytes` for the first selected hit, consuming only that device. |

Compatibility functions `janus.send`, `janus.send_hex`, `janus.send_command`, `janus.send_text`, `janus.read`, `janus.read_line`, `janus.read_available`, `janus.clear_rx`, `janus.expect`, and `janus.expect_any` forward to the starting device.

## Serial, BLE, TCP, and MQTT

| API | Contract |
|---|---|
| `janus.serial.list()`, `janus.serial.open(alias[, opts])` | List authorized UART sessions or open a granted alias using the saved serial configuration. |
| `dev:configure_serial(params)` | Requires an owned UART and write grant. Supply `baud_rate` (nonzero u32, 1–4294967295; actual driver support required), `data_bits`, `parity` (`none`, `odd`, `even`), and `stop_bits`. Success requires driver readback. Optional `flow_control` accepts `none`, `xon_xoff`, `rts_cts`. Omitting it preserves the current applied mode and the legacy four-field request/return shape; explicit `none` disables flow control. Manual RTS is unavailable under RTS/CTS. This does not edit the saved profile or grant new permissions. |
| `janus.ble.connect(alias[, opts])`, `dev:services()` | Open an authorized BLE target from prior scan results (currently Windows only for active connection), or inspect discovered services and characteristics with read permission. Other platforms can attach to supported BLE sessions already opened in Janus. |
| `dev:write_char(path, bytes[, opts])`, `dev:next_notification([opts])` | Grant and exact UUID pair `{service_uuid=..., characteristic_uuid=...}` are required for BLE write. `opts.mode` is `auto`, `with_response`, or `without_response`; explicit modes do not silently fall back. Read a full notification from the granted RX route (bytes, UUIDs, receive time) with optional `timeout_ms`. |
| `dev:read_char({service_uuid=..., characteristic_uuid=...}[, opts])` | Windows only. Requires a BLE connection opened by this run, read permission, and the exact granted RX characteristic to support GATT reads. Use two complete UUIDs (compact or hyphenated), with optional integer `timeout_ms` (1–600000, default 1000 ms). Each read waits no longer than the shortest of the requested timeout, 15 seconds, and the remaining run budget. Another read may be temporarily unavailable while Windows is still completing a previous timed-out read. Ineligible paths return denied or unsupported. Returns raw bytes, including a valid empty result. It cannot use a borrowed connection, read a different characteristic, or rely on write permission. The result is returned only to the caller, not as a notification, ordinary RX, log, protocol input, or counter increment. |
| `dev:subscribe_notifications(path[, opts])`, `dev:next_secondary_notification(path[, opts])`, `dev:unsubscribe_notifications(path)` | In the Automation Parameters editor, enter `ble_notify_alias=ble:your_alias`, `ble_notify_service_uuid=full_uuid`, and `ble_notify_characteristic_uuid=full_uuid` on separate lines, then grant Read on that alias and run. Editing parameters clears grants. Only the exact, operator-selected secondary characteristic on a connection opened by this run is eligible. Use the same complete UUID pair for all calls. Timeout is an integer from 1 to 15000 ms, default 1000; the read returns raw bytes, or nil if no packet arrives in time. The one extra subscription per device is released on stop or disconnect. No changes to the primary RX, protocol input, logs, or counters. |
| `janus.tcp.connect(alias[, opts])`, `janus.tcp.listen_aliases()`, `janus.tcp.listen(alias[, opts])` | Open a saved client alias, list approved listener aliases, or open an approved listener. Listener open defaults to 5000 ms. Choose a safe bind address before granting listen access. |
| `listener:local_addr()`, `listener:accept([opts])`, `listener:close()` | Bound address, one independent TCP peer handle, or close the listener and its peers. `accept` defaults to 1000 ms. Accepted peers inherit the grants chosen for that listener; binding does not authenticate remote peers. |
| `janus.mqtt.connect(alias[, opts])` | Open a granted MQTT alias using a separate temporary Client ID and exact authorized routes. The broker must grant the RX subscription before the handle is returned. |
| `dev:next_message([opts])` | Read a complete authorized MQTT message. Returns bytes (possibly empty), topic, QoS, retain flag and receive time. `opts.timeout_ms` is optional. |
| `dev:publish(topic, bytes[, opts])`, `dev:publish_text(topic, text[, opts])` | Publish to the exact granted TX topic. Default `qos=0`, `retain=false`. Text can override `encoding`. QoS 1/2 broker completion is not a device-level ACK. |
| `dev:subscribe(topic[, opts])`, `dev:unsubscribe(topic[, opts])` | Only an owned nonpersistent MQTT connection with read permission can change its exact granted RX topic; no wildcard, shared-subscription, or borrowed-session changes. Subscribe (`opts.qos=0\|1\|2`, default 0) returns the QoS granted by SUBACK; unsubscribe returns true on successful UNSUBACK and clears unread script RX/frames and partial parsing state. Both default to 1000 ms, capped at 5000 ms and the remaining run budget. An ambiguous outcome closes the owned connection. |

### API 1.2: dedicated UDP and read-only Modbus

Select the existing starting device in the Lua page, then explicitly configure and check a dedicated UDP or Modbus read target under the active-connect grants. Both are off by default. The displayed alias freezes its exact configuration; neither a script nor the last RX source can alter it. Dedicated handles cannot use generic send/read, protocol binding, command library or device control. Closing or ending the run retires only owned sessions, never the user's manual connections. Older UART/BLE/TCP/MQTT scripts remain compatible; the host and Worker must both use the matching current API 1.3.

| API | Contract |
|---|---|
| `janus.udp.open(alias[, opts])` | Open the explicitly granted frozen UDP alias. A fixed peer is the only receive source and send destination; no peer means loopback receive-only. Default open wait 5000ms. |
| `dev:udp_send(bytes[, format])` | One fixed-peer datagram, `raw` (default) or `hex`, 0–65507 bytes subject to the actual OS limit. Return locally acknowledged byte count (zero valid), not proof of network delivery. |
| `dev:udp_read([timeout_ms])` | One whole datagram (default1000ms); return `{source, bytes}`. An empty datagram has bytes=""; no packet gives nil/timeout. Overflow or oversize fails explicitly, never a partial packet. |
| `janus.modbus.connect(alias[, opts])` | Open the expressly granted `modbus_tcp:` or `modbus_rtu:` alias as a fresh dedicated session; default open wait 5000ms. |
| `dev:modbus_read(unit, fn, address, quantity[, timeout_ms])` | Single FC01–04 read. Matched terminal result: `{kind="bits",values={...}}`, `{kind="registers",values={...}}` or `{kind="exception",code=...}`. Default1000ms; read only, no automatic retry. |

RTU uses actual 8-bit binary-transparent framing without software flow control. Frozen TCP and UDP targets are loopback/private/ULA only; Lua gains no public-network permission in this release. Modbus unit 1–247 or TCP 255; zero-based address within 0–65535 including quantity, FC1/2 quantity 1–2000 and FC3/4 quantity 1–125; timeout 1–60000ms limited by remaining run time. Registers are raw u16, not inferred signed or floating-point values. An exception is not read data. Stop and authorize a new connection after timeout or uncertain framing; there is no automatic retry or rebind. UDP has no broadcast, multicast or automatic reply.

### API 1.3: confirmed Modbus writes and local simulator

In the active-connect grants choose a separate write-capable `modbus_tcp_write:` or `modbus_rtu_write:` alias, with explicit read and write permission for that alias. Old read aliases remain read-only, and generic device write grants do not authorize typed Modbus writes. TCP destinations retain local/private/ULA restrictions. Each write still needs local confirmation, regardless of script authorization.

| API | Contract |
|---|---|
| `janus.modbus.connect(alias[, opts])` | Open a new dedicated write-capable lease using the exact configured write alias. |
| `dev:modbus_prepare_write(unit, fn, address, values[, timeout_ms])` | Prepare one FC5/6/15/16 operation. Returns a ticket, not a send receipt. |
| `dev:modbus_write_status(ticket)` | Returns `{phase=...}`; `pending`, `cancelled`, `failed`, `submitted`, `matched`, `exception`, `timed_out` or `outcome_unknown`. |
| `dev:modbus_cancel_write(ticket)` | Cancel a still-pending ticket; cannot retract an admitted write. |
| `janus.modbus.simulator.start([unit[, size]])` | With the separate simulator grant, start an owned memory-only TCP server on loopback; return endpoint string. Default unit 1 and size 256, range 1–247 and 1–4096. |
| `janus.modbus.simulator.status()` | Return the owned simulator's actual endpoint string. |
| `janus.modbus.simulator.page(table, address, count)` | Return a list of 1–256 memory values within the table range. |
| `janus.modbus.simulator.set_local(table, address, value)` | Change one owned simulator memory cell; returns true on success. No device write. |
| `janus.modbus.simulator.stop()` | Stop the owned simulator; returns true on success. |

FC5 expects `{true}` or `{false}`, FC6 a one-element u16 list, FC15 1–1968 booleans, FC16 1–123 u16 values. Unit/address/timeout rules are as above, including address+quantity. In the main Janus window use Review, check every value and the exact destination, and Confirm and send once or Reject. Approval is single-use and expires after 30 seconds or earlier run/permission expiry. The script cannot approve its own request. Poll within the granted run deadline; `submitted` is not `matched`, and even RTU FC5/6 can match local echo. Do not retry an unknown result automatically. Stopping the run or revoking permission blocks unadmitted writes; already queued bytes cannot be recalled.

A simulator grant is independent of read/write aliases. The simulator is an in-memory singleton with up to four clients, not a bridge to real hardware. Its network write switch is initially off and only locally changeable. `table` is one of `coils`, `discrete_inputs`, `holding_registers`, `input_registers`; use a boolean for bit tables and a 0–65535 integer for register tables. Addresses are zero-based. Explicit stop or run end frees the owned simulator. It cannot adopt a manual or another owner's simulator. Older scripts remain compatible with the matching API 1.3 host/Worker pair; older Worker binaries are rejected before passing script or grants.

## Protocols

| API | Contract |
|---|---|
| `janus.protocol.list([filter])`, `janus.protocol.current([dev])`, `janus.protocol.bind(dev, id[, opts])` | List protocols, get the actual binding, or open a private parser. An explicit `bind(dev, "gh-uprotocol")` can activate the live GH3220 decoder only for a newly script-owned BLE connection with an approved read grant. It uses the original RX/TX and does not send commands, resubscribe, start recording, or save settings. The first switch drops unread Lua notifications from before the binding. Repeating it preserves the binding; an existing different protocol is not replaced. Borrowed and manually connected sessions retain their private parser behavior. |
| `proto:schema()`, `proto:commands([filter])`, `proto:configure(opts)` | Inspect the schema, enumerate callable supported commands, and adjust a private parser. Use these results instead of assuming commands or fields across firmware versions. |
| `proto:send(id[, args[, opts]])`, `proto:request(id[, args[, opts]])` | Send a supported command or wait for its protocol response. Routes, command IDs and arguments must pass host schema and run authorization. Use `request` if success depends on device acknowledgement. |
| `proto:send_frame(frame[, opts])`, `proto:next_frame([opts])`, `dev:next_frame([opts])` | Write frames only where an encoder is available; read structured payloads and a Frame ID when provided by the actual protocol. The device method uses the existing binding. |
| `proto:close()` | Release the script's protocol reference. To end a script-owned BLE connection and its live binding, call `dev:close()` or let the run end. |

The installed protocol-frame example shows how to inspect the current binding, wait for a frame, and report a bounded result. There are no `on_rx` or `on_stop` callbacks or direct plotting calls.

### UART modem lines

On a writable, script-owned native UART, `dev:set_dtr(bool)` and `dev:set_rts(bool)` return true when the driver acknowledges. `dev:serial_line_status()` additionally requires read permission and returns boolean fields `cts`, `dsr`, `dcd` and `ri`. Line changes can reset attached devices; do not toggle lines without knowing the device’s behavior. Lua does not expose latched Break.
