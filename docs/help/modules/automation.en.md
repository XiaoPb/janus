# Automation and command library

## Open and use

Open Automation from the Toolbox or from a device session's shortcut, which preselects that session. **Connect first, choose the device and its I/O route, then explicitly run or send.** Selecting a file, item, or mode and previewing it sends nothing.

- **UART / TCP:** Use the active connection; for a TCP server, select the intended client session.
- **BLE:** Confirm the receive characteristic and the active write route. Notifications from another characteristic cannot satisfy this target's wait.
- **MQTT:** Check the source topic and existing publish target. Editing automation does not connect, subscribe, or change the topic automatically.
- Drafts are isolated by storage root, session, and mode. Selecting another device changes the editor, not a running job's target. Use the running-job overview to locate and stop jobs. After reconnecting, recheck the route and start the job explicitly.

## Timers and command sequences

| Feature | Configuration and behavior |
| --- | --- |
| Periodic send | Choose text or HEX, interval, count, and whether to send the first message immediately. Count 0 means continuous. The automation workspace accepts 100–60,000 ms; the separate quick loop in a device session accepts 10–60,000 ms. Settings do not guarantee on-wire timing or device arrival times. Missed sends are not replayed in a burst after overload or pause. |
| Command library | Name and optionally group a command. The body is encoded first, then the line ending and checksum are appended. HEX requires complete byte pairs; the odd-digit padding rule in the manual composer does not apply here. Check the byte preview before saving or sending once. |
| Sequence | Arrange send, wait, expect, label, and repeat steps. A response timeout ends the run; there is no automatic retransmission. Steps and bytes are validated before starting and do not change when you edit the library during execution. |

On an isolated UART loopback or local TCP test peer, send a query, expect `VER:`, then expect `OK`. Two matches may arrive together or in separate UART/TCP chunks; matching consumes bytes through each match and excludes RX received before startup. BLE notifications and MQTT messages keep separate boundaries and are not joined across characteristics, topics, or messages. Sequences send raw bytes; successful writes are not device execution or protocol ACKs.

![Timers, sequences, and replies screen](../images/automation.jpg)

*The timer sends PING at a configured 1000 ms interval on the COM9 loopback session; it can be paused or stopped.*

![Timer loopback log](../images/automation-log.jpg)

*The COM9 loopback log shows timed PING requests and PONG responses; the configured run completed after three sends.*

## Auto-reply and Lua

Set the match type and pattern, reply, delay, cooldown, and maximum hit count. Verify a sample with **Test match**, then enable the rule, bind the intended device, and run it.

| Mode | What it matches |
| --- | --- |
| Text | The exact bytes for the text. |
| HEX | Hex bytes; `??` matches one arbitrary byte. |
| Wildcard | `?` matches one byte and `*` any number; an empty match is not allowed. |
| Regex | Bounded byte regex; no backreferences, lookaround, or assertions that depend on the full input's boundaries. |

For example, use an isolated peer to send `PING` and test a `PONG` reply before enabling the rule on loopback. Do not enable matching reply rules on both ends if they can trigger each other. Only real RX triggers replies. The earliest match end wins; ties are resolved by rule order. A test match sends nothing and does not count toward live statistics.

Lua uses the matching optional Worker. Preview offline first, then review device permissions and destinations before a live run. See the [Lua user guide](../../guides/lua/en/README.md) and [Lua API reference](../../guides/lua/en/api.md) for devices, encodings, APIs, and examples.
Lua API 1.3 adds independent write-capable Modbus aliases and local simulator control. Each device write still requires local human confirmation in the main shell; scripts cannot confirm themselves.

![Auto-reply configuration](../images/automation-reply.jpg)

*Check the matching condition and reply bytes before starting auto-reply on a live session.*

## Saving, importing, and shortcuts

- The storage root contains `scripts/timer/timer.json`, `scripts/commands/library.json`, `scripts/rules/rules.json`, and `scripts/lua/`. Bundled files are installed on first use without overwriting names. Changing the storage root does not move older files or execute anything.
- Select files already in the mode folder from its dropdown. This selects a source, not a destination: saving an edit writes to the current library, not over the selected source file. Import external JSON libraries and Lua source separately. Check collisions before choosing copy or replace. Imports omit bindings and do not enable rules.
- Built-in AT command sets are selectable in the session shortcut. Match the vendor and firmware version, verify the bytes, and explicitly send. Where required, choose **Bind current device**; matching uses the device and TX/RX route, not just the displayed name. A binding is not a global default.
- A session cannot run two kinds of write job at once. Pause allows a resume; stop cancels pending work but cannot recall bytes already passed to the driver. Changing tabs does not stop the job. Editing the quick-loop composer ends that loop; restart it explicitly.

## Things to know

If nothing is sent, check whether the session is still connected, the route is correct, the preview validates, or a job is paused or already occupies that session. With TX but no response, check the line ending, checksum, actual RX, and response timeout. Test scripts and rules against an isolated peer before using a production device.

### Automation diagnostics

Automation and Lua worker failures are recorded at the actual terminal operation with a bounded category and local diagnostic ID. Normal stop/cancel is not a device failure. Lua script output stays in the original output view, not in application diagnostics. See [application logs](settings.en.md#diagnose-an-error).
