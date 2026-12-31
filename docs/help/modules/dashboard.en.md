# Online dashboard

The dashboard combines **live decoded data** from one or more connected devices into a reusable layout for monitoring signals, states, waveforms, and receive logs. It also supports offline local CSV replay through a reusable layout. It complements the independent [Charts and CSV](plot.en.md) workspace: the dashboard is intended for online monitoring and layout reuse; index large historical recordings, zoom, measure, and export in Charts. A dashboard is not a transport protocol and never opens connections, sends commands, or changes the target automatically.

## Open and bind sources

1. Open a serial, TCP, BLE, RTT, or other supported session. To visualize numeric fields, select and apply the correct rule in [Device protocols and recording](protocols.en.md) and wait for a valid record. Use the read-only terminal for raw RX text or HEX.
2. Select **Dashboard** in the main navigation or use the dashboard shortcut on a device-protocol page. **New** creates a blank layout; the board picker switches saved layouts. Enter **Edit** to configure the board; **Done** returns to monitoring.
3. Open **Sources**, select a current open device/protocol, then create or bind a logical source (S1, S2, and so on). Expand its functions or fields and choose a widget. For related data, add the first field and then append other fields from the same record to that widget. Do not treat fields from separate devices as one sample.
4. Select a card and open **Properties → Component** to set its type, display mode, unit and widget parameters. **Properties → Layout** sets its section, width, height and position. Click Done when finished.

![Dashboard source selection](../images/dashboard-source.jpg)

*TCP simulator example: select one logical COBS source and inspect parsed fields. Identically named device fields remain isolated by their actual session and protocol binding.*

![Dashboard component properties](../images/dashboard-component.jpg)

*Select a numeric-rows card in Edit mode to configure its component properties on the right.*

Logical source, protocol version, function/field identity and the actual active session determine eligibility. Rebind explicitly when a session or decoder changes. A disconnected session can retain its last displayed snapshot, clearly marked Disconnected; if a maximum age is configured, the expired display is still subject to that setting. A changed binding revision never reuses retired field values.

## Layouts and templates

The 24-column canvas supports dragging a card title, resizing its lower-right handle, or setting geometry in Properties. Widgets have their own minimum dimensions; narrow windows reflow cards without dropping fields, and gaps can compact upward. Sections support collapse, source filters and explicit numeric predicates (equal, greater than or equal, less than or equal); a section filter only affects the display.

- The two editing sidebars start collapsed; open Sources or Properties as needed. A narrow window prioritizes the last chosen sidebar. Use Done to monitor the canvas, or Full screen to expand the work area.
- Section column presets (1, 2, 3 or 4) arrange only the selected section into equal-width columns, preserving card heights, content and bindings. One Undo restores its previous layout.
- Undo and Redo apply to layout edits. Save records the current layout; Save as creates an independent copy. Reopen saved layouts from the picker.
- Import and Export use layout JSON. Export shows the titles, aliases, fields, rules and other shared data for review. A template includes logical sources, protocol IDs/versions, fields, units, geometry, display settings and rules, not runtime samples, connection credentials or transient session IDs. Explicitly match current sessions after import; avoid putting sensitive data in labels.
- Up to 64 saved layouts; each permits up to 16 logical sources, 32 sections and 64 widgets. Each template is at most 512 KiB. Unknown or incompatible templates are not silently interpreted. Layouts are not raw data backups.

![Dashboard layout properties](../images/dashboard-layout.jpg)

*Layout properties group section naming, filters and geometry separately from component settings.*

## Widgets and parameters

The picker groups display modes into families, such as Numeric card, Gauge, Status panel, Spectral analysis and Orientation. Add a Read-only terminal through the source-level entry. The following describes actual widget modes. Ordinary units are labels, not implicit conversion; modes with physical unit semantics require explicit units.

| Widget or mode | Required data and parameters | Behavior |
| --- | --- | --- |
| Numeric card: Large number | One numeric field, unit; optional display clamp | Current valid reading; missing does not become zero. |
| Numeric card: Numeric rows | 1–4 same-source fields; per-row label, unit and invalid rule; optional display clamp | Stable label/value/unit columns; rows independently hold valid readings. |
| Numeric card: Mini trend | One numeric field, unit | Latest reading and up to 128 recent records. |
| Trend | Up to four traces | Independent Y axes; explicitly share compatible axes, reviewing unknown or mixed units. Sharing does not rescale samples. Separate sources are allowed, but never treated as one record. |
| Table | One field or up to four same-source fields | Most recent 128 exact same-source rows, scrollable newest first; relative time, sequence and original values, with absent cells left blank. The card header offers Copy table as CSV and Export table CSV (sequence, time, gap marker, fields and units; the currently displayed, paused/filtered window only, not a full recording; spreadsheet-safe text escaping). |
| Statistics | One numeric field | Up to 128 recent records: current, delta between adjacent valid continuous records, min, max, mean, standard deviation and valid count; not full-file statistics. |
| Gauge: Auto range | One numeric field | Uses observed recent extrema and displays the current value, not engineering alarm limits. |
| Gauge: Fixed range | Min, max, optional low/high warnings | Comma-separated values such as `0,100,10,90`; default 0–100, optional warnings blank. Finite min < max; warnings within the range. Out-of-range raw reading remains visible; no device action. |
| Status panel: Bit grid | One native integer bit field | No inferred bitmask from a floating-point value. |
| Status panel: Single lamp | Bit index 0–31, invert | Reads the specified integer bit; missing is unknown, not off. Single-lamp mode independently remembers its selected bit and invert flag. |
| Status panel: LED panel | Up to 16 same-record fields; label, color, optional bit and invert | Without a bit, finite nonzero numeric values mean on. Bit mode requires a native integer. Green, accent, amber and red are available. Missing is unknown. Switching modes never overwrites an existing panel’s per-entry bit, inversion, label or color. Only the first promotion from a single lamp to a previously unconfigured panel may initialize its first lamp from the single-lamp bit and inversion. |
| Heatmap | Recent intensity history from one source | Up to 32 related channel rows and 128 actual record columns, exact sequence/value on hover. Missing is distinct from zero, not an interpolation or full recording. |
| XY scatter | X and Y fields from the same record | Each point represents an actual record; no nearest-time matching of separate devices. |
| Spectral analysis: Live spectrum | 1–4 numeric fields of the same exact source and group; explicit sample rate Hz; 16/32/64/128 samples; Hann or rectangular window; amplitude or PSD | Default 128 samples, Hann and amplitude. Each field has an independent labeled spectrum, unit and scale from the same record window. Missing/discontinuous samples invalidate the affected channel, never fill zeros. Enter actual uniform Fs; resolution Fs/N and Nyquist Fs/2. Host arrival rate is not inferred as sample rate. |
| Spectral analysis: Waterfall | One numeric field and spectrum parameters | Limited spectral history, up to 64 spectrum snapshots; not a raw waveform recording. |
| Bar chart | Up to eight same-record numeric fields | Compare current same-record values; units must all match or all be blank, otherwise comparison is unavailable. |
| Histogram | One field, 4–64 bins, 16–256 history records | Default 16 bins and 128 history records; distribution of actual valid observations. |
| Radar | Up to eight same-record numeric fields, each with min and max | Explicit finite range, min < max, default 0–100. Original values and units stay visible; normalization is visual only. |
| Compass | One angle field | Declare an angle unit such as `deg`; normalizes supplied heading to 0–360°, clockwise from north; not an inferred true-north magnetometer solution. |
| Orientation: Euler angles | Roll, Pitch, Yaw, in order; explicit angle units (e.g. deg) | Right-hand convention Rz(yaw)·Ry(pitch)·Rx(roll). |
| Orientation: Gravity tilt | ACC X/Y/Z; `g`, `m/s²`, or explicit sensitivity such as `512LSB/G` | Gravity yields tilt, not absolute heading; dynamic acceleration can bias the estimate. |
| Orientation: 6-axis fusion | ACC X/Y/Z then GYRO X/Y/Z in the same record; actual sample rate Hz and declared units | `512LSB/G` means 512 raw counts equal 1g; gyro needs `deg/s`, `rad/s`, or a supported LSB/dps sensitivity. Estimated orientation is not calibrated navigation; yaw can drift. |
| Offline GPS track | Latitude then longitude from the same record; both units `deg` | Latitude −90–90°, longitude −180–180°. Up to 128 recent points; supports tracks across the dateline using bundled public-domain Natural Earth geographic context. No online map or geocoding requests. |
| 3D trajectory | Same-record X/Y/Z position fields, equal units (e.g. `m`) or all blank | Up to 128 real position points with a common scale and interactive orientation/zoom. No displacement derived by integrating accelerometer data. |
| Read-only terminal | One logical source; HEX, timestamps, Follow | Actual RX bytes, not reconstructed numeric values. Ordinary serial/TCP, default RTT channel or selected BLE receive characteristic. Does not mix auxiliary RTT channels, MQTT topics or UDP peers, and cannot send. Up to 256 cached chunks, most recent 64 displayed, each at most 1024 bytes; truncated/omitted data is indicated. The card header opens only the matching existing connection; disabled for disconnected, stale, rebound, recording-replay or missing tabs. It never opens or reconnects a session. |

The following Windows Release captures use independent local TCP synthetic sources; device labels and readings are examples, not hardware measurements. The overview, spectrum, position/data grid and paused-scroll captures verify v0.7.1 functionality; orientation and lamp examples are retained from the prior version. The UI captures are in Chinese (English fixture/card labels are shown where provided); this English guide uses translated captions, not separately captured English screens.

![Multi-widget online dashboard overview](../images/dashboard-gallery-overview.jpg)

*Combine large and multi-row values, auto/fixed gauges, a two-trace trend (the widget supports up to four traces), a mini trend and state lamps in the same layout.*

![Live spectrum and statistical analysis widgets](../images/dashboard-gallery-analysis.jpg)

*The same online source provides live FFT, waterfall, statistics, histogram and radar; the XY and bar areas are visible at the bottom.*

![Compass and three-axis orientation widgets](../images/dashboard-gallery-motion.jpg)

*Compass, Euler angles and gravity tilt use explicitly selected angle/physical units; other motion and position widgets are visible below.*

![Six-axis orientation, position tracks, data grid and RX log](../images/dashboard-gallery-data.jpg)

*Six-axis orientation, offline GPS, actual XYZ trajectory, same-record data grid and actual raw RX bytes in one workspace.*

![Scrolling historical data grid rows while paused](../images/dashboard-table-paused-scroll.jpg)

*Pausing the dashboard and scrolling the table shows earlier records from the same frozen window without changing field-to-row alignment.*

![Single-lamp state after reopening layout](../images/dashboard-lamp-reopen.jpg)

*After reopening the saved layout, inspect the single-lamp bit/state using synthetic frame 10; no device control is sent.*

## Invalid-value filtering

Filtering is **off by default**. Zero, negative numbers and other finite values can be valid measurements. Enter an explicit rule under **Properties → Display settings → Invalid values** and enable it. The rule affects only that widget's presentation, not original protocol records, receive logs, other widgets, CSV output or target data.

| Example rule | Excluded values |
| --- | --- |
| `0` | Exactly zero. |
| `-1;0;65535` | Explicit sentinel values separated by semicolons (union). |
| `[0,1]` | Closed interval: includes 0 and 1. |
| `(90,110]` | Greater than 90 and at most 110. |
| `-1;[90,110];(200,300)` | Union of points and intervals. |

Only finite numbers and valid intervals; a rule is at most 32 items and 512 bytes. Reversed/empty open intervals and malformed expressions are rejected. Numeric rows can add a **Row filter** to the card filter: the two form a union, and turning a row filter off does not turn off the card rule or other rows. Independent scalar/trace/row displays filter independently; same-record widgets operate on eligible actual records rather than synthesizing values from different samples.

With an invalid rule enabled, the heatmap examines the actual channel family that it displays, not merely the anchor field. If any finite value from that family in the same actual record matches the rule, the entire record column is excluded from that heatmap. Other channel families and missing optional indices do not incorrectly reject a column or produce zeros. A column with no actual finite value in the displayed family cannot replace a previously accepted column; the last valid display is held. Zero can still be valid when filtering is disabled.

If no valid sample exists, the display is a placeholder/No valid value. Once a valid sample exists, newly invalid values keep the last valid display with an explicit held state and the original sequence/time. No new valid record is fabricated. On a valid new sample, the widget updates normally. Decoder errors and protocol-level missing values are separate conditions; a display filter cannot fix an incorrect protocol.

Large-number and numeric-row cards also accept an optional finite `min,max` under **Properties → Display settings → Display clamp**, e.g. `-10,100`; min must not exceed max. Clear the field and confirm to disable (the default). Each numeric row in that card uses this numeric range independently, without converting units. A reading outside the range displays the exact boundary in the warning color; the tooltip identifies the clamp and the complete original value. Click to copy the **unclamped original value** (with filtering enabled, this is the currently selected or held reading). Missing and non-finite values are not filled or fabricated. Filter decisions, timestamps/sequence, trends, statistics, other widgets, CSV and device data stay unchanged. Switching to an unsupported display mode clears the clamp.

![Invalid-value held comparison](../images/dashboard-invalid-held.jpg)

*The same CH1 receives 0: Default displays 0, while exact-zero and closed-range cards hold their previous 42. The numeric rows update independently. Inputs are from a local synthetic device.*

![Dark-theme interval-filter comparison](../images/dashboard-invalid-partial.jpg)

*When CH1 becomes 0.5, the exact-zero card resumes while the closed interval [0,1] still holds 42; independent row filters make their own decisions.*

![Heatmap full-column invalid-value filtering comparison](../images/dashboard-heatmap-filter.jpg)

*The same synthetic channel family: unfiltered on the left, entire matching record columns excluded on the right. Actual samples resume when valid input returns.*

## Pause, resume and troubleshooting

- Pause freezes the dashboard display, not device reception or decoding. Resume shows the latest eligible buffered view. Connection loss, source revision change and configured expiry remain distinct. No hardware reconnect or write is triggered by the dashboard itself.
- Inspect original decoded values and diagnostics in Device Protocols. Read-only RX status is separate from numeric decode errors; a healthy raw RX log does not prove the rule is correct.
- **No fields:** verify the session is open, the decoder was applied, and the current group has actual records. If only raw traffic exists, add a terminal rather than a numeric card.
- **No values after import:** a template stores logical source aliases, not live sessions; edit the board and explicitly bind the current matching source.
- **Unexpected FFT, stats or orientation:** check actual sample rate, physical units, field order, missing values and continuity. A serial baud rate is not a sensor sample rate.
- **Cannot save:** check configuration-directory access or use Save as to keep a separate layout. Exporting a template does not export measurements; record CSV or raw traffic from the device/protocol workspace.

- **Offline CSV replay:** open the dashboard layout to reuse it when no live source is bound to that board. For a layout with live bindings, Save as creates an independent copy without disconnecting the original device. In Edit → Sources, explicitly select a logical slot with generic numeric/text fields and choose Replay CSV. Select Janus protocol CSV or wide CSV; for a wide file designate its actual timestamp column (milliseconds/seconds) or sample rate in Hz, and optionally skip rows before the header. Select a local `.csv`; field names match exactly. No same-name live source or unrelated group is used. With no recorded clock, timing comes only from the configured sample rate. The first record is relative time zero and duplicate timestamps are preserved. Opening a recording never creates a connection, reads/writes a device, or starts capture.
- **Playback controls:** play/pause, 0.25×/0.5×/1×/2×/4×, and Seek row (one-based actual record position). Seeking pauses and clears the previous display generation; play to resume. Stop replay or switch boards to release the recording source, keeping the layout unchanged. The selected file and runtime identity are never stored in a template or automatically reopened after restart. Playback stops if a change to the open recording's length or modification timestamp is detected; select a completed recording and reopen it.
- **Recording format boundaries:** wide CSV fields come from the same original row. Generic numeric cells use finite IEEE-754 double-precision (f64) values; lossless playback of integers outside the exact floating-point range or arbitrary-precision decimals is not guaranteed. Wide CSV tolerates omitted trailing signal cells or extra empty trailing cells without shifting or zero-filling; nonempty overflow and missing time still fail. Janus long CSV requires its exact `TimeMs,Field,Value,Text` header and TimeMs/Field, permits omitted trailing Value/Text (missing values remain absent), and rejects extra columns. Replay matches Field exactly as stored, up to 128 bytes per name. The legacy format cannot distinguish a spreadsheet protection prefix from a literal apostrophe. For example, `-temp` saved as `'-temp` will not match `-temp` automatically. The long CSV does not encode original frame boundaries, so each physical CSV record is replayed separately, never joined just because timestamps match. For nonempty Text, the Value=0 export placeholder is not a numeric sample. The legacy format cannot distinguish empty text from numeric zero; with empty Text the numeric column is read. Long recordings support scalars, independent number rows, traces, statistics and sparse tables; FFT/vectors that require a synchronized full record need wide CSV. GH/RPC-specific metadata, raw RX terminal, and engineering tasks are not restored; unavailable widgets never reuse old session results. Invalid-value and section filters affect only replay displays. Original CSV is untouched; use the toolbox's Capture replay for raw capture files.
- **Waveform axis:** for a single exact source and group, the clock/# button toggles relative time and received record sequence (not a device Frame ID). Missing record sequences have no measurement; different sources/groups stay time-based. Switching clears only X view/selection history, preserving Y scale and line visibility; rebinding or replay seeking starts a new view. Plot snapshots retain this axis.
- **Recovering a failed template save:** a temporary-file write or sync failure does not publish an incomplete template, preserving the previously saved layout independently of the active draft. Resolve disk space or permissions, then retry. If the original file was externally changed or damaged, recover the still-open draft using Save as rather than overwriting that file. A damaged file does not hide other valid boards. This cannot reconstruct data already lost without an active draft or backup.
