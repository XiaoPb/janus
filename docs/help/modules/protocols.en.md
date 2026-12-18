# Device protocols and recording

## Open and use

1. Connect a device. In **Device protocols → Protocol binding**, choose the session and a protocol. For a TCP server, select the actual client session. For BLE, identify both the service UUID and characteristic UUID for the protocol RX and TX paths; similar names are not enough.
2. Establish whether the device sends UTF-8 lines or raw binary. Use **Try decode** where available. A text preview can add a line ending, but a live text stream needs real line-ending bytes. In a hex preview enter byte pairs; do not transmit the hex characters themselves as device data.
3. Select **Apply binding**. The bound-device list lets you reopen the corresponding protocol tab. The session sidebar can also bind a waveform parser when you save it. Preview does not send a command, change the binding, or write a CSV. Applying a changed rule resets the parser; buffered bytes from the old binding are not carried forward.
4. Open a live chart, choose the same session and function, and select lines from the chart's channel picker. Use the protocol tab to stop or restart CSV recording. For an exact copy of the source bytes, start a separate recording in the device session.

## Choose a parser

| Incoming data | Select | Decoded output |
| --- | --- | --- |
| Human-readable logs or a single `key=number` per line | Plain text | Log text or one numeric channel per key/value line |
| Fields in fixed columns, e.g. `1,,3,ok` | Delimited | Mapped text/numbers plus auto-named unmapped numeric columns |
| Lines with prefixes, units or optional fields | Regular expression | Explicitly mapped captures; numeric and text fields can coexist |
| One JSON document per line | JSON Lines | One JSON number at the configured pointer per binding |
| Multiple numbers or waveform labels in one line | Wave Text / Wave Regex | Multiple numeric channels for plotting |
| Little-endian float32 values terminated by a fixed marker | JustFloat | One set of numeric channels per accepted frame |
| Fixed-width fields with known signedness and byte order | Wave Binary | Numeric channels in record order |
| Known GH firmware or a device with generic RPC frames | GH µProtocol / GH RPC / RPC | Binary frames; the GH variants also decode known sample/control formats |

Changing a parser does not change baud rate, BLE notifications, or the TCP connection role. The terminal's HEX/text display and selected character encoding do not transcode incoming bytes for the protocol parser.

## Text protocols

These formats accept LF (`0A`) or CRLF (`0D 0A`); CR alone does not end a line. Transport reads can split a line or even a UTF-8 character. The maximum line body is 64 KiB. Invalid UTF-8, short unfinished lines and oversized lines do not yield numbers; after a size overflow decoding resumes on the next line.

- **Plain text (`plain-text`)**: no parameters. Split a complete line at its first equals sign, trim the key and value, and parse one finite decimal number, allowing fractions and exponent notation. `temp=23.5` produces the channel `temp` with value 23.5. The key must be nonempty and contain no control characters. `Boot OK` stays text, while `temp=23.5 C` and `a=1,b=2` are not valid numeric lines.
- **Delimited (`line-delimited`)**: the default delimiter is a comma. You can use a literal such as `|` or `::`, or enter literal `\t` to select Tab. This is **not a CSV quote parser**: a quoted comma still splits a column. Empty columns keep their positions. Explicit mapping starts at **1** and is comma-separated, e.g. `1:temperature,3:state:text`. Omit the third part or specify `number` for finite numeric conversion; use `text` to preserve the original field. A blank mapping still emits numeric columns by **zero-based physical position** (`ch0`, `ch1`, …). Given the example mapping and `23.5,,OK,7`, the output is `temperature=23.5`, text `state=OK`, and `ch3=7`; the empty second column does not shift the fourth. The UI accepts up to 32 explicit mappings and the decoder supports up to 256 columns. Invalid values or unavailable mapped positions give diagnostics without suppressing other valid fields. See the test matrix below for alphabetic placeholders and mapping by field name.
- **Regular expression (`line-regex`)**: Rust regex, one physical line per match attempt. Configure at least one mapping in the form `group-number-or-name:alias[:number or text]`; groups start at 1 (not group 0), and aliases must be unique. The first match is used. Example pattern `^T=(?<t>-?[0-9]+[.][0-9]+)C,(.+)$` with mapping `t:temp,2:tag:text` turns `T=-3.5C,bench` into `temp=-3.5` and text `tag=bench`. Anchors are optional for matching a substring. An unmatched line yields no row; a mapped optional group that did not participate gives a missing-field diagnostic. Backreferences and lookaround are not accepted, and matches do not span lines.
- **JSON Lines (`json-lines`)**: one complete JSON value per line, not pretty-printed multiline JSON. Use one JSON Pointer and one output channel; defaults are `/value` and `value`. For `{"sensors":[{"t":23.5}]}`, `/sensors/0/t` returns 23.5. Array indices are zero-based. Escape a key slash as `~1` and a tilde as `~0`; an empty pointer selects the root (e.g. `42`). Only a finite JSON **number** is accepted. Numeric strings, booleans, null, objects/arrays at the selected path and missing paths do not produce a plot point. This is JSON Pointer, not JSONPath (`$.value`).

## Waveform protocols

### Wave Text and Wave Regex

Both accept UTF-8, delimit records with CR, LF or CRLF, ignore empty lines, and limit the body to 4096 bytes. Numbers must be finite; a binding accepts up to 32 distinct channel names.

- **Wave Text (`wave-text`)**: commas, semicolons, spaces, or tabs separate values. `1,2.5,-3e-1` yields `CH1=1, CH2=2.5, CH3=-0.3`. With labels, `adc=0x3FF temp:-0b101` yields `adc=1023` and `temp=-5`. Labels begin with a letter or underscore and can also contain digits, dots and hyphens, up to 128 bytes. A single leading group prefix is supported, e.g. `pid:1,2,3` still yields `CH1–CH3`. Other mixtures of named and bare fields, duplicate labels, blank fields and trailing separators are rejected. Use Delimited to preserve empty column positions.
- **Wave Regex (`wave-regex`)**: there is no mapping box. With capture groups, only the first match is used. Named groups supply names and unnamed groups are labeled by capture position: `T=(?<temp>[-\d.]+)C H=(\d+)%` on `T=24.5C H=60%` gives `temp=24.5` and `CH2=60`. Nonparticipating optional captures stay missing without shifting other names. If a participating capture is not a finite number the row does not produce points. Without capture groups, all nonoverlapping matches are collected as `CH1`, `CH2`, … in match order. The default pattern suits simple decimals; for exponents or base prefixes, match the whole token. Captured values accept the same numeric syntax as Wave Text, including signed 0x/0b.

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

## Plotting and CSV recording

- Only successfully parsed **numeric** fields are plotted. Field order follows source column, capture or record order, or first appearance as appropriate. An omitted value is a gap, not a real zero on the plot. Errors, events and version replies are not samples. Keep **host receive time, device timestamp and Frame ID** separate when checking a capture.
- New bindings with CSV support arm recording by default; files are created on the first valid row. For GH, select recording functions and use the corresponding profile's columns. The protocol tab shows recording state and location. The configured storage root contains `data/<function>/`; filenames include function, device, protocol and a UTC timestamp, plus a segment suffix when needed. After stopping, wait for the writer to finish before opening the final CSV. A `.csv.partial` is not the final file.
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

![Device protocols and recording screen](../images/protocols.jpg)

## Mixed-log test matrix

The controls below require a build containing mixed-log parsing. Earlier installers without Delimited format or Log prefix must be upgraded to configure these options. The first save in a new build copies prior drafts to the new catalog; the old catalog is left untouched for rollback.

A **Delimited** (`line-delimited`) rule uses one mapping mode at a time. Set **Delimited format** to **By column** or **By field name**, and pick the input segment under **Log prefix**.

- **By column position** (default; keeps existing rules compatible): mappings still refer to 1-based positions. Empty columns keep their positions; a missing value never shifts later columns to the left.
- **By field name**: for logs whose fields can arrive in any order. In **Field mapping**, separate entries with commas: `key:alias[:count][:number or text]`. Count defaults to 1 and type defaults to number; `state:status:text` declares one text value. Keys are case-sensitive, start with an ASCII letter or underscore, and may contain digits, underscores, periods, or hyphens. The payload supports `key=value`, `key:value` `[key]:value`, and `[key]=value`. A scalar uses its alias; fixed-width tuples use `alias_ch0`, `alias_ch1`, and so on. Separate fields with commas, spaces, or tabs. Use commas between slots within a field and supply exactly the declared slot count. For a final empty slot, include an extra delimiter comma: `raw:1,,` for two slots. Unmapped keys are skipped rather than consuming a configured field's slots. Configured keys that are absent stay absent. A frame requires at least one configured key. A configured key cannot repeat in the same frame.
- **Log prefix** defaults to **Whole line**. For a stable marker, choose **After marker** and enter a **Prefix marker**. Janus takes the text after the first exact occurrence and trims surrounding whitespace. For a variable prefix, choose **Regex capture** and enter a **Payload pattern** with the named capture group `payload`. If the marker or payload is absent, the line is skipped; there is no fallback to the whole line and the prefix timestamp is not plotted.
- **Numeric slots**: finite decimal numbers are parsed first, so `0`, `-0`, and exponent notation are real values. An empty slot or a numeric-slot token containing only ASCII letters (for example, `ld`, but not `NaN`, `Inf`, or `Infinity`) keeps its position but emits no numeric point and is not replaced with zero; other valid fields in the frame stay available. A slot explicitly set to `text` keeps `ld` as text. The raw device traffic remains unchanged.

Plain Text, Wave Text, and JSON Lines also offer **Log prefix**, then parse the selected payload according to their own rules. Line Regex and Wave Regex can match the prefix in their existing patterns; binary protocols do not use text prefix selection. To avoid treating startup logs as samples, an unlabeled, whitespace-only Wave Text row must start with a number when parsing the whole line. For example, `1 ld 2` parses, but `boot 123` and `ld 1 2` are skipped. An explicit payload selector, labels, or comma/semicolon delimiters can establish structure and allow a leading alphabetic placeholder.

The inputs below are synthetic fixtures, not device logs. Paste the text into Preview; on a live connection each row still needs LF or CRLF.

¹ Date-prefix regex:

```regex
^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+\]\s*(?<payload>[+-]?\d+,.*)$
```

| Rule | Input (line ending not shown) | Expected result |
| --- | --- | --- |
| By column, mapping `1:left,2:right` | `31,ld` | `left=31`; no `right` point |
| Same rule | `NA,LD` | One frame, no numeric points |
| Same rule | `0,1e-3` | `left=0`, `right=0.001` |
| By column, mapping `1:state:text,2:value` | `ld,-1.2e3` | Text `state=ld`; numeric `value=-1200` |
| By field name, mapping `raw:raw:3,flag:flag` | `[flag]=0, misc:9, [raw]:1,ld,3` | Mapping order: `raw_ch0=1`, `raw_ch2=3`, `flag=0`; no `raw_ch1`; skips `misc` |
| Same rule | `flag=5` | Only `flag=5`; no `raw` values |
| By column, literal marker `DATA:`, mapping `1:left,2:right` | `[12:34] STATUS DATA: 31,ld` | Only `left=31`; the timestamp is not parsed |
| By column, regex `^.*? DATA[ ]+(?<payload>.*)$`, same mapping | `[12:34] DATA 0,1e-3` | `left=0`, `right=0.001` |
| Same regex | `[12:34] STATUS 0,1e-3` | No match; the full line is not parsed |
| By column, date-prefix regex¹, mapping `2:device_time:text` | `2026-01-02 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31` | Includes `ch0=31`, `ch2=-166`, and `ch11=8760262`; `device_time` preserves the date in the payload as text; no `ch10` point |
| By column, marker `[HRV]`, blank mapping | `00> [00:00:43.490,339] <dbg> driver: sensor: [GH][D][HRV] 440, 338, 0, 0, 25, 2` | Only `ch0`–`ch5`; the two middle zeroes are retained |
| By field name, marker `DATA`, mapping `hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2` | `DATA hrv_fi=302,gs=0,ld,2,CF:0,3,GF=ld,ld,raw:101,102,` | `gs_ch0=0`, `gs_ch2=2`, `raw_ch0=101`, and `raw_ch1=102`; skips `CF`; no points for `gs_ch1` or either `GF` slot |
| Same rule, all numeric slots missing | `DATA hrv_fi=ld,gs=ld,ld,ld,GF=ld,ld,raw:ld,ld` | One frame is preserved, with gaps on all numeric channels |
| Same rule, next valid reading | `DATA hrv_fi=303,gs=1,2,3,GF=8,ld,raw:104,105` | `GF_ch0=8`; `GF_ch1` still absent; other channel names and slots stay fixed |
| Delimited columns, COM9↔COM10, marker `DATA ` | `INFO 900,1` → `DATA 31,ld` → `DATA NA,ld` → `DATA 0,1e-3` | Ignore INFO; three frames with a gap in the middle. CSV contains only `left=31`, `left=0`, and `right=0.001` |
| Plain text, marker `DATA:` | `uptime=10` → `DATA: x=ld` → `DATA: x=0` | Ignore the unmarked line; one missing frame, followed by `x=0` |
| Wave Text, marker `DATA:` | `boot 123` → `DATA: ld,2e2,0` → `DATA: ld;MISSING` | First line unmatched; next frame has `CH2=200` and `CH3=0`; last frame has no numeric points |
| JSON Lines, marker `DATA:`, pointer `/x` | `boot {"x":3}` → `DATA: {"x":0}` → `DATA: {"x":"ld"}` | Ignore the unmarked line; numeric `0` is plotted; a JSON string is not a numeric value |
