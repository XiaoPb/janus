# RTT

## Open and use

### J-Link Bridge

1. Start an RTT-enabled debug session in your local IDE or J-Link tool.
2. Select **RTT** in the Janus sidebar. Auto USB is the default; click **J-Link Bridge**. Set **Port** if your bridge uses a different port, then click **Connect RTT**. The session opens in the RTT workspace, not in the TCP tab list.
3. Read output from default channel 0. To send, enter text or HEX that your firmware expects. You do not need to send anything to view logs.

## Channel and byte stream

- This version uses channel 0 of the local J-Link bridge. The host is fixed to `127.0.0.1`. The default port is `19021`; enter a port from 1 to 65535 to match the local bridge. The bridge path uses default channel 0 only.
- Text and HEX use the same raw byte stream. A received chunk does not necessarily correspond to a frame. Open separate local J-Link sessions on distinct ports. Janus prevents two active RTT connections to the same port; do not run an external reader on the same channel.

### USB Direct

Connection modes:

- **Auto USB** (default): probe-rs first. Windows x64 may fall back only under the strict conditions below; Linux/macOS never switch automatically to SEGGER Native.
- **probe-rs**: probe-rs only, without fallback.
- **SEGGER Native**: explicitly use supported, installed J-Link software. Windows x64 retains the strict driver-interface checks; Linux/macOS x64 and arm64 support is experimental, see below.
- **J-Link Bridge**: connect to an already running local bridge.

1. First opening RTT defaults to **Auto USB** and asynchronously enumerates USB probes once without attaching to the target or reading RTT channels. Janus selects a single available probe; if several are available, choose one. Returning from another page preserves the current draft. Switching USB backends or clicking **Scan probes** refreshes the list. Before reading channels or connecting, close any IDE or debugger that owns the probe.
2. Type the chip name or select a match from the dropdown. Address Auto first checks an exact chip database entry, the optional SEGGER firmware vector hint, the address previously verified for the same probe/chip/core during this run, and applicable RAM bases. Only if none match does Auto search known permitted RAM for the selected core (up to 4 MiB per search; no new read chunk after 15 seconds). Quick locate checks the short list only, without a RAM search. Multiple short-list matches are an error. A RAM search returns the first fully validated block without checking for additional blocks. If no block can be located or the firmware has multiple blocks and you need a specific one, use Choose ELF/AXF in the Control block address dropdown to open the file picker and select a matching firmware file with `_SEGGER_RTT`, or enter the address manually. The file picker filters ELF/AXF files; Janus validates and resolves the symbol in the background, displays only its hexadecimal address, and clears the previous address on a new selection, failure, or cancellation. The original selected file is retained internally only as the matching source for defmt. The control block address, Up, Down, and additional Up fields share one column. Pick a common debug rate or enter a custom rate in kHz. After reading channels, select multiple additional Up channels from the dropdown or type comma-separated channel numbers. The primary Up channel is not added twice. The window status bar shows the verified Up/Down channel numbers, with enabled channels accent-filled and inactive channels outlined, the actual rate (and known maximum), and the control block address. Channel names and capacities in the selectors come from the target firmware, not fixed examples.
3. **Debug speed (Auto/kHz)** defaults to Auto. After normal J-Link SWD attachment, Janus finds the maximum accepted clock within 100–50000 kHz (up to 16 configuration checks), starts at approximately half that maximum, capped at 4000 kHz, and checks two consistent read-only channel catalogs. If a recoverable communication error occurs, it tries bounded lower rates; it does not consume RTT data during this check. For the tested nRF54L15 DK the measured maximum is 2000 kHz, so Auto selects 1000 kHz. Other probes use conservative Auto rates without claiming a maximum. Enter a manual rate from 100 to 50000 kHz if required; unsupported or mismatched manual rates fail with an explicit error rather than silently falling back. The channel catalog displays actual speed and known maximum, with the detection ceiling identified when reached. A stable metadata check does not guarantee lossless capture.
4. Click **Read channels** to list the numbers, names, and buffer sizes of initialized channels, or enter known channel numbers directly. Up is target to host; Down is host to target. Leave a direction blank or select **Disabled** to turn it off. The default is Up 0 with Down disabled.
5. Click **Connect RTT** to open a dedicated session. Janus uses one native session per probe, with one primary Up and one Down channel. To monitor other Up channels in parallel, enter their comma-separated numbers in **Additional Up channels**, for example `1,3`. Each appears as a separate `Up N` label in the I/O log. Only the primary channel is passed to defmt, VT100, protocol decoding, legacy DAT/LOG recording, and automation. Select JCAP in the recording panel to capture the original typed traffic, including additional Up channels. See [Recording and replay](tools.en.md#recording-and-replay). To change channels, disconnect and return to **New connection**. Reading the channel list does not consume Up data. The connected status bar reports the active session selections, not another connection draft. Hover the compact indicators to see all channels; disconnect clears the live indicators.
6. USB Direct normally uses probe-rs. On Windows x64, a narrowly scoped fallback can use an already installed compatible J-Link DLL with the existing SEGGER driver (see below). The local bridge remains available. Linux may need udev permissions. Follow the [probe setup instructions](https://probe.rs/docs/getting-started/probe-setup/) for each platform.

### USB driver troubleshooting (Windows)

Janus checks the selected J-Link USB interface's existing driver binding without modifying it. A failed **Read channels** or **Connect RTT** action can distinguish a verified missing driver (PnP problem code 28), an active non-WinUSB binding, a compatible WinUSB binding, a confirmed local reservation, or an unknown/ambiguous interface. The driver status is an observation, not proof that the USB open failure was caused by that driver. Compatible does not guarantee access. No OS error code is fabricated when the SDK does not supply one. On other platforms Janus does not display Windows-specific driver instructions.

`open failed: open probe: USB Communication Error` is raised before target attach and RTT control-block access. Changing the control-block address, Up/Down selection or chip does not fix that stage. Check the diagnostic number in [Settings → Application logs](settings.en.md#diagnose-an-error). If official SEGGER tools already work, keep the existing driver. USB Direct through probe-rs needs WinUSB; follow the [official probe-rs J-Link setup guide](https://probe.rs/docs/getting-started/probe-setup/#segger-j-link) only if you explicitly want to change the driver. A driver change may affect SEGGER tools. **J-Link Bridge** remains a separate explicit choice with the official RTT-enabled session and its local port (default 19021). Avoid concurrent readers on the same channel.

### Existing SEGGER driver fallback (Windows x64)

- USB Direct tries probe-rs first. Only a matching, explicitly recognized USB claim-interface incompatibility together with a uniquely identified healthy SEGGER driver binding permits the fallback. Ordinary failures, unknown bindings and ambiguous probes do not trigger it.
- Janus automatically discovers installed J-Link software in standard `Program Files\SEGGER` locations and from official SEGGER installation records. An officially registered custom installation on a local fixed drive, including a non-system drive, needs no manual path configuration. A unique, safely verified official machine-current installation takes priority. The registry only supplies candidate directories: Janus then verifies the local drive, protected file/directory identity and permissions, absence of reparse paths, exact DLL version 9.80.0.0 and approved leaf signature, and a dynamically locked file hash before loading. Duplicate references to the same physical file are deduplicated; unresolved conflicts, unknown versions and untrusted locations fail closed. There is no arbitrary manual DLL path or full-disk scan. Janus does not bundle, download, install, or update the driver or DLL, switch drivers automatically, or reset/halt the target as part of this fallback.
- For fallback use, choose core 0 and an explicit control block address (manual hex or resolved from a matching ELF/AXF). Auto/Quick address discovery is not available on this backend. Auto debug speed uses a conservative 1000 kHz without claiming a measured maximum.
- **Read channels** remains a probe-rs metadata-only operation, because starting vendor RTT to inspect channels can consume logged data. If probe-rs cannot read the channel catalog, enter known Up/Down channel numbers manually and click **Connect RTT**. Select no Down for read-only use. The fallback does not silently switch to Bridge.
- The Windows x64 isolated vendor worker was physically verified with J-Link software 9.80 and RTT PING/PONG. Official registry installation records were also observed on the local machine; custom installation on a non-system drive is covered by discovery fixtures, not by a separate physical installation test. Older hardware/driver combinations (including J-Link 9.60) have not been physically verified. Linux and macOS do not load the Windows DLL; explicit SEGGER Native uses the corresponding platform library and has not been hardware-validated on those platforms.
- Successful fallback is recorded at Info level in the local application log, with a diagnostic ID and installation-source category, not the raw installation directory or registry value. In **Settings → Storage → Application log folder**, look under `log/app/diagnostics-v1/slot-NN/NN.log`. Use the incident ID to correlate a failure with its record.

### Linux/macOS SEGGER Native (experimental)

1. Install J-Link software 9.80 yourself through the official channel. Linux x64/arm64 only loads the protected `/opt/SEGGER/JLink_V980/libjlinkarm.so`, with bounded same-directory symlinks. Trust is based on administrator-controlled installation, file permissions, ELF architecture and dependency checks, not independent SEGGER signature authentication. macOS x64/arm64 only loads `/Applications/SEGGER/JLink_V980/libjlinkarm.dylib`, checking the Apple Developer ID Application signature (certificate organization SEGGER Microcontroller GmbH), architecture, dependencies, path and ACL.
2. Explicitly select **SEGGER Native**, choose the probe and chip, enter core 0 and a hexadecimal control-block address or select a matching ELF/AXF. Enter known Up/Down channels and click **Connect RTT**. Native does not support standalone Read channels or automatic/quick control-block location; Auto debug speed is a conservative 1000 kHz.
3. The isolated worker checks the actual library version and identity; parent and child lock and recheck the file hash. It does not scan the disk, load arbitrary Unix installation directories, automatically install firmware/drivers/software, download gated files, or reset/halt the target. Use local diagnostic IDs to troubleshoot; logs omit raw payloads and private paths.
4. POSIX backends have software-level tests, but no real Linux/macOS official library or USB hardware validation. For established workflows, prefer probe-rs or Bridge. Compatibility with older J-Link hardware or software versions has not been established.

### defmt logs

In USB Direct, choose the firmware’s matching ELF and an Up channel, then enable **defmt** before connecting. Use **defmt** in the session to switch between decoded logs and raw I/O. The decoder supports raw and rzCOBS encodings declared by the ELF. Recording and other parsers still receive the original bytes. If raw decoding loses synchronization, reconnect; rzCOBS can recover at the next frame boundary.

### Lua automation

Grant access to an already connected RTT session on the Lua page, as the current device or an additional device. Lua reports its transport as `rtt`; use the generic byte and protocol APIs. Do not grant write access to a read-only USB session. RTT has no persistent automation device binding, and Lua does not open probes.

### MCP debugging

With **Access connected RTT sessions**, a client can attach to a session already opened in Janus, read its primary Up channel, and write to its selected Down channel if permitted. It does not take over the probe or open connections. See the [MCP tool reference](mcp-tools.en.md#tools).

## Things to know

- For ANSI/VT100 output, use the icon next to the receive/transmit title to switch to the terminal. A USB session without a Down channel displays output without sending keystrokes.
- If the bridge connection fails, check the J-Link debug session and its local port. For USB Direct, check probe ownership, the chip and core, and that the firmware has initialized RTT. Closing Janus’s bridge connection does not stop the IDE’s debug session.

Capture tip: a continuously producing target may overflow a ring before any reader connects. Start measurement after draining old data; compare target sequence and drop counters over the same window. Active RTT reading no longer waits for a command before every chunk; an empty ring still uses bounded idle polling.
