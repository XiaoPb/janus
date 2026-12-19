# RTT

## J-Link Bridge

1. Start an RTT-enabled debug session in your local IDE or J-Link tool.
2. Select **RTT** in the Janus sidebar, set **Port** if your bridge uses a different port, then click **Connect RTT**. The session opens in the RTT workspace, not in the TCP tab list.
3. Read output from default channel 0. To send, enter text or HEX that your firmware expects. You do not need to send anything to view logs.

## Channel and byte stream

- This version uses channel 0 of the local J-Link bridge. The host is fixed to `127.0.0.1`. The default port is `19021`; enter a port from 1 to 65535 to match the local bridge. The bridge path uses default channel 0 only.
- Text and HEX use the same raw byte stream. A received chunk does not necessarily correspond to a frame. Open separate local J-Link sessions on distinct ports. Janus prevents two active RTT connections to the same port; do not run an external reader on the same channel.

## USB Direct

1. Close any IDE or debugger that owns the probe. Choose **USB Direct**, click **Scan probes**, and select the probe.
2. Enter the probe-rs target name, core index, and hexadecimal control-block address (for example, `0x20000000`), or choose the ELF matching the running firmware. Janus reads `_SEGGER_RTT` from it; it does not flash the ELF.
3. Click **Read channels** to list the numbers, names, and buffer sizes of initialized channels, or enter known channel numbers directly. Up is target to host; Down is host to target. Leave a direction blank or select **Disabled** to turn it off. The default is Up 0 with Down disabled.
4. Click **Connect RTT** to open a dedicated session. Janus uses one native session per probe, with one primary Up and one Down channel. To monitor other Up channels in parallel, enter their comma-separated numbers in **Additional Up channels**, for example `1,3`. Each appears as a separate `Up N` label in the I/O log. Only the primary channel is passed to defmt, VT100, protocol decoding, raw file recording, and automation. To change channels, disconnect and return to **New connection**. Reading the channel list does not consume Up data.
5. J-Link USB Direct on Windows requires a compatible WinUSB interface; use the local bridge to keep the existing driver. Linux may need udev permissions. Follow the [probe setup instructions](https://probe.rs/docs/getting-started/probe-setup/) for each platform.

## defmt logs

In USB Direct, choose the firmware’s matching ELF and an Up channel, then enable **defmt** before connecting. Use **defmt** in the session to switch between decoded logs and raw I/O. The decoder supports raw and rzCOBS encodings declared by the ELF. Recording and other parsers still receive the original bytes. If raw decoding loses synchronization, reconnect; rzCOBS can recover at the next frame boundary.

## Lua automation

Grant access to an already connected RTT session on the Lua page, as the current device or an additional device. Lua reports its transport as `rtt`; use the generic byte and protocol APIs. Do not grant write access to a read-only USB session. RTT has no persistent automation device binding, and Lua does not open probes.

## MCP debugging

With **Access connected RTT sessions**, a client can attach to a session already opened in Janus, read its primary Up channel, and write to its selected Down channel if permitted. It does not take over the probe or open connections. See the [MCP tool reference](mcp-tools.en.md#connected-rtt-sessions).

## Things to know

- For ANSI/VT100 output, use the icon next to the receive/transmit title to switch to the terminal. A USB session without a Down channel displays output without sending keystrokes.
- If the bridge connection fails, check the J-Link debug session and its local port. For USB Direct, check probe ownership, the chip and core, and that the firmware has initialized RTT. Closing Janus’s bridge connection does not stop the IDE’s debug session.
