# Janus Lua User Guide

[简体中文](../zh-CN/README.md) · [Janus Help](../../../help/en.md) · [API reference](api.md)

## Run a script

1. In **Toolbox → Automation → Lua**, check syntax first. A syntax check compiles without running the script.
2. Enter an RX sample in **Offline Preview**. TX goes into the preview report, not to any device. Verify exact bytes, timeout handling, and result fields.
3. Select the starting device and exact route for a live run. Grant read and write separately. You can also grant other connected sessions or saved targets, each with its own scope. An active connection can only use a pre-authorized alias, not an arbitrary port, BLE characteristic, IP or topic. Only run scripts and connect to devices you trust and control.
4. Save a named version if you want to use the script again. Changing the draft or target or starting another run invalidates the previous grant. Device and route bindings, when present, must match; changing tabs never changes the running script's target. Already submitted transmissions cannot be recalled.

![Lua editor and API reference entry point](../../../help/images/lua.jpg)

*Lua editor: check the script and preview it offline before granting access to a live run.*

Dedicated UDP, read-only Modbus, confirmed Modbus writes and simulator management use independent, default-off grants. Configure and check the dedicated alias explicitly; they cannot borrow a manual session or an old UART/TCP grant. Lua network targets are limited to loopback/private addresses. See [API reference](api.md).

## Working rules

- Scripts use UTF-8 source and Lua 5.4. Each run starts a fresh worker and VM. There is no access to `os`, `io`, `package`, `debug`, `require`, dynamic loading, coroutines, shell commands, arbitrary files, or network sockets. The documented device APIs are the only transport entry points.
- A Lua string is a byte string and can include NUL. `#s` counts bytes. Use `janus.decode` for text and `janus.to_hex` for binary diagnostics. Text defaults to UTF-8, and malformed or unrepresentable text is not silently replaced.
- Reads consume data. A matching read consumes through the match and leaves later bytes for the next read. Do not mix partial raw reads with whole-packet reads if you need the same message intact.
- Check both return values. Timeouts and denied or unsupported actions are not valid device replies. A successful send does not prove a device acknowledged a command; use a protocol request or explicitly wait for a known reply.
- Avoid writing credentials or raw device data into logs and reports. Device write, connect, listen and shutdown actions can affect real equipment. The scripts bundled with Janus are initially loaded only, not executed; the live ones require explicit opt-in and grants.

## Parameters, versions and files

Enter one parameter per line. Blank lines are ignored; duplicate or empty keys and type errors block execution. Omitting the type makes it a string. For example:

```text
marker=PONG
attempts:int=3
threshold:number=1.5
checked:bool=true
header:hex=00 FF
```

`janus.param("header")` returns two bytes. The parameter editor accepts up to 16 KiB. Select a saved command in the UI to expose exactly one frozen payload as `janus.send_command("selected")`; a script cannot browse the command library or redirect the command to another device.

Import loads UTF-8 `.lua` source into the draft without executing it. Export writes only the source, not grants, parameters, bindings or history. Named versions are stored under `<root>/scripts/lua/` along with their `index.json`; changing the storage root changes the library without migrating grants or starting tasks. Return to the original draft to recover unsaved editor content after viewing a bundled script.

## Offline example

In Offline Preview, enter `PONG` followed by LF. This script submits exactly one simulated TX, `50 49 4E 47 0D 0A`, and reports the reply. If the sample is absent or lacks LF, the read times out.

```lua
janus.send_text("PING", "\r\n")
local reply, err = janus.read_line(500)
if not reply then janus.finish(false, err) end
janus.result("reply_hex", janus.to_hex(reply))
janus.finish(true, "reply_received")
```

## Multi-device example

Grant write on the starting device and read on an already-connected second device whose exact display name is in the `peer` parameter. The example assumes controlled test equipment that replies on the second link when the first link receives the query; change both the query and reply to match your equipment. Without such a device pair, a timeout is expected.

```lua
local primary = janus.device.current()
local peer = assert(janus.device.attach(assert(janus.device.find(janus.param("peer")))))
local before = peer:rx_cursor()
assert(primary:send_text("PING", "\r\n"))
local reply, err = janus.wait_any({
    {device=peer, mode="text", pattern="PONG\r\n", after=before}
}, 1500)
if not reply then janus.finish(false, err) end
janus.result("reply_hex", janus.to_hex(reply.bytes))
janus.finish(true, "reply_received")
```

## Troubleshoot a live run

| Symptom | Check first |
| --- | --- |
| The script checks successfully but cannot start on a device | Check only compiles. Confirm the matching Worker is installed, select the intended session, and grant the required read or write permissions for this run. |
| Text is garbled | Lua strings are bytes. Compare `janus.to_hex` output before decoding with `janus.decode`. Set the encoding and terminator for text sends; use `send_hex` for binary data. |
| A send succeeds without a response | Check frame boundaries. For BLE, check writable TX and notify RX; for MQTT, the topic, acknowledged subscription, and QoS; for serial, the baud, parity, and line ending. Try a known read-only query. |
| `not_bound` | Check the active binding with the binding API. Do not use data from a different session as proof of success. For borrowed devices use [Device protocols](../../../help/modules/protocols.en.md) to set up the binding, or assign a device owned by this run. |
| A plot has data but the script misses the current reply | Use the request result or a cursor from the current session to distinguish new input from history. On timeout, verify the route rather than retrying indefinitely. |

See the [Lua API reference](api.md) for precise interfaces and error behavior.

## Availability and limits

Lua needs a matching optional worker packaged beside the executable. The other automation modes remain available without it. The app verifies worker compatibility before starting the script. This reference documents API 1.3; check `janus.api_version()` in a script.

A run allows up to eight devices including the starting device, 256 KiB of source, 16 MiB of VM memory, 100 ms of continuous computation, and a 60-second default overall deadline (10 minutes maximum). The budget is also bounded by the number of IPC calls (10,000), single read/write size (64 KiB), reporting size (256 KiB), and IPC frame size (1 MiB). A long wait cannot extend the overall deadline.

Bundled examples cover PING/PONG, parameters, binary data, five encodings, multi-device waits, protocol frames and TCP listeners. The live examples require `run_live:bool=true` and separate grants. Windows and Linux portable distributions put samples in `scripts/lua/` beside the executable; the macOS app bundles them in `Contents/Resources/scripts/lua/`, and Linux DEB in `/usr/share/janus/scripts/lua/`. The editable library is determined by your storage root.
