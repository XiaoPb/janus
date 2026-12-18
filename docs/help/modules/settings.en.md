# Settings, layout, and storage

## Open and use

Open Settings and select a category. Most changes start as drafts. After validation, use the controls at the bottom of that page. Shortcuts is a reference, and update-channel choices under About are saved separately.

| Control | Effect |
| --- | --- |
| Apply for this run | Applies the current section without making the change a startup default. |
| Save and apply | Applies and retains this section for future launches, without saving unrelated drafts. |
| Discard changes | Restores the current draft to the applied value; does not undo an earlier application. |
| Reset this section | Resets this section's draft to defaults. Apply or save after reviewing it. |

For example, try Dark with **Apply for this run**, then choose **Save and apply** if you want it on future launches. If saving fails, check whether the preference location is writable or another instance is editing it.

## Things to know

- Manually collapsing a sidebar does not overwrite its startup default. The main rail's startup default and the initial sidebar state for new device sessions are separate. Editing a new-session default doesn't reconfigure open connections.
- Connection defaults initialize forms. They do not open devices, change a connected peer, or overwrite saved connection history. Always check the parameters for the specific session before connecting.
- The title bar theme button shows the effective mode and switches to explicit Light or Dark. To follow the system again, choose that option under Appearance. Available materials depend on the platform, system transparency and contrast settings. Read the effective-material status when a fallback is applied.

## Key settings by category

- **Appearance:** Choose Light, Dark, or System, an accent, window material, interface font and size, density, contrast, reduced motion, and sidebar defaults. Windows effects such as Mica fall back where unsupported. Choose Solid for predictable contrast or lower rendering cost. Interface and terminal fonts are separate.
- **Language and time:** Switch Chinese and English, local time or UTC, date style, 12/24-hour time, and milliseconds. These change display formatting, not original CSV cells or the device clock.
- **Terminal:** Set default receive/send formats, encoding, line ending, follow scrolling, wrapping, timestamps, receive-only view, and ANSI colors. Text uses the encoding and line ending; HEX is the direct byte view. The ANSI color setting is not the VT100 mode toggle.
- **Connection defaults:** Set initial UART baud rate, data bits, parity, stop bits, and flow control, plus BLE scan duration, TCP timeout, and MQTT keepalive. What a session can use still depends on the transport.
- **Plot and CSV:** Choose initial header, skip, statistics, X linking, and range preferences. Override them in a chart or import dialog without changing the original file. **Shortcuts** lists existing controls; it is not a key-binding editor.

## Storage and logs

Janus uses a single writable storage root. Use each derived folder's **Open** action to verify its location. By default, a portable Windows build uses the application directory, macOS uses the user's Application Support directory, and Linux uses the user's XDG data directory. You can try a different root before saving it permanently.

| Content | Folder under the root | Purpose |
| --- | --- | --- |
| Protocol recordings | data/function-name/ | Decoded CSV for analysis, not a copy of original traffic. |
| Device logs | log/uart/, log/ble/, log/tcp/, log/mqtt/ | Captured traffic by transport; may contain sensitive payloads. |
| Application logs | log/app/ | Local diagnostics. The default is Info; choose Off, Error, Warn, Info, Debug, or Trace. |

Changing the root does not move existing files. Active recordings keep the path they started with. Apply the new setting, then start a new recording to use the new location. Application diagnostics are separate from raw device captures and don't record original traffic payloads. If needed, raise the level to reproduce a problem, retain the relevant excerpt, then restore your normal level. Review personal paths, device information, and credentials before sharing.

![Settings and storage screen](../images/settings.jpg)

## Local MCP

In **Settings → MCP**, start Local MCP, open a device session, and select a UART, a TCP connection, a BLE characteristic pair or MQTT topic pair explicitly under the matching authorization list. The service is off by default and listens only on `127.0.0.1:37387` at `/mcp`; it does not accept external or browser traffic. Use **Generate and copy client token**, then select Codex, Claude Code, or VS Code to copy that client's configuration. Codex and Claude Code read the client environment variable `JANUS_MCP_TOKEN`; VS Code asks for a password-style input. The templates contain no secret. Do not save the token in shared files or logs. After first-use trust, choose the client in the MCP settings, then toggle the device routes it may use. Each client can hold up to eight routes. Call `devices_list` to get that client’s device handles; pass `device` to any device tool when more than one route is granted. Removing a grant, regranting, or reconnecting invalidates its old handle. In the MCP settings, enable **Receive and status**, **Send data**, or **Serial line control** separately. These switches are off when the service starts. Trusting a client alone does not enable a tool. Turning an option off blocks subsequent calls immediately; a command already handed to a device cannot be recalled. If an agent cached its tool list, reconnect or refresh the list after changing permissions.

The first connection prompts for trust in Janus. Before approval, requests are rejected; reconnect the client after approving once. Use **Revoke all client tokens** to stop access. Trust lasts for the current service run only. Stopping the service or exiting Janus removes trust. After reconnecting a device, select the new session explicitly.

An authorized UART or TCP connection exposes counters, up to 2,048 bytes received since selection, and HEX sending. For TCP, select one plain client, one accepted server peer, or one RFC 2217 client. Selecting a peer does not grant access to its listener or any other peer. The RFC 2217 grant only covers data, not remote serial configuration. A new connection after disconnect requires a new selection. UART also supports CTS/DSR/DCD/RI and DTR/RTS. For BLE, select one RX and one TX in the device session and select a write mode in the MCP grant. For MQTT, grant an existing confirmed exact RX subscription and an already configured exact publish topic. No wildcards, retained publishing, or automatic subscription. BLE and MQTT reads return only the last complete packet for the granted route; packets over 2,048 bytes are not returned, spliced, or truncated. Async operations return an ID; use the corresponding `*_poll` tool to see your own result. Transmit completion is not a device command acknowledgment. RFC 2217 server administration and OTA are not exposed by this MCP endpoint.

Enable **Manage connections** to grant an existing serial configuration or a current/saved TCP client configuration to the selected client. This does not connect immediately. The client can use `connection_profiles` to list approved profiles while disconnected, `connection_open` and `connection_poll` with a profile number, then use the returned device handle with normal tools. `connection_close` cancels or closes only a connection the client opened, not a connection opened manually in Janus. Revoking the profile or stopping the MCP service retires its owned connection. A pending open has a 15-second budget; an owned session lease lasts at most 24 hours. This entry does not yet open BLE, MQTT or RFC 2217 sessions.

On Windows, while Local MCP is running, closing the main window offers **Exit Janus** or **Keep in system tray**. Keeping it in the tray hides the windows without stopping existing authorized calls or connections. Use the Janus tray icon to reopen, or right-click it and select **Exit Janus** to stop the service. New client trust requests cannot be approved in the background; reopen Janus and create a new invitation. If Windows cannot register the tray icon, Janus stays visible. This does not install a background service or start Janus automatically.
