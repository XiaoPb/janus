# Device protocols and recording

## Open and use

Available device protocol commands appear before live plots, functions, and CSV recording. Select the intended device and protocol before sending a supported command; opening a plot or recording does not itself send commands.

1. Connect a device. In **Device protocols → Protocol binding**, choose the session and a protocol. For a TCP server, select the actual client session. For BLE, identify both the service UUID and characteristic UUID for the protocol RX and TX paths; similar names are not enough.
2. Establish whether the device sends UTF-8 lines or raw binary. Use **Try decode** where available. A text preview can add a line ending, but a live text stream needs real line-ending bytes. In a hex preview enter byte pairs; do not transmit the hex characters themselves as device data.
3. Select **Apply binding**. The bound-device list lets you reopen the corresponding protocol tab. The session sidebar can also bind a waveform parser when you save it. Preview does not send a command, change the binding, or write a CSV. Applying a changed rule resets the parser; buffered bytes from the old binding are not carried forward.
4. Open a live chart, choose the same session and function, and select lines from the chart's channel picker. Use the protocol tab to stop or restart CSV recording. For an exact copy of the source bytes, start a separate recording in the device session.

## Choose a parser

UDP tabs use passive message parsing: text can treat the datagram end as its final line boundary; binary parsers never receive an added byte. Incomplete frames finish within that datagram and cannot join a later datagram or a different sender. Multi-source listener fields include the actual peer, so live plots and field CSV keep senders distinct. JCAP records empty raw datagrams without inventing parsed samples. UDP still does not support GH/RPC request transactions. Independently authorized MCP/Lua can open dedicated datagram sessions without borrowing this local tab or its generic protocol binding. See [MCP tools](mcp-tools.en.md) and [Lua APIs](../../guides/lua/en/api.md).

| Incoming data | Select | Decoded output |
| --- | --- | --- |
| Human-readable logs or a single `key=number` per line | Plain text | Log text or one numeric channel per key/value line |
| Fields in fixed columns, e.g. `1,,3,ok` | Delimited | Mapped text/numbers plus auto-named unmapped numeric columns |
| Lines with prefixes, units or optional fields | Regular expression | Explicitly mapped captures; numeric and text fields can coexist |
| One JSON document per line | JSON Lines | One JSON number at the configured pointer per binding |
| Multiple numbers or waveform labels in one line | Wave Text / Wave Regex | Multiple numeric channels for plotting |
| Little-endian float32 values terminated by a fixed marker | JustFloat | One set of numeric channels per accepted frame |
| Fixed-width fields with known signedness and byte order | Wave Binary | Numeric channels in record order |
| COBS/SLIP-framed MessagePack, TLV or JSON; multi-field JSON with LF/CRLF | Native frame | Explicitly mapped numeric, text, byte and derived fields |
| Known GH firmware or a device with generic RPC frames | GH µProtocol / GH RPC / RPC | Binary frames; the GH variants also decode known sample/control formats |

Changing a parser does not change baud rate, BLE notifications, or the TCP connection role. The terminal's HEX/text display and selected character encoding do not transcode incoming bytes for the protocol parser.

![Device protocols and recording screen](../images/protocols.jpg)

*The delimiter preview maps 23.7,48.2,101.3 to three numeric fields, ch0, ch1, and ch2, before applying the rule.*

## Text protocols

These formats accept LF (`0A`) or CRLF (`0D 0A`); CR alone does not end a line. Transport reads can split a line or even a UTF-8 character. The maximum line body is 64 KiB. Invalid UTF-8, short unfinished lines and oversized lines do not yield numbers; after a size overflow decoding resumes on the next line.

- **Plain text (`plain-text`)**: no parameters. Split a complete line at its first equals sign, trim the key and value, and parse one finite decimal number, allowing fractions and exponent notation. `temp=23.5` produces the channel `temp` with value 23.5. The key must be nonempty and contain no control characters. `Boot OK` stays text, while `temp=23.5 C` and `a=1,b=2` are not valid numeric lines.
- **Delimited (`line-delimited`)**: the default delimiter is a comma. You can use a literal such as `|` or `::`, or enter literal `\t` to select Tab. This is **not a CSV quote parser**: a quoted comma still splits a column. Empty columns keep their positions. Explicit mapping starts at **1** and is comma-separated, e.g. `1:temperature,3:state:text`. Omit the third part or specify `number` for finite numeric conversion; use `text` to preserve the original field. A blank mapping still emits numeric columns by **zero-based physical position** (`ch0`, `ch1`, …). Given the example mapping and `23.5,,OK,7`, the output is `temperature=23.5`, text `state=OK`, and `ch3=7`; the empty second column does not shift the fourth. The UI accepts up to 32 explicit mappings and the decoder supports up to 256 columns. Invalid values or unavailable mapped positions give diagnostics without suppressing other valid fields. For alphabetic placeholders and named fields, see [Mixed-log payloads and field names](#mixed-log).
- **Regular expression (`line-regex`)**: Rust regex, one physical line per match attempt. Configure at least one mapping in the form `group-number-or-name:alias[:number or text]`; groups start at 1 (not group 0), and aliases must be unique. The first match is used. Example pattern `^T=(?<t>-?[0-9]+[.][0-9]+)C,(.+)$` with mapping `t:temp,2:tag:text` turns `T=-3.5C,bench` into `temp=-3.5` and text `tag=bench`. Anchors are optional for matching a substring. An unmatched line yields no row; a mapped optional group that did not participate gives a missing-field diagnostic. Backreferences and lookaround are not accepted, and matches do not span lines.
- **JSON Lines (`json-lines`)**: one complete JSON value per line, not pretty-printed multiline JSON. Use one JSON Pointer and one output channel; defaults are `/value` and `value`. For `{"sensors":[{"t":23.5}]}`, `/sensors/0/t` returns 23.5. Array indices are zero-based. Escape a key slash as `~1` and a tilde as `~0`; an empty pointer selects the root (e.g. `42`). Only a finite JSON **number** is accepted. Numeric strings, booleans, null, objects/arrays at the selected path and missing paths do not produce a plot point. This is JSON Pointer, not JSONPath (`$.value`).

## Waveform protocols

### Wave Text and Wave Regex

Both accept UTF-8, delimit records with CR, LF or CRLF, ignore empty lines, and limit the body to 4096 bytes. Numbers must be finite; a binding accepts up to 32 distinct channel names.

- **Wave Text (`wave-text`)**: commas, semicolons, spaces, or tabs separate values. `1,2.5,-3e-1` yields `CH1=1, CH2=2.5, CH3=-0.3`. With labels, `adc=0x3FF temp:-0b101` yields `adc=1023` and `temp=-5`. Labels begin with a letter or underscore and can also contain digits, dots and hyphens, up to 128 bytes. A single leading group prefix is supported, e.g. `pid:1,2,3` still yields `CH1–CH3`. Other mixtures of named and bare fields and duplicate labels are rejected. An empty slot between commas or semicolons keeps its channel position without producing a point.
- **Wave Regex (`wave-regex`)**: there is no mapping box. With capture groups, only the first match is used. Named groups supply names and unnamed groups are labeled by capture position: `T=(?<temp>[-\d.]+)C H=(\d+)%` on `T=24.5C H=60%` gives `temp=24.5` and `CH2=60`. Nonparticipating optional captures stay missing without shifting other names. A captured alphabetic placeholder leaves a gap; other invalid numeric captures can reject the row. Without capture groups, all nonoverlapping matches are collected as `CH1`, `CH2`, … in match order. The default pattern suits simple decimals; for exponents or base prefixes, match the whole token. Captured values accept the same numeric syntax as Wave Text, including signed 0x/0b.

### JustFloat and Wave Binary

- **JustFloat (`justfloat`)**: one to 32 IEEE-754 float32 values, in **little-endian** order, followed by the four-byte marker `00 00 80 7F`. The first marker after binding only synchronizes the decoder and produces **no sample**. You can send an initial marker alone. Reproducible bytes: `00 00 80 7F 00 00 28 42 00 00 80 7F` → `CH1=42`. After synchronization each frame must contain a positive multiple of four payload bytes. NaN, infinity, oversized and malformed frames are not plotted; the next marker establishes a boundary again. The marker is not a float value in the payload. There is no CRC or size field, so not all same-length corruption is detectable.
- **Wave Binary (`wave-binary`)**: fields are tightly packed, with no native alignment, implicit padding, length field, or checksum. Little-endian is the default. `<` selects little-endian; `>` or `!` selects big-endian for subsequent fields. Prefix a field with a repeat count, as in `<3h`. The payload is at most 256 bytes with up to 32 numeric fields. The optional sync header is zero to 16 hex bytes; ASCII spaces between pairs are allowed and the header does not count against payload size. Each record needs the header when configured. Without a header, the first received byte must already start a record; a header only helps to recover on record boundaries and does not validate the payload.

| Layout symbol | Data type |
| --- | --- |
| `b/B`, `h/H` | Signed/unsigned 8-bit and 16-bit integers |
| `i/I`, `l/L`, `q/Q` | Signed/unsigned 32-bit, 32-bit and 64-bit integers |
| `f/d` | Finite IEEE-754 32-bit and 64-bit floats |
| `x` | Skip one byte; does not allocate a channel |

Example: layout `<hhHf`, sync `AA 55`, bytes `AA 55 FF FF 02 00 03 00 00 00 28 42` give `CH1=-1, CH2=2, CH3=3, CH4=42`. This is a 10-byte payload and a 12-byte record. Plots use `f64`; 64-bit integers requiring more than 53 bits of precision can round. Record the raw bytes if those exact bits matter.

## Native frame

This stream RX parser frames bytes first, then decodes one MessagePack container, TLV list or JSON document per frame. Existing single-pointer JSON Lines and saved rules are unchanged. It does not auto-detect protocols, encode commands, send data, or grant device access. UDP/MQTT message parsing does not currently support this format.

- Set framing to `cobs` (actual `00` delimiter), `slip` (`C0` delimiter; `DB DC` and `DB DD` escape `C0` and `DB` respectively), or `line` for JSON only (actual LF/CRLF; CR alone is not a delimiter). Empty separators/lines are ignored; other invalid JSON documents are errors. Maximum encoded frame size is 4096 bytes including the delimiter. Invalid, oversized or unfinished frames yield no sample; after an error, decoding resumes at the next boundary and clears all derived histories.
- Explicit flat string-key MessagePack mapping: `msgpack;ax:x;ay:y;s/text:state;d/bin:raw`. Array mappings declare consecutive indices from zero, e.g. `msgpack;[0]:x;[1]/text:label`. Finite float32/64 and integers exactly representable as float64 are accepted; inexact integers such as 9007199254740993, NaN and infinity reject the whole frame. Nil or omitted mapped fields produce no value, never zero. Unknown/duplicate keys, nested values, type mismatch and trailing bytes reject the frame. UTF-8 text is retained; binary fields become uppercase HEX text.
- TLV: `tlv-le;1/i16:x;2/f32:y` or `tlv-be;1/i16:x;2/f32:y`. Each item has a one-byte tag, one-byte length and payload. Types: `i8/i16/i32/i64`, `u8/u16/u32/u64`, `f32/f64`, `text`, `bin`. Unknown or duplicated tags, invalid fixed lengths, invalid UTF-8 or inexact numeric values reject the complete frame.
- Multi-field JSON (`json`): map `json;"/sensor/0/ax":x;"/sensor/0/ay":y;"/state":label:text`. Quote each RFC 6901 JSON Pointer as a JSON string; array indices start at zero, `~1` denotes `/`, `~0` denotes `~`, and the empty pointer `""` addresses the whole document. Numeric is the default; append `:text` to accept strings and decode JSON escapes. Unmapped fields are ignored; absent/null mapped fields have no value. Numeric strings, wrong mapped types, duplicate object keys (including unmapped keys), invalid JSON/UTF-8 and a trailing second document reject the entire frame. Integer tokens must fit signed/unsigned 64 bits; mapped integers must be exactly representable as `f64`. Floating tokens are interpreted as finite `f64`.
- Declare all raw fields before independently named derivatives. No derivative chaining, arbitrary script execution or implicit endian inference. Up to 32 source and derived fields combined; the mapping is limited to 4096 bytes.
  - Affine: `x>scaled:0.5:1` computes `x×0.5+1`. Difference: `x>dx:1:0:diff` subtracts successive valid transformed values from the same binding; initial, missing or invalid records and binding resets break the difference chain.
  - Moving average: `x>avg:1:0:mean:8` averages the last 8 consecutive valid affine-transformed samples; configure a window of 2–256 and no output is emitted until it fills. Missing/null inputs or affine overflow clear that output's history; invalid frames, finish or rebind clear all derived histories. No zero fill, previous-value fill or interpolation.
  - Explicit unit conversion: `x>mv:unit:V:mV` (input 1 V, output `mv=1000`). Units are case-sensitive and must share a dimension: voltage V/mV/uV; current A/mA/uA; time s/ms/us; frequency Hz/kHz/MHz; length m/cm/mm/km; speed m/s, km/h; acceleration g, m/s^2 (standard gravity 9.80665 m/s², not grams); angle deg/rad; angular speed deg/s, rad/s; temperature C/F/K; pressure Pa/hPa/kPa. There is no inferred unit or implicit conversion. Overflowed derived values are omitted, without changing raw fields.
- Four HEX previews:
  - COBS + `msgpack;ax:x;ay:y`, `0A 82 A2 61 78 01 A2 61 79 02 00` → `x=1,y=2`.
  - SLIP + `tlv-le;1/i16:temp`, `01 02 F6 FF C0` → `temp=-10`; its big-endian counterpart `tlv-be;1/i16:temp`, `01 02 FF F6 C0` gives the same value.
  - SLIP + `msgpack;[0]:x;[1]/text:label`, `92 2A A2 4F 4B C0` → `x=42,label=OK`.
  - LINE + `json;"/x":x;"/y":y;x>mv:unit:V:mV;x>avg:1:0:mean:3`: the device sends `{"x":1,"y":2}` followed by LF. The preview still accepts complete HEX bytes `7B 22 78 22 3A 31 2C 22 79 22 3A 32 7D 0A` → `x=1,y=2,mv=1000`; `avg` waits for three consecutive valid x samples.
- CSV retains the existing long-format `TimeMs,Field,Value,Text`. Mapped raw field names and values remain unchanged; emitted derivatives are written as separate fields. Missing values are not zero filled. Raw recordings are unchanged. Profiles are saved in the separate newer catalog without overwriting legacy catalogs.


For a reproducible live check, use COBS with `msgpack;ax:x;ay:y;x>scaled:0.5:1;x>dx:1:0:diff;y>dy:1:0:diff`, or SLIP with `tlv-be;1/u16:x;2/i16:y;x>scaled:0.5:1;x>dx:1:0:diff;y>dy:1:0:diff`. The screenshots use synthetic TCP loopback data, not a hardware measurement. Apply the rule before binding the source in the [online dashboard](dashboard.en.md).

![COBS complete-frame decoding and derivatives](../images/native-frame-cobs.jpg)

*An incomplete transport chunk creates no record. After the COBS `00` delimiter arrives, the complete record gives `x=192,y=4,scaled=97,dx=190,dy=-1`.*

![Native frame missing fields and difference state](../images/native-frame-missing.jpg)

*The following MessagePack record has nil x: x, scaled and dx are absent, while y=8 and dy=4 remain valid.*

![SLIP complete frame after escaping](../images/native-frame-slip.jpg)

*SLIP plus big-endian TLV restores escaped `DB DC` to payload `C0`, including when TCP splits the escape pair.*

Native frame is currently a receive parser in the application protocol workspace. MCP `protocol_catalog`/`protocol_bind` does not provide its binding contract and cannot directly bind it. Lua private decoding is distinct from a live-device protocol binding.

## GH and generic RPC

### GH µProtocol (GH3220)

- The binary envelope is `AA 11 | command (1 byte) | payload length (1 byte) | payload | CRC-8`. The payload can be up to 233 bytes (238 on the wire); CRC covers all preceding bytes, polynomial 0x07 with initial value 0xFF. A frame may span transport reads. Invalid lengths or CRCs never produce samples.
- Command `0x0B` carries sample data. Its eight-byte header includes the function ID, data-type flags, a 32-bit big-endian channel mask, package type, and body length. Channel count is the number of set bits (zero gives one), **not** the highest occupied bit. Data-type bits 0–6 specify acceleration, algorithm, AGC, ambient light, gyro, capacitance and temperature respectively. Gyro requires the acceleration flag. Each sample has an 8-bit Frame ID. The decoder accepts the protocol's uncompressed, compressed and spliced records. Compressed deltas need an established baseline; after a sequence gap, recover with a new absolute frame. Optional fields come from the flags rather than being inferred from surplus bytes. Example function IDs are 1 (HR), 6 (SPO2), and 7 (ECG); they do not identify channels.
- Data can include RAW (low 24 bits of each big-endian 32-bit word in uncompressed mode), optional ambient/capacitance/temperature values (unsigned big-endian 24-bit), accelerometer/gyro (signed big-endian 16-bit XYZ), packed AGC (little-endian 32-bit in uncompressed mode), algorithm and flag values. FIFO identifiers and AGC metadata are not ordinary signal traces. This sample format does not carry a sample clock.
- Version `0x19`, events `0x16` and function info `0x2C` are separate from sample records. Unknown commands do not become samples. The protocol tab exposes registered device actions such as version, functions, sampling and registers; operations do not run just because a parser is bound. If nothing decodes, check firmware mode, frame header/CRC and the actual BLE characteristics.

### GH RPC and RPC

- Both use the binary envelope `AA 11 | body length (1 byte) | body | checksum (1 byte)`. The checksum is the low eight bits of the sum of the body bytes, **not** the GH µProtocol CRC-8. The body has a type marker and a 1–31-byte key, plus optional invocation byte and non-final fragment index as indicated by the marker. Whole frames of up to 259 bytes can be received; transmit construction is limited to 240 bytes.
- **Generic RPC (`rpc`)** recognizes frame boundaries, checksum and key; parameters remain opaque bytes, with no GH sample extraction. **GH RPC (`gh-rpc`)** recognizes GH keys, validates indexed fragments and decodes typed little-endian signed/unsigned 8/16/32/64-bit parameters and 64-bit floating-point bit patterns, including scalars and arrays. An unknown key does not become a sample just because its checksum is valid. Fragments are grouped by key and invocation byte; indices start at zero and must be consecutive, with no index on the final fragment. Out-of-order, over-64 KiB and uncompleted groups after five seconds are not decoded as complete replies.
- The `G` sample payload must be a **single unsigned 8-bit array**. It carries varint/ZigZag fields and format-defined deltas; delta history starts over for each complete `G` payload. Each record has a Frame ID; optional fields include function ID, device timestamp, slot config, RAW, IPD, acceleration, algorithm, flags and AGC. Device timestamps are not host receive time. Built-in GH3036 function projection and recording require a usable function ID. Version and control responses are not plotted as samples.
- The two GH modes use different wire checks and sample formats even though both start with `AA 11`. An RPC invocation byte is not authentication.

## Read-only Modbus RTU / TCP client

In the existing Protocols page, select **Modbus RTU / TCP** beside Protocol binding. Use an already-open serial port or ordinary outbound TCP client. Do not probe an unfamiliar device or guess register addresses; this tool never scans, connects or polls automatically.

1. Start with a **fresh connection** (no prior raw write admission; serial must have 8 data bits and no XON/XOFF software flow). Reconnect after a previous send or an online serial setting change. Ordinary serial uses RTU; ordinary outbound TCP uses Modbus TCP. RFC2217, incoming TCP, UDP, BLE, MQTT and RTT are not eligible.
2. Select the device, then explicitly **Switch to Raw** if needed, which removes its parser binding. Enter the unit ID, function, **zero-based** start address, quantity and timeout (1–60000 ms), then click **Read** once. RTU permits units 1–247; TCP permits 1–247 or the conventional direct unit identifier 255. Broadcast unit 0 is not used. A manual's first holding-register number such as `40001` usually denotes address 0 in the PDU; check the device's own documentation.
3. Read mode offers only the four functions below. Writes and the local simulator are separate modes; there is no automatic polling or discovery in this manual mode. Status distinguishes queue admission, local TX, matched response, exception, timeout and failure. Local TX is not a device response. Results show address and bit 0/1, or exact unsigned 16-bit register values in decimal and HEX; signed, floating-point and word order are never guessed. Use pagination for larger replies.
4. Modbus claims that exact live session; raw sends, controls, rebinding and other automation/agent operations on it are blocked. Other sessions remain independent. Changing page does not release the claim. Explicit Release after a healthy read restores ordinary use; reconnect to claim it again. Timeout, invalid framing or uncertain link state require explicit disconnect/reconnect, never an automatic retry. A standard exception response is matched as an exception, not invented register data. TCP transaction IDs are issued consecutively from 1 and never wrap on the same connection. Only structurally valid earlier nonzero IDs are discarded; zero or future IDs invalidate the transaction.
5. Raw traffic remains available in the device log and JCAP; matched FC01–04 results are available to the dashboard and CSV through a separate Modbus source; they are never injected into the ordinary raw-stream decoder. RTU gates the next request on the host-observed minimum interval after the completed reply, from the confirmed serial framing (fixed 1.75 ms above 19200 baud), known response length, CRC and deadline. Within a reply, bounded chunks are checked by length, CRC and deadline; host inter-chunk delay is not taken as physical silence. OS batch reads do not expose each character time: strict t1.5 and physical RS485 timing are not certified, and reconnect cannot guarantee that external hardware never sends late bytes.

| Function | Data | Quantity | Example request PDU (HEX) | Example response PDU (HEX) |
| --- | --- | --- | --- | --- |
| 01 | Coils | 1–2000 bits | `01 00 00 00 08` | `01 01 A5` |
| 02 | Discrete inputs | 1–2000 bits | `02 00 00 00 03` | `02 01 05` |
| 03 | Holding registers | 1–125 words | `03 00 05 00 01` | `03 02 12 34` |
| 04 | Input registers | 1–125 words | `04 00 00 00 02` | `04 04 80 00 FF FF` |

RTU adds unit address and CRC16 (low byte first); TCP adds the MBAP transaction identifier, protocol ID zero, length and unit. These examples are only PDUs; the tool constructs the complete wire request. Tested against independent TCP loopback, a software RTU fixture and the Windows virtual COM9/COM10 pair with a synthetic read reply, not a physical RS485 device.

Independently granted MCP/Lua read-only masters use fresh dedicated sessions; they cannot borrow manual connections from this page, write registers, or manage the simulator. See [MCP tools](mcp-tools.en.md) and [Lua APIs](../../guides/lua/en/api.md).

## Modbus RTU / TCP confirmed writes

Select **Write** in the same Modbus page. Use a known device and its documented register map only. The connection and exact-session ownership rules above still apply.

1. Select the active UART or outbound TCP session, switch explicitly to Raw, and choose the unit, function, zero-based start address, raw value(s), and timeout. Enter coil values as 0 or 1 and register values as unsigned decimal 0–65535 or hexadecimal 0x0000–0xFFFF; for multi-value fields use separated values in address order. Quantity is derived from the values. No signed, float or device-specific word order is assumed.
2. Click **Preview**. No wire bytes are sent and no transaction is booked at this step. Review the exact connection, unit, function, address, count, raw values, and timeout. Confirm once within 30 seconds if everything is correct. Changing the draft, target, page, current binding/transaction, or expiration invalidates the preview. The service consumes the ticket once and rechecks the actual session and competing operations before queueing.
3. A matched write ACK echoes the function/address and original single value or multiple-value count. It is not a read-back and does not prove the device's final state. Standard exception, TX failure, timeout, malformed echo or uncertain connection are shown separately. A device may have applied a write even if the ACK is lost or a queued request times out; already-admitted bytes cannot be recalled. Reconnect and check its documented state manually; do not blindly repeat. RTU FC05/06 requests and successful replies have identical bytes: use an echo-free adapter because a local electrical/software echo cannot be distinguished from the remote reply. There is no automatic retry, scan, polling; agent writes require separate explicit grants.

| Function | Target | Quantity | Request PDU example | Matched ACK PDU |
| --- | --- | --- | --- | --- |
| 05 | Single coil | 1 bit | `05 00 05 FF 00` (on; off = 0000) | `05 00 05 FF 00` |
| 06 | Single holding register | 1 word | `06 00 05 12 34` | `06 00 05 12 34` |
| 0F | Multiple coils | 1–1968 bits | `0F 00 00 00 03 01 05` | `0F 00 00 00 03` |
| 10 | Multiple holding registers | 1–123 words | `10 00 00 00 02 04 12 34 80 01` | `10 00 00 00 02` |

These are PDU examples, not raw frames to send. The app builds the MBAP or RTU unit/CRC framing and verifies the corresponding echo/exception.

Agent-owned write-capable sessions require independent authorization and a one-time local confirmation in the main shell; read-only leases are never upgraded. See [MCP tools](mcp-tools.en.md) and [Lua API](../../guides/lua/en/api.md).

## Local Modbus TCP simulator

Choose **Simulator** in the same Modbus page. It is a separate local test server, not a connected physical device or a TCP-to-serial bridge.

- Configure only numeric loopback `127.0.0.1` or `::1`, port 0 for an assigned ephemeral port, a unit 1–247 or 255, and 1–4096 entries in each of the four tables. Click **Start** and use its actual bound endpoint in a separate local TCP client. Up to four clients are handled; partial frames and idle sockets are bounded.
- Default is read-only **for connected clients** (FC01/02/03/04). You may edit synthetic bit/register values in the local table view. Explicitly enable **Allow writes** before Start to allow FC05/06/0F/10 to modify only the simulator's in-memory coils and holding registers; invalid multiple writes are rejected atomically. Each page shows raw values, and status shows clients/requests/exceptions/writes. An unsupported function or out-of-range data receives a standard exception; malformed MBAP or wrong unit closes the peer.
- Click **Stop** to close the listener and clients. Switching pages does not stop it; an agent-owned simulator also stops on authorization/run termination. A running simulator blocks unattended update restart. Memory is discarded on Stop/restart and not persisted. No real device forwarding, public bind, RTU slave, or device TAB capture is provided. Use no real device addresses or production data for simulator tests.

## Plotting and CSV recording

- On a device protocol tab with a command list, the list comes first, followed by live plots where available and functions/CSV recording; command history remains last.
- Only successfully parsed **numeric** fields are plotted. Field order follows source column, capture or record order, or first appearance as appropriate. An omitted value is a gap, not a real zero on the plot. Errors, events and version replies are not samples. Keep **host receive time, device timestamp and Frame ID** separate when checking a capture.
- New bindings with CSV support arm recording by default; files are created on the first valid row. For GH, select recording functions and use the corresponding profile's columns. The protocol tab shows recording state and location. The configured storage root contains `data/<function>/`; filenames include function, device, protocol, a concrete live connection identifier and UTC timestamp, plus a segment suffix when needed. Identifiers prefer BLE MAC or platform device UUID, serial port, TCP/UDP host and port, RTT probe serial and channel or bridge address, and MQTT host/port and exact topic. A local connection ordinal is used if unavailable; long or escaped identifiers retain a readable prefix and stable digest. Filenames can contain device addresses; consider that before sharing files. Credentials, URL paths and query parameters are not used. Recording rotates before a segment exceeds the plot byte/row/cell budget (8 MiB, 100,000 data records, 2,000,000 cells including the header; up to 512 columns). Layout changes also create a new segment. A recording has a total limit of 4096 segments; reaching it explicitly stops the writer. A record which cannot fit stops recording with an explicit error and retains previously written segments. After stopping, wait for the writer to finish before opening the final CSV. A `.csv.partial` is not the final file.
- Text and waveform formats use the long table `TimeMs,Field,Value,Text`. Each field gets its own row. Fields from one sample can share `TimeMs` (host receive time in Unix milliseconds). A numeric field fills `Value`; a text field fills `Text` and uses 0 in `Value`. GH formats record a wide table per function using the profile's column order, one row per sample. An absent configured numeric value can be written as zero, not a device reading of zero.

For the Delimited example `23.5,,OK,7` the CSV can look like this (timestamps are illustrative):

```csv
TimeMs,Field,Value,Text
1700000000123,temperature,23.5,
1700000000123,state,0,OK
1700000000123,ch3,7,
```

## Things to know

- **Preview works, but no live lines:** check that the rule is applied, the selected session and RX path are active, and the required delimiter or sync bytes are present on the wire. JustFloat needs an initial marker. Select the matching numeric channels in the chart.
- **Shifted or missing values:** inspect the original bytes in HEX and compare field width, endianness, signedness, units and empty field positions. Stream gaps, disconnects and rebinding discard pending fragments rather than joining bytes from different runs. No-header binary formats cannot reliably recover from an insertion or deletion.
- **Need byte-for-byte evidence:** use the original device traffic recording as well. Decoded CSV omits wire checksums, incomplete/failed records and other raw bytes, so it cannot reconstruct a session exactly.

## Mixed-log payloads and field names

The controls below require a build containing mixed-log parsing. Earlier installers without Delimited format or Log prefix must be upgraded to configure these options. The first save in a new build copies prior drafts to the new catalog; the old catalog is left untouched for rollback.

A **Delimited** (`line-delimited`) rule uses one mapping mode at a time. Set **Delimited format** to **By column** or **By field name**, and pick the input segment under **Log prefix**.

- **By column position** (default; keeps existing rules compatible): mappings still refer to 1-based positions. Empty columns keep their positions; a missing value never shifts later columns to the left.
- **By field name**: for logs whose fields can arrive in any order. In **Field mapping**, separate entries with commas: `key:alias[:count][:number or text]`. Count defaults to 1 and type defaults to number; `state:status:text` declares one text value. Keys are case-sensitive, start with an ASCII letter or underscore, and may contain digits, underscores, periods, or hyphens. The payload supports `key=value`, `key:value` `[key]:value`, and `[key]=value`. A scalar uses its alias; fixed-width tuples use `alias_ch0`, `alias_ch1`, and so on. Separate fields with commas, spaces, or tabs. Use commas between slots within a field and supply exactly the declared slot count. For a final empty slot, include an extra delimiter comma: `raw:1,,` for two slots. Unmapped keys are skipped rather than consuming a configured field's slots. Configured keys that are absent stay absent. A frame requires at least one configured key. A configured key cannot repeat in the same frame.
- **Log prefix** defaults to **Whole line**. For a stable marker, choose **After marker** and enter a **Prefix marker**. Janus takes the text after the first exact occurrence and trims surrounding whitespace. For a variable prefix, choose **Regex capture** and enter a **Payload pattern** with the named capture group `payload`. If the marker or payload is absent, the line is skipped; there is no fallback to the whole line and the prefix timestamp is not plotted.
- **Numeric slots**: finite decimal numbers are parsed first, so `0`, `-0`, and exponent notation are real values. An empty slot or a numeric-slot token containing only ASCII letters (for example, `ld`, but not `NaN`, `Inf`, or `Infinity`) keeps its position but emits no numeric point and is not replaced with zero; other valid fields in the frame stay available. A slot explicitly set to `text` keeps `ld` as text. The raw device traffic remains unchanged.

Plain Text, Wave Text, and JSON Lines also offer **Log prefix**, then parse the selected payload according to their own rules. Line Regex and Wave Regex can match the prefix in their existing patterns; binary protocols do not use text prefix selection. To avoid treating startup logs as samples, an unlabeled, whitespace-only Wave Text row must start with a number when parsing the whole line. For example, `1 ld 2` parses, but `boot 123` and `ld 1 2` are skipped. An explicit payload selector, labels, or comma/semicolon delimiters can establish structure and allow a leading alphabetic placeholder.

## Typical inputs by protocol

Each protocol has four typical inputs below. Text rows omit line endings; append the delimiter required by the selected protocol when sending to a live session. Hex rows represent raw bytes. An arrow indicates feeding the same decoder in order; it is not part of the input.

### Plain text (`plain-text`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Whole-line key/value | `temp=23.5` | `temp=23.5` |
| Exponent value | `gain=-1.2e3` | `gain=-1200` |
| Plain log | `Boot OK` | Text only, no numeric point. |
| After marker | `[12:34] DATA: x=0` | Set marker to `DATA:`; emits `x=0`. |

### Delimited (`line-delimited`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Numeric columns, no mapping | `1,2,3` | `ch0=1`, `ch1=2`, `ch2=3`. |
| Mixed numeric, text and empty columns | `23.5,,OK,7` | Map `1:temperature,3:state:text`: `temperature=23.5`, text `state=OK`, and `ch3=7`. |
| Log prefix with a missing value | `[12:34] DATA: 31,ld` | Marker `DATA:`, mapping `1:left,2:right`: only `left=31`; the second slot stays in place. |
| Named vectors | `[flag]=0, misc:9, [raw]:1,ld,3` | Map `raw:raw:3,flag:flag`: `raw_ch0=1`, `raw_ch2=3`, `flag=0`; ignore `misc`. |

### Regular expression (`line-regex`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Numbered capture | `ADC=21` | Pattern `ADC=(\d+)`, map `1:adc` → `adc=21`. |
| Named capture inside a log line | `INFO T=-3.5C` | Pattern `T=(?<t>[-0-9.]+)C`, map `t:temp` → `temp=-3.5`. |
| Numeric and text captures | `T=-3.5C,bench` | Pattern `^T=(?<t>[-0-9.]+)C,(.+)$`, map `t:temp,2:tag:text` → `temp=-3.5`, text `tag=bench`. |
| Alphabetic placeholder in the first capture | `info TAG ld,9` | Pattern `TAG (\w+),(\d+)$`, map `1:x,2:y` → `y=9` only. |

### JSON Lines (`json-lines`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Object number | `{"value":23.5}` | Pointer `/value` → `value=23.5`. |
| Number inside a nested array | `{"sensors":[{"t":23.5}]}` | Pointer `/sensors/0/t`, with channel `temp` → `temp=23.5`. |
| Root number | `42` | Empty pointer, default channel → `value=42`. |
| String at the selected path | `{"value":"23.5"}` | `/value` is text, so no point is plotted. |

### Wave Text (`wave-text`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Comma-separated numbers | `1,2.5,-3e-1` | `CH1=1`, `CH2=2.5`, `CH3=-0.3`. |
| Labels with mixed bases | `ADC=0x3FF temp = -0b101` | `ADC=1023`, `temp=-5`. |
| Single group prefix | `pid:1; 2\t3` | Here `\t` is a real tab; output is `CH1=1`, `CH2=2`, `CH3=3`. |
| Missing middle slot | `1,,3` | `CH1=1`, `CH3=3`; `CH2` is missing. |

### Wave Regex (`wave-regex`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Named and positional captures | `T=23.5C H=45%` | `T=(?<T>[-\d.]+).*H=(\d+)` → `T=23.5`, `CH2=45`. |
| No captures; collect whole matches | `ADC=0xFF y=-5` | `0x\w+\|-?\d+` → `CH1=255`, `CH2=-5`. |
| Optional group is absent | `x2` | `(?<zz>-?\d+)?x(?<aa>\d+)` → `aa=2` only. |
| Capture an alphabetic placeholder | `TAG ld,1` | `^TAG (\w+),(\d+)$` → `CH2=1`, `CH1` is missing. |

### JustFloat (`justfloat`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Sync marker only | `00 00 80 7F` | Establishes the frame boundary; no point. |
| One channel | `00 00 80 7F 00 00 28 42 00 00 80 7F` | After sync, `CH1=42`. |
| Two channels with a negative float | `00 00 80 7F 00 00 80 3F 00 00 20 C0 00 00 80 7F` | `CH1=1`, `CH2=-2.5`. |
| Recovery after a bad payload length | `00 00 80 7F 01 02 00 00 80 7F 00 00 20 C0 00 00 80 7F` | `01 02` is not a multiple of four bytes, so it produces no point; next frame yields `CH1=-2.5`. |

### Wave Binary (`wave-binary`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Headerless signed and unsigned fields | `FF FF` | Layout `bB` → `CH1=-1`, `CH2=255`. |
| Sync header and mixed fields | `AA 55 FF FF 02 00 03 00 00 00 28 42` | Header `AA 55`, layout `<hhHf` → `-1, 2, 3, 42`. |
| Mixed byte order and a skipped byte | `00 AA AA 55 FF FE 00 01 02 00 00 00 80 3F` | Header `AA 55`, layout `>2h<xBf` → `-2, 1, 0, 1`; skips leading noise. |
| Repeated big-endian fields | `00 01 01 00` | No header, layout `>2H` → `CH1=1`, `CH2=256`. |

### Native frame (`native-frame`)

| Data type | Input (HEX) | Configuration and decoded result |
| --- | --- | --- |
| COBS + MessagePack string-key map | `0A 82 A2 61 78 01 A2 61 79 02 00` | `msgpack;ax:x;ay:y` → x=1,y=2. |
| SLIP + little-endian TLV | `01 02 F6 FF C0` | `tlv-le;1/i16:temp` → temp=-10. |
| SLIP + big-endian TLV | `01 02 FF F6 C0` | `tlv-be;1/i16:temp` → temp=-10. |
| SLIP + MessagePack array with text | `92 2A A2 4F 4B C0` | `msgpack;[0]:x;[1]/text:label` → x=42, label=OK. |

### GH µProtocol (GH3220) (`gh-uprotocol`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Uncompressed dual-channel sample | `AA 11 0B 20 01 07 00 00 00 11 00 18 07 00 01 00 02 00 03 00 01 02 03 00 04 05 06 0F 00 00 00 00 12 00 00 00 2B` | Frame ID `7`, RAW `[66051,263430]`, acceleration `[1,2,3]`, plus AGC. |
| Absolute seed and compressed delta | `AA 11 0B 12 01 00 00 00 00 03 03 0A FF 00 00 03 E8 00 00 07 D0 00 28` → `AA 11 0B 0E 01 00 00 00 00 03 01 06 00 03 00 05 1A 00 64` | Baseline RAW `[1000,2000]`, followed by `[1005,1990]`. |
| Two-part spliced sample | `AA 11 0B 0B 01 02 00 00 00 01 08 03 09 00 00 EB` → `AA 11 0B 15 01 02 00 00 00 01 30 0D 00 2A 0A 03 01 00 00 00 85 FF FF FF FF 6D` | First part only buffers; the last completes a sample with RAW `42` and algorithm value `-1`. |
| Device event, not a sample | `AA 11 16 03 01 02 03 80` | Decodes a `0x16` event, type `3`, parameter `258`; no plot point. |

### GH RPC (`gh-rpc`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| `G` sample frame | `AA 11 14 DA 47 05 5D 0F 8E 05 02 14 02 03 06 02 04 05 C8 01 00 0E 04 2C` | Function `2`, Frame ID `7`, device timestamp `100`, RAW `[10]`, IPD `[-2]`, ACC `[1,2,-3]`. |
| Typed `FW` parameters | `AA 11 0E DE 02 46 57 05 21 34 12 1A FF 5D 02 01 02 64` | Unsigned `4660`, signed `-1`, and unsigned array `[1,2]`; no plot point. |
| Version command frame with no parameters | `AA 11 12 DE 0F 47 48 33 58 5F 47 65 74 56 65 72 73 69 6F 6E 05 71` | Key `GH3X_GetVersion`, invocation `5`, no parameters; neither a version value nor a sample. |
| `G` frame with a bad checksum | `AA 11 14 DA 47 05 5C 0F 8E 05 02 14 02 03 06 02 04 05 C8 01 00 0E 04 2C` | Rejects the frame; no sample. |

### Generic RPC (`rpc`)

| Pattern | Input | Configuration and result |
| --- | --- | --- |
| Single-byte key | `AA 11 02 80 47 C7` | Key `G`, no parameters; not decoded as a GH sample. |
| Multi-byte key | `AA 11 06 84 04 54 65 73 74 28` | Key `Test`, no parameters. |
| Indexed fragment | `AA 11 06 40 47 05 0A 01 02 99` | Key `G`, invocation `5`, fragment index `10`; preserves raw `01 02`. |
| Final fragment without index | `AA 11 05 C0 47 05 01 02 0F` | Key `G`, invocation `5`, no fragment index; preserves `01 02`. |

For additional inputs, boundary behavior, and verification records, see [Protocol test cases](protocol-tests.en.md).

### Protocol diagnostics

Confirmed transaction timeouts, exceptions/invalid replies and recording failures use bounded categories and internal session/request IDs, never register values, application fields, real endpoints or raw payloads. `operation=poll reason=awaiting_reply` is an observed waiting warning rather than a final transaction failure; a later confirmed failure uses the same correlation ID. See [application logs](settings.en.md#diagnose-an-error).
