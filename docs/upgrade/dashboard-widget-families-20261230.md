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
