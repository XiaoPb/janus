# Waveforms and CSV

## Open and use

- **Local file:** In Charts, open the data source page and choose **Open CSV** on the **Select a local CSV file** card. CSV, TXT, and All files are picker filters; every file is parsed as CSV, not as a device text protocol. The first import previews the opening rows so you can confirm skipped rows, a header, the X axis, and selected columns. Each file has its own tab.
- **Live data:** Connect a device and bind a parser in Device Protocols. In Charts, select the device and function and open the live plot. The waveform shortcut in a device session can configure the parser and open a detached plot. Live charts use finite values from decoded records, not unparsed log text.
- **Add a chart:** Each new card has its own channel selector. Select up to four traces per chart, in source order. Add another card to separate different signals or scales.

![Chart data source selection](../images/plot-source.jpg)

*Open a data source and choose a local CSV file or a bound device protocol.*

Every chart, including GH live presets, displays at most four traces. HRV uses a four-channel RRI chart and a separate confidence/count chart, with independent Y axes. With linked X enabled, hovering either algorithm chart reads the same source sample on both; only the hovered chart displays a mouse Y value. Normal-length legend names remain complete; unusually long names are shortened with their full names available on hover. Missing channel values are not substituted with nearby samples or zeros. Each chart retains its per-trace offsets. The cursor readout has a translucent theme background so values, grid and underlying curves can be read together.

## Things to know

A local file must be UTF-8 (BOM allowed); quoted fields, doubled quotes, and embedded newlines are supported. Small files retain the 8 MiB, 100,000 data-record, 512-column, and 2,000,000-cell import budget. Larger files use a background read-only index by default, with zoom across the complete row domain, without copying or rewriting the original. Boundaries are 1 GiB, 10 million logical data records, 512 columns, 100 million cells, 8 MiB per record, 32 MiB index and 16 MiB raw-block cache per source. The first limit exceeded produces a clear error. Initial preview is limited to five physical lines and 256 KiB. Indexing allows progress and cancellation; failure or cancellation leaves an existing plot unchanged. Reopening the same path focuses the existing tab; explicitly change import settings or close and reopen to rebuild.

Explicit time/numeric X must be nondecreasing. Equal X values keep original row order: exact hover selects the first equal row, a nearest tie selects the predecessor. A decrease reports the original row, never silently sorts. Export retains the original X field spelling. Data must be finite; empty cells are gaps, N/A is missing only when enabled, and zero remains a real value. An idle chart shows its last accepted snapshot; subsequent queries/exports check source identity and changes require reindexing. Windows excludes concurrent writes/deletion while the file is open. Offline import, replay, preview and export never send device data.

Choose **Use legacy segmented mode** for older recordings up to 64 MiB: select complete segments by number or Previous/Next, preserving headers and raw explicit X. You can switch back to the full indexed mode. Index/sample-rate X and preview error row numbers are relative to the selected legacy segment.

## CSV column compatibility

| File shape | Handling |
| --- | --- |
| Extra empty trailing delimiters in data | Ignore excess empty cells without shifting values. |
| Extra unnamed trailing header slots with no data | Drop only those unnamed empty columns. |
| Interior unnamed header or populated unnamed trailing header | Generate unique N/A, N/A 2, etc. names while preserving column positions. |
| Consistent populated columns beyond the header | Generate N/A names if at least two records physically cover the last populated extra column; counts of trailing empty delimiters may vary. |
| Missing named trailing data | Preserve named columns and leave gaps, not zeros. |
| One-record undeclared overflow, or inconsistent populated overflow | Report an error rather than guess column alignment. |

Explicit X must still be valid and nondecreasing. Headerless mode requires consistent width; genuine duplicate names, malformed CSV and invalid encoding remain errors. Source files are never modified.

## Configure CSV and the X axis

1. **Skip rows** counts physical lines at the start of the file. Enter 1, for example, to ignore a comment on the first line. Turn **Header** on if the first remaining record names the columns; otherwise it is a data row and columns become C1, C2, and so on. Real header names must be unique ignoring case. Blank headers and trailing delimiters follow the compatibility rules above.
2. **Default X:** With no X column, the sample rate can turn sample order into relative time. At the default 25 Hz, samples are 0.04 s apart. If the rate is unknown, leave it blank to use the sample index. Estimated time is not a device clock, and a live sample index is not the device's Frame ID.
3. **Time X:** Let Janus recognize a seconds header (Time, Time (s), Timestamp, or Timestamp (s)), or choose a one-based column explicitly. Use decimal seconds, not ISO dates or integer milliseconds disguised as seconds. Recognized Unix-seconds columns can display in the local time zone. An explicit time column takes precedence over the sample rate.
4. **Numeric X:** Choose numeric X and a column to retain its units, such as distance, ticks, or sequence numbers. The sample rate does not convert it. Time and numeric X must contain valid, non-decreasing values. Ties are allowed; correct blanks and reversals in the source. Don't also select the X column as a Y series.
5. **Data columns:** Leave blank to use remaining columns, or give a comma-separated list of one-based numeric columns. For columns time (s), CH0, CH1, comment, choose time column 1 and data columns 2,3. A failed reload leaves the previously valid plot open so you can fix the import settings.

![Initial CSV import preview](../images/plot-import.jpg)

*On first import, inspect the opening rows before confirming header, skipped rows, and X axis.*

## Zoom, link, and analyze

| Action | Effect |
| --- | --- |
| Wheel alone | Scrolls the page, without zooming. |
| Ctrl/⌘ + wheel | Zooms X around the pointer. Add Shift to zoom Y. |
| Box zoom, pan, measurement | Enable box zoom, then drag over the main chart to zoom. Alt + drag temporarily pans; Shift + drag measures a separate range. Esc cancels an uncommitted drag. |
| Undo and redo | With the chart focused, Ctrl/⌘ + Z undoes the previous X-range change; Ctrl/⌘ + Shift + Z redoes it. Linked charts share the X range without changing Y groups or scales. |
| Arrow keys, full range | Focus the chart: left/right pan X, Shift + left/right adjust the left edge, Alt + left/right adjust the right edge, and up/down zoom Y. Double-click restores the full X range; Home also resets the focused chart's Y scale to 1. |
| Overview | Drag its middle to pan, handles to resize, click outside to jump, or drag out a new range. |
| Link X | Shares visible X ranges across cards, without synchronizing Y groups or scales. |

- **Y axes and readout:** Each visible trace starts with its own axis. In Analysis, group traces with compatible units and scales; leave unlike units separate. Two lines at the same screen height on independent axes do not necessarily have the same value. The first Analysis column chooses one visible trace for the crosshair readout without changing that trace's axis group.
- **Statistics and offset:** Analysis lists max, min, mean, and difference for the current range, not necessarily the whole file. A trace's X offset aligns it visually without modifying source data. With focus on the offset field, use arrow keys or the wheel; Shift makes larger adjustments.
- **Time progression:** Pause freezes the live view while incoming samples continue buffering. Resume jumps to the newest buffered sample. Panning or zooming leaves follow mode; use Follow latest to return. CSV playback advances display through the local file only. Detaching a chart does not create a second device subscription for the same tab.

![Charts and CSV screen](../images/plot.jpg)

*Chart from the sample CSV: select channels by name and inspect data with zoom, overview, and analysis controls.*

![Multi-channel statistics](../images/plot-analysis.jpg)

*Analysis mode combines raw channel statistics, Y-axis groups, offsets, and readout-axis selection.*

## Preview, export, and troubleshoot

In Analysis, choose CSV preview from a trace menu to review one trace, or whole-chart CSV preview for all visible traces. Multi-trace output follows the source row and channel order. Offsets only decide whether a trace value is inside the range; cells outside it are blank. An explicitly chosen X column retains its original field text in preview and in saved CSV. This is a slice of the visible data, not an unparsed device log or full recording backup.

- **No lines:** Select valid channels, check that data is in the viewport, and that live plotting is not paused. Try Full range. If the live parser has no samples, check Device Protocols before adjusting zoom.
- **Time looks wrong:** Check the X mode, column, and units. Convert milliseconds to decimal seconds for a time X, or use numeric X to keep the original unit. Use the actual time column for irregular samples instead of estimating with a fixed rate.
- **Gaps:** Check empty values, optional N/A values, or a gap in live history. Janus does not connect across missing data or replace it with zero.

For indexed CSV, preview displays at most 1,000 data records and 2 MiB; Save streams the entire frozen selection, not a truncated preview, up to 4 GiB. Existing files are not overwritten. Hover and statistics query original rows, while the displayed curves use a bounded envelope; exact statistics do not derive from displayed samples.

![Chart CSV preview](../images/plot-csv-preview.jpg)

*CSV preview in Analysis shows the original X field and selected traces, with an option to save.*
