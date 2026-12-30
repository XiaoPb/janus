# Dashboard component families (2026-12-30)

The independent dashboard exposes 18 component families instead of 23 renderer kinds. The four groups below share a component picker entry and a separate Display mode selector when multiple modes are compatible with the selected fields:

| Family | Existing renderer modes |
|---|---|
| Numeric card | Large number (Latest), numeric rows (NumberRows, 1–4), mini trend (Sparkline, one field) |
| Gauge | Observed/auto range (Gauge), fixed range and warning thresholds (FixedGauge) |
| Status panel | Bit grid (Bits), single lamp (Bits + indicator), multi-lamp (LedPanel, 1–16) |
| Spectral analysis | Live spectrum (Spectrum), history waterfall (Waterfall) |

Other families remain independent: trend, data grid, statistics, heatmap, XY scatter, compass, 3D orientation, six-axis motion, bar, histogram, radar, offline GPS, 3D trajectory, read-only terminal. Terminal remains a source-specific add action, not an arbitrary numeric-field mode. Reference and engineering task snapshots remain separate.

## Compatibility and transitions

- The existing V2 template renderer kind remains authoritative on disk; no destructive migration or new duplicate renderer is necessary. Old saved cards immediately appear in their new family and exact display mode. Merely opening a board does not rewrite its configuration.
- The selector deduplicates eligible families; mode choices obey existing field/source requirements. Multi-field numeric rows cannot be switched to a one-field mini trend by dropping fields; same record/source constraints remain. Adding a second field to a large number or mini trend automatically promotes the existing card to numeric rows. Adding a compatible field to a bit grid or single lamp promotes it to LED panel. The original field, card ID, unit and title are retained.
- Mode changes preserve existing geometry whenever the new mode fits; grow only when needed to meet its minimum height, and arrange through the existing grid and undo/redo transaction.
- Compatible numeric row labels/rules, fixed gauge limits, LED entry options, and FFT rate/window/size/density settings persist across switches within their family. A single-field numeric row rule remains active in a scalar mode and is explicitly editable. A single-lamp bit and inversion are retained as the first panel setting rather than lost when choosing grid or multi-lamp modes. Unrelated family settings are cleared under the existing cross-family reset behavior.
- Dormant settings use existing V2 properties, validated only within their owning family. A newer edited layout containing dormant settings is intended for the current or later app; a previous build with stricter mode-only validation may reject it. Old boards remain accepted unchanged. No credentials or runtime data are persisted, no protocol or transport ownership changes, and no device write is added.

## Verification

Test all family mappings, compatible/incompatible mode choices, automatic append promotion, duplicate and cross-source rejection, round-trip of existing template and retained settings, field identity, row filter semantics and actual UI picker behavior. Preserve all prior dashboard regression coverage. Record actual Release build/test and native screenshot evidence separately.

Initial optimized Release dashboard regression: 170 passed, 0 failed, 6 ignored. Review then found that the previous filter cache used renderer Kind as part of projection identity; same-family switches could unnecessarily discard the pinned accepted value when every recent record was filtered. The cache now uses family identity while still matching exact binding/origin, group, selected fields, section mask, rule sets and data watermark; different fields or sources still cannot inherit a projection.

Final optimized UI library (all features): 1,215 passed, 0 failed, 26 ignored; actual loopback TCP new family transition test sent 402 records, retained valid sample #1 over 400 rejected x values without feed loss, switched to mini trend, added y through the actual workspace Add Field path, checked both independent rows, duplicate rejection, minimum geometry, undo/redo, and cleared Held at fresh equal value #402. This extends the original filter regression rather than changing raw RX or CSV data. Evidence: target/dashboard-p1-check/families-1851/{dashboard-release-tests.log,ui-full-release-tests.log}. Native graphical screenshot and normal Release build recorded separately.

Normal Release build passed (target/release/janus-ui.exe, SHA256 06542452D2FDF8BBC59F37EC5B328FD0D53F68C15DEEF0DE4E41000D2FE52C11, 96,539,648 bytes; 4m12s). The previous candidate was not overwritten while Windows run confirmation was pending. Native screenshot remains pending. This is the intermediate 18-family version before the user's additional orientation consolidation request.

## Additional consolidation: orientation instrument (19:11 user approval)

Orientation3 and Motion6 are one **Orientation** family, reducing the total to 17. Its display/input modes are Euler angles (three explicit angular fields), gravity tilt (three explicit acceleration fields), and six-axis fusion (AX/AY/AZ/GX/GY/GZ with sample rate). Old V2 cards without the optional orientation3_mode field keep their unit-driven behavior and serialize unchanged. An explicit new choice remembers its mode without changing any unit, field, sample, or raw data. Mismatched units display a configuration message and no fabricated orientation; gravity tilt does not measure yaw and six-axis yaw remains relative. The six-axis sampling rate stays in the family when switching back to an eligible three-axis mode. A full six-axis selection cannot be silently truncated; users explicitly remove the extra fields before selecting a three-axis mode.

Final 17-family list: Numeric card, Gauge, Status panel, Spectral analysis, Orientation, Trend, Data grid, Statistics, Heatmap, XY scatter, Compass, Bar, Histogram, Radar, Offline GPS, 3D trajectory, Read-only terminal. The two special read-only snapshots remain separate. Existing GPS/XYZ coordinates and line/XY data semantics are deliberately unchanged.

Final optimized Release UI all-features regression after posture family consolidation: 1,217 passed, 0 failed, 26 ignored; 31.64s test execution. Explicit orientation mode selection/old-unit inference, preservation of motion rate and source units, six-field refusal to truncate, layout/serde compatibility, physical-unit incompatibility, 17 families and previous real TCP promotion/held/undo tests all passed. Evidence orientation-family-full-release-tests.log. Native desktop screenshot still pending Windows run confirmation.

Final 17-family normal Release build succeeded (3m41s, target/release/janus-ui.exe, SHA256 3715C4EC405B8AADAA1888E0E797D18C7B0C913D1D45FB298580B93D047E65FB, 96,949,760 bytes; Lua worker retained in same output directory). The actual desktop remains blocked by the earlier pending Windows run confirmation; not claimed as accepted.

Final expanded 18-card dual TCP 8-second optimized GPUI smoke passed, exact dual_expanded_soak, 800 frames/25,600 fields per lane, zero errors, P95 22.792/22.703 ms, P99 26.164/26.078 ms, 493 draws. Evidence target/factory-checks/dashboard-release-expanded-smoke-20261230-192408-875. Not GPU FPS or actual native desktop acceptance.

## Binding and properties panels (19:25 user request)

Reviewed the prior native source sidebar screenshot and actual sidebar code. Two controls with almost identical source/bind labels, metadata between actions, and a long right panel mixing board, section and selected-card configuration made finding common settings hard. The left panel now groups Connection binding, Data fields, and Other widgets. Source slot and live connection remain distinctly identified, existing connection identity/rebind checks unchanged; Add widget / Add compatible field can sit on one row and wrap on narrow widths. Special snapshots and read-only terminal remain accessible after field selection. Source name and expiry controls use consistent form sizing.

The right panel has two fixed top tabs (Component and Layout), with separate scroll content. Selection of a card activates its Component properties without opening a collapsed sidebar; explicit Layout selection retains card selection while allowing board/section edits. Creating a section filter opens Layout. The component tab groups general settings, layout, display, fields and traces. Width/height and X/Y use an equal two-column grid and shared form spacing. Unit fields use a fixed label slot; field names/choices retain original bindings, validations and IDs. Tab state is transient UI only, not template data; default collapsed behavior remains. Native screenshot review is separate from code and offscreen tests.

Initial full optimized UI regression after panel rearrangement: 1,218 passed, 0 failed, 26 ignored. Fixed-top tabs then added on review; final result recorded separately.

Final Release library regression, including fixed top tabs and selection/scroll layout: 1,218 passed, 0 failed, 26 ignored (31.51s). Evidence target/dashboard-p1-check/panels-1925/ui-full-release-tests-final.log.

Normal default-feature Release compiled in 3m38s, 96,542,208 bytes, SHA256 A988525293634288595CC544BC87A37250852F77441AAC8F55766D4E435EFEA0. Lua worker retained. Build log target/dashboard-p1-check/panels-1925/normal-release-build.log. Native screenshot awaits Windows run confirmation; no mock screenshot substituted.
