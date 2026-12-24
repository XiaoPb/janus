# Serial and VT100

## Open and use

1. Open **Serial → Connect serial**. Choose an OS port from the list; COM9 is a port identifier, while a driver vendor or product name just helps identify it. After plugging or unplugging hardware, rescan. If several adapters have the same name, identify the actual port before opening it.
2. Match baud rate, data bits, parity, and stop bits to your device or firmware. A common example, `115200 8N1`, means 115200 baud, eight data bits, no parity, and one stop bit. It is not a universal default.
3. Choose receive framing. **Lines · LF** waits for LF and buffers an unfinished line, with a 4096-byte line buffer limit. Changing framing clears unfinished data from that buffer. Choose **Raw blocks** for binary data without line breaks. These are read chunks, not protocol frames.
4. Connect to open the port's own tab; verify the applied settings and activity in the status bar. A successful connection does not mean the device transmits on its own. If you adjust parameters via the session's parameter control, edited values are not applied until the change succeeds.

You may enter a baud rate manually; the presets are shortcuts, not hardware limits. Janus accepts positive 32-bit unsigned integers (1–4294967295). Supported rates depend on the adapter, operating-system driver, and device. A driver rejection or mismatching readback is not a successful setting. Driver acceptance does not establish the measured line rate, data integrity, or whether the peer supports that rate.

The six UART indicators appear in Connection parameters when the device sidebar is open, or in the bottom status bar when it is closed. CTS, DSR, DCD and RI are read from the port. DTR and RTS show the last command acknowledged by the port for this connection; they are not pin measurements. With RTS/CTS selected, RTS belongs to the driver: manual RTS is disabled and its indicator shows automatic/unknown, not the stale manual level. Hover a light for its state. The indicators do not change the lines. With the device sidebar closed, use the Parameters gear in the terminal toolbar to access the same row of DTR, RTS, Break, and read-status controls.

Choose None, XON/XOFF or RTS/CTS for flow control. None is the default for older settings. Software flow may consume `0x11/0x13` as control characters rather than payload. Hardware flow requires a supporting driver and wiring; a successful driver readback is not an electrical handshake test. A failed configuration never appears as applied.

![Serial connection settings](../images/uart-connect.jpg)

*Before connecting, choose the port and set serial parameters.*

## Send, filter, and record

| Task | How |
| --- | --- |
| Send text | Choose Text, a character encoding, and a send ending (None, LF, CR, or CRLF). ASCII `PING` with CRLF in UTF-8 sends `50 49 4E 47 0D 0A`. Pick the ending required by the device. |
| Work with binary data | Switch to HEX. Two digits form one byte. Odd-length manual HEX sends are zero-padded on the left: `ABC` sends `0A BC`; ASCII `AB` is not the same as byte `AB`. |
| Read non-UTF-8 text | The character encoding menu offers UTF-8, GBK, GB18030, Big5, and Shift-JIS. Choose the matching encoding; use HEX if the source encoding is unknown. |
| Find selected lines | Ctrl+F (⌘F on macOS) opens session Find. Combine text, extended byte patterns, or regex rules with all/any matching. Regex applies to individual lines. Clear the filter to restore the view; it does not change incoming bytes. |
| Save traffic | Export saves the visible scope; continuous Recording writes separate files. Raw traffic and decoded protocol CSV have separate paths. Data and Storage settings show the current root. |
| Send periodically | Configure periodic sending in the regular session. An active task keeps going when you switch tabs. Stop it explicitly or disconnect; leaving the tab does not stop it. |

Loopback exercise: with a pre-existing virtual port pair, open each end at the same settings. Send `PING` with LF from end A; end B should show the text. Switch to HEX to confirm the final `0A`. Simply opening one port does not generate an echo.

![Serial and VT100 screen](../images/uart.jpg)

*COM9 / COM10 virtual loopback: send PING and ECHO, then inspect PONG, echoed text, and the RX/TX counters.*

## VT100 and the regular log

The regular text log's ANSI/VT100 option displays SGR colors only. For a cursor and character grid, use the icon next to the UART log title to switch to **VT100 Screen**; it is unavailable in HEX mode. Click the dark, monospaced terminal to focus it and type directly. Enter, Backspace, and arrow keys send terminal input, while the device decides whether to echo it. The display handles common cursor movements, erasing, and basic/high-intensity foreground colors; it is not a local shell.

Uncommitted input-method composition is local. Drag to select or double-click to select a word in the visible grid, then right-click Copy or use Ctrl+C / ⌘C; copying sends no bytes. VT100 does not paste into the terminal, keep scrollback, or send automatic terminal replies. Clear only clears its screen, and switching back restores the regular log and prior draft.

![VT100 terminal on the COM9 virtual port](../images/uart-vt100.jpg)

*VT100 screen: ANSI colors and terminal text sent over COM10 are displayed on COM9. Focus the character grid to type.*

## Things to know

- **Missing port:** Rescan and check OS device enumeration. An occupied port may belong to another program or an RFC 2217 listener in Janus.
- **No visible data:** Confirm the device is transmitting. Use Raw blocks + HEX to distinguish waiting for LF from no bytes coming in, and clear any active filter.
- **Garbled or no echo:** Verify physical serial settings before changing encoding and line endings. A focused VT100 cursor does not mean the remote device has echo enabled.
