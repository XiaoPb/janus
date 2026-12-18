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

| Protocol | Rule | Input (line ending not shown) | Expected result |
| --- | --- | --- | --- |
| `line-delimited` | By column, mapping `1:left,2:right` | `31,ld` | `left=31`; no `right` point |
| `line-delimited` | Same rule | `NA,LD` | One frame, no numeric points |
| `line-delimited` | Same rule | `0,1e-3` | `left=0`, `right=0.001` |
| `line-delimited` | By column, mapping `1:state:text,2:value` | `ld,-1.2e3` | Text `state=ld`; numeric `value=-1200` |
| `line-delimited` | By field name, mapping `raw:raw:3,flag:flag` | `[flag]=0, misc:9, [raw]:1,ld,3` | Mapping order: `raw_ch0=1`, `raw_ch2=3`, `flag=0`; no `raw_ch1`; skips `misc` |
| `line-delimited` | Same rule | `flag=5` | Only `flag=5`; no `raw` values |
| `line-delimited` | By column, literal marker `DATA:`, mapping `1:left,2:right` | `[12:34] STATUS DATA: 31,ld` | Only `left=31`; the timestamp is not parsed |
| `line-delimited` | By column, regex `^.*? DATA[ ]+(?<payload>.*)$`, same mapping | `[12:34] DATA 0,1e-3` | `left=0`, `right=0.001` |
| `line-delimited` | Same regex | `[12:34] STATUS 0,1e-3` | No match; the full line is not parsed |
| `line-delimited` | By column, date-prefix regex¹, mapping `2:device_time:text` | `2026-01-02 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31` | Includes `ch0=31`, `ch2=-166`, and `ch11=8760262`; `device_time` preserves the date in the payload as text; no `ch10` point |
| `line-delimited` | By column, marker `[HRV]`, blank mapping | `00> [00:00:43.490,339] <dbg> driver: sensor: [GH][D][HRV] 440, 338, 0, 0, 25, 2` | Only `ch0`–`ch5`; the two middle zeroes are retained |
| `line-delimited` | By field name, marker `DATA`, mapping `hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2` | `DATA hrv_fi=302,gs=0,ld,2,CF:0,3,GF=ld,ld,raw:101,102,` | `gs_ch0=0`, `gs_ch2=2`, `raw_ch0=101`, and `raw_ch1=102`; skips `CF`; no points for `gs_ch1` or either `GF` slot |
| `line-delimited` | Same rule, all numeric slots missing | `DATA hrv_fi=ld,gs=ld,ld,ld,GF=ld,ld,raw:ld,ld` | One frame is preserved, with gaps on all numeric channels |
| `line-delimited` | Same rule, next valid reading | `DATA hrv_fi=303,gs=1,2,3,GF=8,ld,raw:104,105` | `GF_ch0=8`; `GF_ch1` still absent; other channel names and slots stay fixed |
| `line-delimited` | Delimited columns, COM9↔COM10, marker `DATA ` | `INFO 900,1` → `DATA 31,ld` → `DATA NA,ld` → `DATA 0,1e-3` | Ignore INFO; three frames with a gap in the middle. CSV contains only `left=31`, `left=0`, and `right=0.001` |
| `plain-text` | Plain text, marker `DATA:` | `uptime=10` → `DATA: x=ld` → `DATA: x=0` | Ignore the unmarked line; one missing frame, followed by `x=0` |
| `wave-text` | Wave Text, marker `DATA:` | `boot 123` → `DATA: ld,2e2,0` → `DATA: ld;MISSING` | First line unmatched; next frame has `CH2=200` and `CH3=0`; last frame has no numeric points |
| `json-lines` | JSON Lines, marker `DATA:`, pointer `/x` | `boot {"x":3}` → `DATA: {"x":0}` → `DATA: {"x":"ld"}` | Ignore the unmarked line; numeric `0` is plotted; a JSON string is not a numeric value |

### Additional input and boundary cases

| Protocol | Configuration or scenario | Input | Expected result |
| --- | --- | --- | --- |
| `line-delimited` | By column, mapping `1:value` | `ld,0` → `ld,ld` → `-1.2e3,2` | First frame has `ch1=0` only; second has no points; last has `value=-1200`, `ch1=2`. |
| `line-delimited` | By column, HRV regex with `payload` | `[HRV] 440,338,ld,0,25,2` → `[HRV] AlphabeticalPlaceholderLongerThanThirtyTwoCharacters,,MISSING` → `[HRV] ` | First frame omits `ch2` and keeps `ch3=0`; second is wholly missing; third is unmatched. |
| `line-delimited` | By field name: two slots `raw:raw:2` | `raw=1,`；`raw=1,2,3`；`raw=1,2 raw=3,4` | Too few slots, too many slots, and a duplicate key yield `InvalidField`. |
| `line-delimited` | By field name: bracket keys and space boundaries | `#[ch_num]:1, [all_num]:3, [ch_id]:6, [rawdata]:344075, [ipd_pa]:3691520 [agc_info]:2621440` | After `#`, reads all six fields; `ipd_pa` and `agc_info` need only a space between them. |
| `line-delimited` | By field name: reordered keys, empty slots, unknown keys | `[raw]=ld,3.5e1 GF=4,NA gs=1,,0 hrv_fi=-7` → `[hrv_fi]:ld raw:ld,NA,` → `CF:0,3` | First frame retains `raw_ch1=35`, `GF_ch0=4`, `gs_ch0=1`, `gs_ch2=0`, `hrv_fi=-7`; second is wholly missing; last is unmatched. |
| `line-regex` | Named captures, `x:x,y:label:text,z:z` | `info TAG ld,ld,9` → `info TAG 0,ld` → `unmatched` | First frame has `z=9`; both retain text `label=ld`; second has `x=0`; third is unmatched. |
| `wave-regex` | Two positional captures, accepting letters and digits | `junk` → `TAG ld,1` → `TAG ld,missing` → `TAG 0,2` | Skip first line; then `CH2=1` only, a wholly missing frame, and `CH1=0` plus `CH2=2`. |
| `wave-text` | Whole line, unlabeled whitespace-separated | `boot ready` → `boot 123` → `ld 1 2` → `1 ld 2` → `1 NA 2` | First three are unmatched; last two each have `CH1=1` and `CH3=2` without filling `CH2`. |
| `plain-text` | UTF-8, CRLF, and stream splits | `温度=25.5\r\n hr = 72\nready\n` | Every byte split preserves two numeric samples plus one text event in order. |
| `plain-text` | Recovery after non-finite, malformed, and invalid UTF-8 values | `x=NaN` → `=9` → `x=inf` → invalid UTF-8 → `x=7` | First four do not produce samples; next yields `x=7`. A partial frame cannot cross a stream gap. |
| `line-delimited` | Legacy columns and aliases | `23.5,,OK,7` | Slot two stays empty, slot three can be mapped as text, and the final column stays `ch3=7`. |
| `json-lines` | Streamed JSON, line endings, and JSON Pointer | One JSON per line: numeric field, malformed line, then valid line | Chunk splits do not drop frames; a failed line emits no value and does not prevent a later valid line. |
| `wave-text` | Legacy labels and numeric syntax | `1,2,3`；`ADC=0x3FF temp = -0b101`；`1,,3`；`1,y:5` | Three channels; `ADC=1023` and `temp=-5`; `CH1=1` and `CH3=3`; the final mixed layout produces no frame. |
| `wave-regex` | Named and positional captures; full matches | `T=23.5C H=45%`；`ADC=0xFF y=-5`；`x2` → `1x3` | First two give `T=23.5/CH2=45` and `CH1=255/CH2=-5`; a missing first capture does not reorder `zz` and `aa`. |
| `justfloat` | Tail-marker synchronization and recovery | LE `f32(1)` → `01 02` → `NaN` → 512 bytes of `04` → LE `f32(-2.5)`; each segment ends in  `00 00 80 7F` | The first segment only synchronizes; invalid length, non-finite and oversized segments emit no values; last yields `CH1=-2.5`. |
| `wave-binary` | Sync `AA 55`, layout `>2h<xBf`; headerless `bB` | `00 AA AA 55 FF FE 00 01 02 00 00 00 80 3F`；`FF FF` | The first skips noise and padding to yield `[-2,1,0,1]`; the second distinguishes signed `-1` from unsigned `255`. |
| `gh-uprotocol` | GH3220 absolute, compressed, splice, and reply frames | Reference vectors: fragmentation, bad CRC, sequence gap and absolute-frame reseed (see index) | CRC errors and lost frames do not invent samples; valid absolute frames reseed decoding independently. |
| `gh-rpc` | GH RPC `G` and typed replies | Fragments, varints, deltas, NUL and unsigned low word (see index) | Only complete and correctly typed payloads yield samples; binary fields preserve source bytes. |
| `rpc` | Generic RPC framing and recovery | Reference vectors: every split, invalid checksum, noise and size limits | Preserves keys and opaque parameters; a corrupt frame does not swallow the next valid frame or become a GH sample. |
| `wave-text` / `justfloat` | TCP loopback: two independently split sessions, then rebind | `a:2,b:3\rb:4`；`00 00 80 7F 00 00 28 42 00 00 80 7F` | Two text frames, one binary `CH1=42`; rebinding invalidates the old source and starts an empty new one. |

### Complete protocol test case index

The four tables list **255 named cases**, including the earlier suites, one per test function. They cover all core protocol tests plus protocol sessions, CSV recording, profiles, Lua protocol APIs, the protocol page and the standalone test peer. They do not count unrelated Janus suites. The case name and module or target locate all source data and parameterized variants; the samples above are sanitized equivalents. Shared-layer tests are not tied to one wire protocol.

The standalone peer checks changing output for all eight modes: `plain`, `delimited`, `regex`, `json-lines`, `wave-text`, `wave-regex`, `justfloat`, and `wave-binary`. This does not mean eight physical device tests were run.

#### Core parsing, framing and schemas: `janus-protocols` (127)

| Protocol | Test case | Module or target | Run type |
| --- | --- | --- | --- |
| `gh-uprotocol` | `event_fifo_and_cascade_limits` | `capabilities::operations::tests` | Automated fixture |
| `gh-uprotocol` | `mode_and_sampling_formats_are_distinct` | `capabilities::operations::tests` | Automated fixture |
| `gh-uprotocol` | `operations_reject_cross_profile_and_bad_lengths` | `capabilities::operations::tests` | Automated fixture |
| `gh-uprotocol` | `register_wire_and_evidence` | `capabilities::operations::tests` | Automated fixture |
| `gh-rpc` | `call_replies_are_strict_arrays` | `capabilities::rpc_operations::tests` | Automated fixture |
| `gh-rpc` | `config_batch_is_one_frame_and_requires_its_own_return` | `capabilities::rpc_operations::tests` | Automated fixture |
| `gh-rpc` | `invalid_requests_never_encode` | `capabilities::rpc_operations::tests` | Automated fixture |
| `gh-rpc` | `secure_reply_is_not_ack_or_error` | `capabilities::rpc_operations::tests` | Automated fixture |
| `gh-uprotocol` | `opened_functions_accepts_sdk_zero_prefix_but_not_query_echo` | `capabilities::typed_command` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `typed_command_disabled_references_are_not_send_capabilities` | `capabilities::typed_command` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `typed_command_golden_queries_and_strict_returns` | `capabilities::typed_command` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `typed_command_locked_exact_legacy_endianness_and_dual_modes` | `capabilities::typed_command` | Automated fixture |
| `gh-uprotocol` | `typed_command_register_read_checks_echo_direction_length_and_crc` | `capabilities::typed_command` | Automated fixture |
| `gh-uprotocol` | `typed_command_register_table_is_bounded_by_legacy_fifty_pair_batches` | `capabilities::typed_command` | Automated fixture |
| `gh-rpc` | `typed_command_rpc_returns_need_final_direction_invoke_type_and_count` | `capabilities::typed_command` | Automated fixture |
| `plain-text` | `damaged_frames_never_yield_numbers_or_join_across_gaps` | `codec_fixtures` | Automated fixture |
| `plain-text` | `encoding_accepts_one_line_only` | `codec_fixtures` | Automated fixture |
| `plain-text` | `every_split_of_utf8_crlf_and_multiple_samples_is_equivalent` | `codec_fixtures` | Automated fixture |
| `plain-text` | `exact_versions_and_isolated_instances` | `codec_fixtures` | Automated fixture |
| `plain-text` | `malformed_preframed_input_never_injects_channels` | `codec_fixtures` | Automated fixture |
| `plain-text` | `overflow_discards_until_delimiter_not_just_the_prefix` | `codec_fixtures` | Automated fixture |
| `plain-text` | `preframed_and_streamed_samples_agree_without_losing_channel_identity` | `codec_fixtures` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `editable_function_masks_can_only_come_from_the_semantic_catalog` | `command_schema::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `every_catalog_command_has_a_builtin_row_and_all_controls_are_declared` | `command_schema::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `layout_load_does_not_grant_missing_or_unverified_capabilities` | `command_schema::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `version_limits_and_yaml_features_are_checked_before_loading` | `command_schema::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `every_wire_bit_is_selectable_or_preserved_as_unknown` | `function_mask::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `named_masks_are_protocol_specific` | `function_mask::tests` | Automated fixture |
| `gh-rpc` | `binary_keys_and_noncanonical_array_keys_remain_lossless` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `groups` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `indexed_chain_wraps_but_is_bounded` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `legacy_fixtures` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `orphan_tail_blocked_across_chunks` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `poisoned_routes_bounded_and_reset` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `sample_delta_keeps_unsigned_low_word_and_unknown_id` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `typed_wire_vectors_preserve_nul_and_binary_arrays` | `gh_rpc::tests` | Automated fixture |
| `gh-rpc` | `validation` | `gh_rpc::tests` | Automated fixture |
| `gh-uprotocol` | `header_bits` | `gh3220::data::tests` | Automated fixture |
| `gh-uprotocol` | `plain_record` | `gh3220::data::tests` | Automated fixture |
| `gh-uprotocol` | `decode_doc_example` | `gh3220::data::zip::tests` | Automated fixture |
| `gh-uprotocol` | `decode_negative_delta` | `gh3220::data::zip::tests` | Automated fixture |
| `gh-uprotocol` | `decode_with_tags` | `gh3220::data::zip::tests` | Automated fixture |
| `gh-uprotocol` | `labels_require_exact_function_and_index_and_never_imply_units` | `gh3220::labels` | Automated fixture |
| `gh-uprotocol` | `all_declared_groups_keep_sparse_ordinals_and_omit_unreported_fields` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `alternate_absolute_delta_packets_reseed_without_changing_layout` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `compressed_agc_padding_and_invalid_layout` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `delta_wrap_loss_crc_and_reseed` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `loss_on_one_function_does_not_poison_another_baseline` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `mixed_envelopes_preserve_error_order` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `plain_reference_field_order_and_splits` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `plotted_channels_exclude_identifiers_and_register_words` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `soft_agc_flag_is_only_metadata_for_compressed_non_ecg` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `splice_sequence_recovery_and_signed_result` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `strict_lengths_fifo_and_event_no_ack` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `zipped_ambient_is_absolute_and_agc_delta_is_not_raw` | `gh3220::samples` | Automated fixture |
| `gh-uprotocol` | `adapter_keeps_distinct_runtime_and_monitor_limits` | `gh3220::tests` | Automated fixture |
| `gh-uprotocol` | `adapter_queries_match_pre_vendor_bytes_and_reject_other_shapes` | `gh3220::tests` | Automated fixture |
| `gh-uprotocol` | `all_splits_and_coalescing` | `gh3220::tests` | Automated fixture |
| `gh-uprotocol` | `crc_failure_rescans_embedded_reply_without_rewriting_bytes` | `gh3220::tests` | Automated fixture |
| `gh-uprotocol` | `explicit_read_is_not_a_reply` | `gh3220::tests` | Automated fixture |
| `gh-uprotocol` | `noise_bad_length_crc_and_back_to_back_traffic` | `gh3220::tests` | Automated fixture |
| `json-lines` | `fragmented_json_and_recovery` | `json_lines::tests` | Automated fixture |
| `json-lines` | `validate_mapping_and_commands` | `json_lines::tests` | Automated fixture |
| `line-delimited` | `aliases_and_automatic_names_never_share_a_channel` | `line_rules::tests` | Automated fixture |
| `line-delimited` | `automatic_projection_bounds_entire_rows` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `byte_splits_and_empty_columns` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `configuration_bounds` | `line_rules::tests` | Automated fixture |
| `line-delimited` | `delimited_aliases_overlay_numeric_columns` | `line_rules::tests` | Automated fixture |
| `line-delimited` | `delimited_metadata_preserves_physical_order_without_changing_raw_events` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `dense_rows_stop_atomically_and_recover` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `malformed_fields_do_not_shift_or_drop_siblings` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `name_and_total_schema_bytes_are_bounded_before_trimming` | `line_rules::tests` | Automated fixture |
| `line-regex` | `named_and_indexed_only_first_match` | `line_rules::tests` | Automated fixture |
| `line-delimited` | `ordered_schema_keeps_late_and_aliased_columns` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `projected_text_bytes_checked_before_copying` | `line_rules::tests` | Automated fixture |
| `line-delimited` / `line-regex` | `recover_overflow_utf8_and_eof` | `line_rules::tests` | Automated fixture |
| Goodix OTA / SMP/MCUmgr OTA | `both_drivers_cancel_before_send_and_after_first_ack` | `ota::tests` | Automated fixture |
| Goodix OTA | `goodix_legacy_whole_file_size_and_signed_marker_supported` | `ota::tests` | Automated fixture |
| Goodix OTA | `goodix_normal_wire_vector_and_address_overflow` | `ota::tests` | Automated fixture |
| Goodix OTA | `goodix_rejected_end_never_reports_completion` | `ota::tests` | Automated fixture |
| Goodix OTA / SMP/MCUmgr OTA | `invalid_offsets_failure_codes_and_mismatched_hash_rejected` | `ota::tests` | Automated fixture |
| SMP/MCUmgr OTA | `mcuboot_tlv_digest_covers_header_payload_and_protected_fields` | `ota::tests` | Automated fixture |
| Goodix OTA / SMP/MCUmgr OTA | `timeout_corruption_and_wrong_ack_never_advance_or_retry` | `ota::tests` | Automated fixture |
| SMP/MCUmgr OTA | `unsigned_mcuboot_structural_inspection_is_not_authentication` | `ota::tests` | Automated fixture |
| `plain-text` | `a_line_split_across_packets_is_delivered_once` | `plain_text::tests` | Automated fixture |
| `plain-text` | `complete_lines_are_split_on_lf` | `plain_text::tests` | Automated fixture |
| `plain-text` | `crlf_is_normalised_to_a_single_break` | `plain_text::tests` | Automated fixture |
| `plain-text` | `encode_appends_a_newline_only_when_missing` | `plain_text::tests` | Automated fixture |
| `plain-text` | `flush_returns_the_trailing_partial_line` | `plain_text::tests` | Automated fixture |
| `plain-text` | `non_utf8_bytes_are_replaced_instead_of_panicking` | `plain_text::tests` | Automated fixture |
| `plain-text` | `oversized_lines_are_emitted_and_counted_as_dropped` | `plain_text::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `attachments_preserve_interleaved_columns` | `profile::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `profile_legacy_repack_preserves_zero_and_high_timestamp` | `profile::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `project_rows_no_fabricated_time_or_zero` | `profile::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `reject_yaml_expansion_and_authority_changes` | `profile::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `typed_command_query_and_allowlist` | `profile::tests` | Automated fixture |
| `gh-rpc` | `typed_command_rpc_requires_secure_return_not_request` | `profile::tests` | Automated fixture |
| `rpc` | `builder_defaults_and_wire_limits` | `rpc_frames` | Automated fixture |
| `rpc` | `checksum_and_layout_errors_recover_without_swallowing_next_header` | `rpc_frames` | Automated fixture |
| `rpc` | `independent_streams_and_gaps` | `rpc_frames` | Automated fixture |
| `rpc` | `legacy_vectors_at_every_split` | `rpc_frames` | Automated fixture |
| `line-delimited` | `malformed_selectors_and_named_schema_do_not_open_and_token_scans_are_bounded` | `session::mixed_log_tests` | Automated fixture |
| `line-delimited` | `mapped_missing_sample_is_not_a_global_error_or_a_dropped_frame` | `session::mixed_log_tests` | Automated fixture |
| `line-delimited` | `named_fields_skip_unknown_and_keep_stable_tuple_positions` | `session::mixed_log_tests` | Automated fixture |
| `line-delimited` | `prefixed_columns_keep_original_physical_positions` | `session::mixed_log_tests` | Automated fixture |
| `line-regex` / `wave-regex` / `wave-text` | `regex_missing_is_sparse_and_explicit_text_is_not_filtered` | `session::mixed_log_tests` | Automated fixture |
| `plain-text` / `wave-text` / `json-lines` (accepted); `wave-binary` / `justfloat` / `gh-uprotocol` / `gh-rpc` / `rpc` (rejected) | `selected_codec_grammars_remain_distinct_and_binary_rules_rejected` | `session::mixed_log_tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_commands_preserve_identity_and_partial_state` | `session::structured_tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_faults_are_ordered_and_do_not_hide_next_frame` | `session::structured_tests` | Automated fixture |
| Shared layer (no single protocol) | `exact_config_and_version` | `session::structured_tests` | Automated fixture |
| `gh-uprotocol` | `gh_function_info_is_not_a_reply_or_sample` | `session::structured_tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `gh_samples_keep_function_order_sparse_channels_and_missing_values` | `session::structured_tests` | Automated fixture |
| `line-delimited` | `line_budget_spans_all_internal_chunks` | `session::structured_tests` | Automated fixture |
| Shared layer (no single protocol) | `previews_cannot_cross_protocols` | `session::structured_tests` | Automated fixture |
| `line-delimited` | `rows_retain_mixed_fields_and_do_not_cross_streams` | `session::structured_tests` | Automated fixture |
| `line-delimited` | `streaming_chunks_preserve_all_rows` | `session::structured_tests` | Automated fixture |
| Shared layer (no single protocol) | `bindings_never_share_partial_bytes_or_paths` | `session::tests` | Automated fixture |
| `rpc` / `gh-rpc` | `exact_identity_and_typed_rpc` | `session::tests` | Automated fixture |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `all_forms_open_registered_decoders` | `simple_schema::tests` | Automated fixture |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `rejects_changes_to_closed_contract` | `simple_schema::tests` | Automated fixture |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `strict_drafts_and_one_based_columns` | `simple_schema::tests` | Automated fixture |
| `wave-text` | `channel_budget_is_per_session_and_does_not_renumber` | `waveform::tests` | Automated fixture |
| `justfloat` | `float_sync_drops_first_segment_and_recovers` | `waveform::tests` | Automated fixture |
| `wave-binary` | `packed_layouts` | `waveform::tests` | Automated fixture |
| `wave-regex` | `regex_modes` | `waveform::tests` | Automated fixture |
| `wave-regex` / `justfloat` / `wave-binary` | `source_order_of_optional_wave_regex_and_numbered_formats` | `waveform::tests` | Automated fixture |
| `wave-text` | `text_styles_reject_mixed_or_diagnostic_lines` | `waveform::tests` | Automated fixture |

#### Sessions, CSV and persistence: `janus-services` (69)

| Protocol | Test case | Module or target | Run type |
| --- | --- | --- | --- |
| `gh-uprotocol` | `gh_function_info_stays_out_of_rows_and_clears_with_binding` | `app_service::protocol::tests` | Automated fixture |
| `gh-uprotocol` | `gh3220_uses_custom_v2_csv_source_keys_not_header_labels` | `app_service::protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `live_snapshot_fields_follow_dynamic_arrival_not_spelling` | `app_service::protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `protocol_history_evicts_old_rows_without_counting_parser_errors` | `app_service::protocol::tests` | Automated fixture |
| `gh-rpc` | `rpc_live_order_matches_recorded_csv_and_handles_late_fields` | `app_service::protocol::tests` | Automated fixture |
| `line-delimited` | `sparse_delimited_fields_follow_binding_column_order` | `app_service::protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `text_bytes_can_evict_history_long_before_the_record_limit` | `app_service::protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `protocol_revision_is_atomic_per_device_and_preserves_raw_packets` | `app_service::serial_tests` | Automated fixture |
| `plain-text` | `protocol_uses_selected_service_even_for_identical_characteristic_uuids` | `ble_protocol_paths` | Mock BLE (`ble-native`) |
| `gh-uprotocol` | `gh3220_pair` | `gh3220_uart` | Virtual serial pair (not rerun here) |
| `gh-uprotocol` | `gh3220_peer` | `gh3220_uart` | Interactive peer (not a default pass) |
| `gh-uprotocol` | `sdk_vector` | `gh3220_uart` | Automated fixture |
| `gh-rpc` | `ghrpc_pair` | `ghrpc_uart` | Virtual serial pair (not rerun here) |
| `gh-rpc` | `ghrpc_peer` | `ghrpc_uart` | Interactive peer (not a default pass) |
| `gh-rpc` | `independent_version` | `ghrpc_uart` | Automated fixture |
| Shared layer (no single protocol) | `caller_timeout_quarantines_a_late_wire_reply` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `cancelling_an_outstanding_query_rejects_a_late_same_kind_response` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `current_uses_bound_mapping_then_configure_uses_a_private_decoder` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `declared_commands_reference_real_executable_capabilities` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `every_descriptor_opens_and_line_rules_remain_local` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `external_script_handles_are_session_local_and_gh_queries_require_a_match` | `lua_protocol::tests` | Automated fixture |
| Shared layer (no single protocol) | `repeated_live_bind_keeps_pending_frames_but_rotating_binding_does_not` | `lua_protocol::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `cannot_publish_another_name_or_wrap_at_segment_limit` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `concurrent_writers_claim_unique_segments` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `device_names_preserve_labels_hide_ids_and_share_collision_sequence` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `late_collision_retains_both_files` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `reserved_names_paths_and_addresses_rejected_before_io` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `stable_name_and_no_reuse_of_published_or_stale_files` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `utc_boundary_dates` | `protocol_csv::naming::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `absolute_delta_and_fragment_flags_do_not_change_layout` | `protocol_csv::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `file_in_place_of_root_reports_failure_without_publish` | `protocol_csv::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `function_directory_must_not_be_a_link` | `protocol_csv::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `late_collision_is_publication_failure_not_an_invented_gap` | `protocol_csv::tests` | Automated fixture |
| `gh-rpc` | `rpc_integer_round_trip_layout_and_crash_tail_salvage` | `protocol_csv::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `saturated_channel_closes_at_first_gap_and_never_blocks` | `protocol_csv::tests` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `settings_and_function_directories_are_lazy` | `protocol_csv::tests` | Automated fixture |
| `plain-text` (Mock) | `no_id_commands_require_preview_confirmation_and_timeout_resync` | `protocol_mock` | Automated fixture |
| `plain-text` (Mock) | `plot_consumes_only_current_route_and_revision` | `protocol_mock` | Automated fixture |
| `plain-text` (Mock) | `protocol_revision_and_route` | `protocol_mock` | Automated fixture |
| Shared layer (no single protocol) | `corrupt_unknown_duplicate_or_busy_files_are_not_overwritten` | `protocol_profiles::tests` | Automated fixture |
| `line-delimited` | `delimited_profiles_preserve_empty_and_explicit_mappings` | `protocol_profiles::tests` | Automated fixture |
| `line-delimited` | `named_drafts_round_trip_and_replace_without_live_state` | `protocol_profiles::tests` | Automated fixture |
| Shared layer (no single protocol) | `new_catalog_copies_legacy_on_first_save_and_never_overwrites_it` | `protocol_profiles::tests` | Automated fixture |
| `line-delimited` / `json-lines` | `prefixed_named_and_json_profiles_round_trip_without_changing_existing_profiles` | `protocol_profiles::tests` | Automated fixture |
| `line-regex` | `named_regex_keeps_the_same_row_and_rejects_invalid_configuration` | `protocol_service` | Automated fixture |
| `line-delimited` | `named_vectors_live_tcp_preserve_holes_and_csv_records_only_values` | `protocol_service` | Local TCP |
| `line-delimited` | `numeric_placeholders_keep_the_whole_sample_cursor_without_zero_filling` | `protocol_service` | Automated fixture |
| `line-delimited` | `prefixed_delimited_preview_retains_columns_and_does_not_guess_from_info` | `protocol_service` | Automated fixture |
| `line-delimited` | `preview_uses_complete_records_and_discloses_cursor_gaps` | `protocol_service` | Automated fixture |
| `line-delimited` / `gh-uprotocol` | `tcp_commands_and_two_bindings_are_isolated` | `protocol_service` | Local TCP |
| `gh-uprotocol` / `gh-rpc` | `active_binding_allows_external_stop_and_tracks_only_acknowledged_masks` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `automation_and_protocol_transactions_exclude_each_other_before_submission` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `disconnect_retires_pending_and_legacy_rpc_preview_cannot_bypass_typed_path` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `function_selection_uses_the_current_protocol_and_never_writes` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_cancels_at_request_time_not_delayed_close_time` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_preserves_only_timely_queued_acknowledgements` | `protocol_transaction` | Automated fixture |
| `gh-rpc` | `mcp_fixed_link_status_dispatch_emits_exactly_one_known_read_only_call` | `protocol_transaction` | Automated fixture |
| `gh-rpc` | `mcp_fixed_link_status_does_not_admit_actual_tcp_or_forged_uart_identity` | `protocol_transaction` | Automated fixture |
| `gh-rpc` | `mcp_fixed_link_status_receipt_expires_and_matches_every_identity_part` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `mode_ack_replaces_registration_and_clears_opened_functions_only_on_success` | `protocol_transaction` | Automated fixture |
| `gh-rpc` | `rpc_config_reserves_completion_and_quarantines_an_interrupted_begin` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `timeout_then_late_reply_quarantines_even_after_rebind` | `protocol_transaction` | Automated fixture |
| `gh-uprotocol` / `gh-rpc` | `tx_and_notifications_are_not_ack_and_invalid_previews_never_transmit` | `protocol_transaction` | Automated fixture |
| `line-delimited` | `mixed_log_pair` | `simple_uart` | COM9↔COM10 virtual pair (previously run) |
| `line-delimited` / `line-regex` | `saved_drafts_roundtrip_with_exact_aliases` | `simple_uart` | Automated fixture |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_pair` | `simple_uart` | Virtual serial pair (not rerun here) |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_ui_peer` | `simple_uart` | Interactive peer (not a default pass) |
| `wave-text` / `justfloat` | `waveform_tcp_binding_isolation_and_rebind` | `waveform` | Local TCP |
| `wave-text` | `waveform_txt_requires_regular_utf8_and_accepts_final_line` | `waveform` | Automated fixture |

#### UI, sidebar and preview: `janus-ui` (52)

| Protocol | Test case | Module or target | Run type |
| --- | --- | --- | --- |
| Shared layer (no single protocol) | `bound_scene_uses_mock_sources_not_example_data` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `diagnostic_source_is_only_a_unique_uart_rx_binding` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `exact_protocol_scene_routes` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `fixture_expectations_do_not_mutate_real_catalog` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `raw_history_keeps_device_time_and_decode_result_in_separate_columns` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `raw_status_uses_applied_metadata_not_the_fixture` | `parity::tests` | UI regression |
| Shared layer (no single protocol) | `sample_validation_skips_invalid_rows_and_recovers_after_lf` | `parity::tests` | UI regression |
| `line-delimited` | `mixed_log_editor_round_trips_mode_prefix_and_mapping` | `profile::tests` | UI regression |
| Shared layer (no single protocol) | `profiles_round_trip_without_changing_field_types_or_order` | `profile::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `lists_are_atomic_and_bounded` | `schema_form::device_form::tests` | UI regression |
| `gh-uprotocol` | `factory_reads_are_little_endian_and_session_scoped` | `schema_form::factory_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `multiple_drafts_clear_independently_and_revoke_preview` | `schema_form::function_picker::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `readback_uses_protocol_specific_names_and_only_unknown_count` | `schema_form::function_picker::tests` | UI regression |
| `gh-uprotocol` | `catalog_keeps_shared_opcodes_but_not_composite_workflows` | `schema_form::local_readout::tests` | UI regression |
| `gh-uprotocol` | `only_passive_readouts_and_only_on_gh3220` | `schema_form::local_readout::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `register_rows_require_explicit_service_gate_and_profile` | `schema_form::register_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `register_values_are_hex_counts_are_decimal` | `schema_form::register_form::tests` | UI regression |
| `gh-rpc` | `empty_date_tracks_now_and_custom_date_does_not` | `schema_form::rpc_clock::tests` | UI regression |
| `gh-rpc` | `selected_clock_rejects_dst_gap_and_fold_and_keeps_explicit_offset` | `schema_form::rpc_clock::tests` | UI regression |
| `gh-rpc` | `rpc_pairs_only_no_cross_profile_reuse` | `schema_form::rpc_form::tests` | UI regression |
| `gh-rpc` | `rpc_returns_are_typed` | `schema_form::rpc_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `start_uses_slot_bits_stop_uses_its_own_selection` | `schema_form::sampling_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `choices_and_page_switches_scope_preview_to_one_device` | `schema_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `empty_options_leave_a_disabled_field_with_no_executable_value` | `schema_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `only_registered_gh_queries_dispatch_directly` | `schema_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `output_schema_requires_exact_bounds_and_safe_text` | `schema_form::tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `readout_requires_matching_request_command_and_argument` | `schema_form::tests` | UI regression |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `only_numeric_protocols_offer_the_waveform_shortcut` | `sidebar::tests` | UI regression |
| Shared layer (no single protocol) | `sidebar_binding_is_scoped_and_rejects_stale_or_invalid_requests` | `sidebar::tests` | UI regression |
| `line-delimited` | `sidebar_mixed_log_requests_validate_payload_rules_before_rebind` | `sidebar::tests` | UI regression |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `defaults_preview_all_registered_forms` | `simple::tests` | UI regression |
| `json-lines` | `pointer_and_channel_are_applied` | `simple::tests` | UI regression |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `preview_notice_follows_locale_without_translating_data` | `simple::tests` | UI regression |
| Shared layer (no single protocol) | `binding_callback_starts_lazy_recording_and_tracks_only_live_paths` | `tests` | UI regression |
| Shared layer (no single protocol) | `capture_actions_explain_failures_before_the_worker_starts` | `tests` | UI regression |
| Shared layer (no single protocol) | `capture_path_stays_locked_until_drain_finishes` | `tests` | UI regression |
| `line-delimited` | `column_numbers_start_at_one_and_preserve_empty_cells` | `tests` | UI regression |
| Shared layer (no single protocol) | `csv_permission_error_suggests_changing_folder_without_exposing_raw_details` | `tests` | UI regression |
| Shared layer (no single protocol) | `escapes_preserve_literal_bytes_and_utf8` | `tests` | UI regression |
| Shared layer (no single protocol) | `fresh_binding_selects_all_declared_functions_and_reopen_preserves_subset` | `tests` | UI regression |
| `line-delimited` | `mixed_log_preview_matches_the_configured_parser_and_preserves_column_positions` | `tests` | UI regression |
| `line-delimited` | `named_vector_preview_preserves_field_order_and_skips_only_missing_slots` | `tests` | UI regression |
| Shared layer (no single protocol) | `only_protocol_presentation_is_localized` | `tests` | UI regression |
| Shared layer (no single protocol) | `portable_binding_saves_beside_the_executable` | `tests` | Manual UI check (not rerun here) |
| `json-lines` | `prefixed_json_preview_keeps_literal_escape_sequences` | `tests` | UI regression |
| Shared layer (no single protocol) | `protocol_footer_uses_live_counts_and_omits_empty_diagnostics` | `tests` | UI regression |
| Shared layer (no single protocol) | `protocol_revision_and_route` | `tests` | UI regression |
| Shared layer (no single protocol) | `protocol_tab_caption_follows_locale_without_rebinding` | `tests` | UI regression |
| `line-regex` | `regexp_supports_names_and_numeric_captures` | `tests` | UI regression |
| Shared layer (no single protocol) | `reuse_requires_exact_route_epoch_and_binding` | `tests` | UI regression |
| Shared layer (no single protocol) | `successful_rebind_updates_one_tab_without_inheriting_device_drafts` | `tests` | UI regression |
| `gh-uprotocol` / `gh-rpc` | `typed_history_is_bounded_and_does_not_mix_tx` | `tests` | UI regression |

#### Standalone test peer: `tests/test_protocol_server.py` (7)

| Protocol | Test case | Module or target | Run type |
| --- | --- | --- | --- |
| Automation peer (not a decoder) | `test_automation_local_tcp` | `test_protocol_server.py` | Local TCP |
| Automation peer (not a decoder) | `test_automation_responses_and_tick` | `test_protocol_server.py` | Test peer |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `test_default_waveforms_move_and_resync` | `test_protocol_server.py` | Test peer |
| `gh-uprotocol` / `gh-rpc` | `test_gh_streams_start_and_stop` | `test_protocol_server.py` | Test peer |
| `gh-uprotocol` | `test_gh3220_fragmented_registers_and_isolation` | `test_protocol_server.py` | Test peer |
| `gh-rpc` | `test_ghrpc_fragmented_version_and_wrong_checksum` | `test_protocol_server.py` | Test peer |
| Automation peer (not a decoder) | `test_serial_style_fragmented_reads` | `test_protocol_server.py` | Test peer |
