# Dashboard P1: invalid-value filters and native telemetry

## Invalid values / 无效值过滤

- Default: disabled for every widget. Configure an individual widget in its properties, and use Row filter to configure an individual row of a multi-value card. Numeric values are matched against the union of rules, for example `0;[-10,-1);(100,200]`. Brackets include endpoints, parentheses exclude them. Separate rules with semicolons. Applying an empty expression disables that filter.
- With active numeric filtering, missing/non-finite samples and matching values are not accepted by that projection. Other cards, the shared feed, raw bytes, parsed protocol records and CSV are unchanged; a genuine zero remains valid unless explicitly excluded. Multi-value row filters operate independently. Vector components use the same accepted record rather than combining measurements from different timestamps. Text/AGC fields are not numeric filters.
- Current-value cards retain their last valid value, mark it Held with record sequence and relative time, or show No valid value if no acceptable sample has been observed. Time-series gaps are preserved instead of inserting synthetic values. Disconnect/pause, source rebind and explicit clear follow source identity/epoch and watermark, not a previous device's data. A bounded ring overrun that hides unobserved samples cannot be treated as an uninterrupted history.
- Layout templates persist the optional per-card/per-row rules; older templates without rules remain unfiltered. Rules are limited to 512 bytes and 32 terms, with finite endpoints; invalid expressions do not replace a valid configuration.

## Native frames / 原生帧协议

See [Chinese help](../help/modules/protocols.md) and [English help](../help/modules/protocols.en.md) for grammar and four wire examples. This is an RX-only protocol for framed binary telemetry, not a device command protocol. TCP stream, serial and BLE paths are intended; UDP/MQTT are not offered by this schema. The profile catalog stores native framing and mapping in version 3, without overwriting older catalogs.

COBS and SLIP delimit independently of transport read boundaries. The payload is a flat MessagePack map/array or typed little-/big-endian TLV mapping. Named numeric, text and byte fields have explicit types. Affine and diff transforms are per source; missing/malformed frames break continuity. The parser does not silently round integers not exactly representable in its numeric representation. Raw receive data remain intact; long-format CSV records actual decoded fields only. Lua's private reader uses the same streaming decoder; it advertises no write or frame-send command.

## Regression and follow-up

- Local commits: native protocol `2d4dfe6`; invalid-value filters `428a6fc`.
- `cargo test --locked -p janus-protocols -p janus-services -p janus-ui --all-features --lib`: protocol 135, service 419, UI 1208 passed, 0 failures, 28 ignored (existing gated tests). The nested runtime-log subprocess is not counted twice.
- Normal Release with Lua Worker enabled built successfully (optimized, 1m 26s); SHA256 BE3F3470C865AD9FDBDDFDDDF1974D1262202C1BD8F9B45DE98CF5C76AFC7CE6, 96720896 bytes. Native external fixture data and manual visual checks are separate from automated regressions; no physical-device or screenshot acceptance is claimed yet.
- External test fixtures are in the ignored build tree `target/dashboard-p1-check/invalid-visual-1548`. JustFloat at TCP localhost 41397, COBS MessagePack 41398, SLIP TLV 41399. The phase files control deterministic invalid, valid, hold, partial/recovery, split, missing and malformed records; the expected-phase and expected-CSV files serve as independent visual/data oracles. When validating, use a normal production Release and an isolated user profile. Do not enable internal Mock mode. No physical targets or cloud/map access are required.
- Remaining: actual Release UI screenshots and external stream verification; main 6.3 review after quota recovery. Image component remains excluded by request, no push or release.

## Actual Windows Release acceptance, 16:07–16:12 (2026-12-30)

Normal Janus UI, no internal Mock. Connected the real localhost TCP peer 41397, selected JustFloat, imported the template and explicitly bound its S1 logical slot. Fixture logged all five phases at 20Hz; application received real binary data. The following displayed values matched the independent oracle:

| Phase | CH1 default | CH1 invalid 0 | CH1 invalid [0,1] | independent CH2 / CH3 / CH4 |
| --- | --- | --- | --- | --- |
| no_valid | 0 | no valid | no valid | no valid / no valid / no valid |
| valid | 42 | 42 | 42 | 25 / 31 / 10 |
| hold | 0 | 42 held | 42 held | 25 held / 33 / 10 held |
| partial | 0.5 | 0.5 | 42 held | 40 / 33 held / 12 |
| recover | 84 | 84 | 84 | 55 / 35 / 14 |

Hold was still correct after more than 256 incoming records; the retained sequence 2778 and timestamp remained fixed. While paused, changing the external source to partial did not change any displayed value; resuming applied the partial state. Dark and light themes checked. After recovery, saved the test layout; explicitly disconnected TCP and verified all six values remained, with every card marked disconnected. No physical device was used. Evidence PNGs under the ignored acceptance directory (captured from actual normal UI; top blank margin from screenshot save workflow):
- 01-hold-light.png SHA256 89F8A74FC00638153506C50BCDE87B744A2D6317BD691890B2EAF3DDB66C3F35
- 02-partial-dark.png SHA256 5F84854D92BCC3AB012020310DEF397A1D3BB1F52C76C0F995A9D2477706F292

Both images delivered privately. Native-frame graphical live acceptance is still separate; the normal application was minimized before the next test. No simulated fixture was claimed to be physical data.

Additional golden TCP/CSV regression 2fadb49 exercises both COBS MessagePack and SLIP TLV through real local TCP sockets, with fragmented input (including escaped SLIP delimiter), missing fields, malformed frame and recovery. Each mode: 6 records, 1 error, exact 22 CSV field rows. Passed once via cargo test and three direct repeat runs (4/4); no application Mock, no physical hardware. UI-only acceptance of native streams remains pending.

## Equal-value recovery regression (18:25)

Added `filtered_equal_value_recovery_advances_sample_and_clears_held` with production AppService and a real loopback TCP peer: x=42 → rejected x=0 → fresh x=42, independent y=1,2,3. Asserted the filter holds the original sequence/time at the rejected sample, then advances to sequence 3 and newer timestamp, clears Held despite the same displayed value, leaves a gap, and keeps the unrelated unfiltered card updated including the zero. The original source retains [42,0,42] and actual finalized CSV contains all six original x/y field rows in order. Optimized Release targeted test passed, then all three real TCP source filtering tests passed, 0 failures. No production runtime code change. Evidence: target/dashboard-p1-check/invalid-visual-1548/equal-value-{recovery,filter-suite}-release.log.

## Compact status presentation (18:31 user feedback)

The earlier actual screenshot revealed a full metadata line beneath each held multi-number row. This removed readout space and disrupted visual rhythm. The card now retains only a fixed 12 px (bounded by available width) horizontal warning-dot slot for a held/no-valid row; the exact state, sequence and timestamp remain on hover. Header status is short in normal browsing, includes all per-row status details on hover, and hides the ordinary redundant type caption (retained while editing). Disconnect/pause/unbound/decode warnings are still surfaced. Layout, data provenance, filter rules, original values, and CSV are unchanged.

Optimized Release dashboard regression: 166 passed, 0 failed, 6 ignored. Added fixed geometry at 0/5/134/214/600 px and short-status equal-value recovery regression. UI package fmt/diff check passed. Normal Release binary SHA256 9FB8A4B2B7FC440A7263702082CB06C33CC70446BD04C23A64AF194F52718EA1, 96,257,024 bytes; Lua worker remains alongside candidate. Native visual acceptance pending; do not claim screenshots before observed.

## Native desktop review (20:00–20:10)

The resumed desktop session ran the ordinary Release candidate, not the application Mock path. Screenshots from `target/dashboard-p1-check/native-review-2000/01-layout.png` through `12-slip-advance.png` establish actual component/layout tabs, grouped source binding, compact Held markers in light/dark themes, and both live native protocol streams. The external fixture logs `native-cobs-frames.log` and `native-slip-frames.log` record the transmitted byte sequence (including split COBS and escaped SLIP) and expected results. Separate real exported CSV files under `data-root/data/NativeFrame` each contain exactly 22 rows in six receive-timestamp groups; a field-by-field, value-by-value, and text-by-text comparison to `invalid-visual-1548/native/expected-csv-fields.csv` found zero mismatches for both files. A partial frame creates no extra output row, missing x is absent instead of invented, malformed frame does not create a record, and diff resets then recovers correctly. Evidence is software/localhost only. The old SmartScreen attempt is not used as visual evidence; screenshots were captured by the resumed actual desktop session. Independent review found a status-panel mode roundtrip and heatmap whole-record filtering issue, which must be fixed and retested before release.

## Release gate fixes (20:13 review)

Two regressions were reproduced against the pre-fix source (`red-dashboard-tests.log`): 166 passing, exactly 2 failures. `single_lamp_settings_do_not_overwrite_panel_first_entry` showed a panel alarm's bit 11/invert false replaced by single-lamp bit 4/invert true. `heatmap_invalid_rules_apply_to_present_family_not_only_anchor` showed a displayed non-anchor zero erroneously accepted as a new column. The fix stores dormant single-lamp settings independently of existing panel entries (old layouts without the optional field still load), retains a first promotion only when there was no previous panel, and clears field-specific memory if its first field is removed. Heatmap's renderer and invalid filter share one bounded extraction of actual family cells; any finite matching value rejects the entire original record, absent optional channels stay missing, and unrelated fields do not reject. The incremental projection keeps the same session/group/mask/rule identity, advances by newly available sequence and does not change raw source/CSV; previous accepted field identity survives label/unit/axis edits. MCP catalog and admission share the existing typed binding contracts; native-frame is available in UI and private Lua decoding but not advertised as a direct MCP bindable decoder.

Final integrated optimized Release (`green-integrated-isolated-temp.log`) passed protocols 135, services 420, UI 1215 (1,770 total, 0 failed, 23 ignored). Both red tests and new legacy roundtrip, duplicate/nonfinite family, incremental mask and MCP negative-authorization tests passed. First attempt encountered Win32 access-denied errors creating test artifacts in default TEMP (services 130 failures; 116 explicit PermissionDenied); rerun with fresh writable repository-ignored TEMP/TMP succeeded without changing test or production code, ACL, or assertions. The new fixes still need final graphical validation against external fixtures; no release tag at this stage.

## v0.7.0 final native acceptance (20:35–20:58, 2026-12-30)

The ordinary Windows Release candidate was compiled with default features, using an independent localhost TCP fixture and an isolated test profile. No internal Mock, physical probe, or network map provider was used. Lua Worker was built separately with its worker feature. The candidate executable SHA-256 was `E2FDFA7D8A1FAF6324871CC79592A1F0124E4FE539711B04BC61678C5052D11C`; this hash identifies the exercised binary, not subsequent documentation-only rebuilds or signed release assets.

- Heatmap whole-record filtering: six phases of 6 records each (seed, first sibling zero, second sibling zero, sparse, all missing, recovery). Control accepted all 36 records; filtered accepted 18. Final filtered cells 48/54 (6 missing), control 84/108 (24 missing). The forced all-missing family held its previously accepted state. Unrelated channel zero did not affect the family. Reopening and explicitly rebinding the layout preserved 36/18. The finalized raw Delimited CSV exactly matched all 36 expected records and all 120 fields, with missing values absent and zeros intact.
- Single-lamp/panel independence: both legacy layouts were exercised against GH3220 frames 5–10. Modified both single lamps to bit 1, non-inverted, while the saved panels independently retained A bit 0 non-inverted and B bit 3 inverted, including label/color. Frame 8 both single lamps off; frame 10 both on. Saved, reloaded, explicitly rebound and returned to panel mode; the original settings persisted. The GH CSV contains exactly the 6 expected frame IDs 5–10.
- Full visual gallery: imported a 22-card, four-section layout and explicitly rebound it to actual external JustFloat TCP 25 Hz, 32 channels. Observed live numeric, gauge, plot, trend, indicators, FFT (peak 1.5625 Hz), waterfall, statistics, histogram, radar, XY, bars, compass, Euler/gravity/six-axis orientation, offline GPS overview, XYZ trajectory, synchronized grid and read-only RX. Verified XYZ zoom and reset. Finalized three JustFloat CSV segments contained 9,236 receive-time groups, each with exactly 32 ordered finite channel values: 295,552 fields total. No assertion of physical measurements or transport throughput beyond this local fixture.
- Saved actual 1920×1080 gallery captures (overview, analysis, motion, data) and 1026×721 focused regression captures (heatmap recovery and lamp reload). Their source files remain in `target/dashboard-p1-check/release-2013`, with no raw fixture data committed. All three TCP connections and the isolated UI were closed and both fixture servers stopped.
- Optimized integrated tests passed 1,770 (protocol 135, service 420, UI 1,215; 23 ignored); 10 additional help tests passed after the first embedded help update. Release workflow and signed assets remain separate gates.

### Final expanded mixed-load smoke

`test-dashboard-soak.ps1 -Expanded -Smoke -Release` passed the real dual-source GPUI test `dual_expanded_soak` (1/1, 8.46 s). Each lane processed 800 frames / 25,600 fields with zero errors. End-to-view P95 was 24.991/24.751 ms, P99 28.661/28.661 ms; 492 draws and 313 coalescences per lane; FFT 26 updates per lane and both final sequences 800, drained in 98 ms. These are local software-harness latencies, not GPU FPS or a hardware claim. Evidence: `target/factory-checks/dashboard-release-expanded-smoke-20261230-205954-628`.

### Final embedded help and package preparation

Six real native screenshots are included in the updated bilingual dashboard guide and README gallery; the Wiki exporter produced 42 bilingual pages and 47 screenshots. The final normal Release with embedded help compiled successfully (SHA-256 `AAB1A0A2D0C3402D4B416AB92C785700ED0DB8D9AB1A3EE18B024EBAA7239CD4`, 99,242,496 bytes), the separate Lua Worker remains `04D16D00F1C03AB9146F958DE630897361029006AAB2001748AFD6C45EE7A7ED` (1,192,448 bytes). Final embedded help tests 10/10 passed; CI package formatting passed; packaging contract tests 19 run, 18 passed, 1 native-installer-only skip. The standard branch CI and official tag/package integrity checks remain separate release gates.
