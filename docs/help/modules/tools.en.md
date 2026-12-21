# Toolbox and local calculators

## Open and use

Select a tool from the Toolbox to open its tab. Selecting it again focuses the existing tab rather than creating a second task. Drag tiles to set their order; opening a tool does not reset that preference. A non-pinned tool tab can be detached into its own window and returned to the main workspace by closing that window.

HEX, CRC, Baud Rate, Timer, and Text Codec are local utilities. Automation and OTA use explicitly selected device routes. The GH3220 offline tool uses synthetic test fixtures only.

![Toolbox screen](../images/tools.jpg)

*Open converters, calculators, automation, or firmware tools from the toolbox.*

## Converters, calculators, and stopwatch

| Tool | Input and output | Example |
| --- | --- | --- |
| HEX | Encodes text as UTF-8 bytes shown in uppercase with spaces. Decoding accepts full byte pairs with optional ASCII whitespace and requires a valid UTF-8 result. | `Hi` → `48 69`; `FF` is not valid UTF-8 text. |
| CRC | Computes CRC-16/MODBUS in ASCII or HEX mode (initial value `FFFF`, reflected polynomial `A001`). Shows the numeric result and low-byte-first transmission order. ASCII mode rejects non-ASCII text. | ASCII `123456789` → `0x4B37`, wire order `37 4B`. |
| Text Codec | Encodes UTF-8 text as standard Base64 and decodes canonical, correctly padded Base64 to UTF-8 text. It is not an arbitrary binary viewer or a Base64URL decoder. | `Hi` ↔ `SGk=`. |
| Baud Rate | Input clock Hz, divider, oversampling, and target rate as positive integers. Effective divisor = divider × oversampling. Actual rate = clock ÷ effective divisor. Difference = actual − target. | `8000000 / 69 / 1`, target `115200`: about `115942.03` baud and `+0.64%` error. |
| Timer | Local stopwatch. Start/pause excludes time spent paused; reset clears accumulated time. | Use it to observe elapsed time, not to schedule sends or measure an on-wire baud rate. |

HEX, CRC, and Base64 validate the **input text** length of 1–4096 UTF-8 bytes; spaces and digits in HEX input count toward that length. Invalid input does not reuse the previous result. Baud Rate is a calculator and does not change live UART settings.

![Data converters](../images/tools-converter.jpg)

*HEX-to-text decodes 4A 61 6E 75 73 to Janus (5 bytes) locally, without writing to a device.*

## Device tools

- [Automation](automation.en.md): device-scoped timers, sequences, rules, and Lua; opening the editor or a preview sends nothing.
- [Firmware update](ota.en.md): SMP / MCUmgr and Goodix BLE tasks; verify the target and package before starting.
- [GH3220 offline production tests](factory.en.md): validate a plan, threshold rules, and synthetic channel readings without connecting to hardware.

## Things to know

If converted HEX or Base64 cannot be read as text, check the format first, then check whether the underlying bytes are UTF-8. Keep non-text data in HEX. When CRC values disagree, distinguish ASCII from hexadecimal bytes (text `12` is `31 32`, while HEX `12` is one byte), then verify the algorithm and byte order. Local calculation results are not evidence of successful device I/O.
