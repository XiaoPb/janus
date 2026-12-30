# Dashboard widget extension — 2026-12-30

This tranche extends the independent dashboard workspace. It is not a new device protocol, release, physical-hardware acceptance, or completion of the entire workspace roadmap. Components are independently implemented under `crates/janus-ui/src/pages/dashboard/widgets/` with the current GPUI/GPUI Kit tokens and exact source binding. The original Codex 6.3 task retains final review responsibility.

## New components

| Component | Data and configuration | Boundaries |
| --- | --- | --- |
| Bar chart | Up to 8 numeric fields from one record, signed zero baseline, same unit | No comparison across unrelated sources or incompatible units |
| Fixed gauge | Explicit minimum/maximum and optional low/high warning thresholds | Outside range is indicated, never falsely clamped to an in-range measurement |
| LED panel | Up to 16 fields, per-cell color, label, optional bit index and inversion | Missing value is unknown, not off; fixed row and vertically centered if space permits |
| Histogram | 4–64 bins and 16–256 recent exact records | No invented values; count valid and total records |
| Spectrum waterfall | Existing exact FFT worker, amplitude or PSD, bounded 64×65 bins and 16 s time horizon | Missing, invalid, gaps and unobserved time are distinct; explicit sample rate required |
| Radar | 3–8 same-record numeric fields, independent explicit min/max and units | Missing/out-of-range does not draw filled polygon; single-column fixed legend, side-by-side at sufficient card width, vertical stack at narrow width |
| Trend value | Latest value plus bounded 128-record sparkline | Missing and gaps break the curve; fixed name/number/unit layout |
| Read-only RX terminal | Actual received bytes, text/HEX, timestamp and follow; exact route | No TX, no device command, no disk capture, no template bytes; currently serial/TCP/RTT main and selected BLE RX only, no mixed UDP/MQTT/RTT auxiliary routes |

For terminal capture the service keeps at most 256×1 KiB chunks per concrete route and the process-wide memory budget is 8192 shared chunks; truncation and eviction are visible. The service multi-field exact-record projection supports at most 16 fields per row, up to 128 rows; this supports LED/radar/bar cardinalities without mixing records.

## Disconnect behavior

Real session termination freezes the last exact displayed feed and marks the cards disconnected; no zero-fill, automatic reassignment or simulated live activity. Unrelated sessions continue. A schema/route revision retirement remains a different condition, preventing old fields from being used in a different schema. A manually configured data-expiry policy remains explicit. The waterfall retains its previous completed history if the dashboard was hidden before disconnect rather than destroying it by requesting a newly delayed FFT. Explicit rebind/configuration changes invalidate the old cache. Terminal-only status reports raw RX availability rather than unrelated decoder failures; warnings remain for actual numeric/parser consumers.

## Reproduction and acceptance

- Windows normal optimized build `cargo build --release --locked -p janus-ui --bin janus-ui`, `JANUS_WITH_LUA=true`, hardware backend with external localhost software peers. Never use the mock fixture as desktop evidence.
- Fixture files (ignored test outputs): `target/dashboard-p1-check/widget-extension-1210/widget_simulator.py`, `widget-extension-live-rx.json`, `widget-ports.json`; JustFloat at TCP 41391, 25 Hz × 15 fields, peaks 1.5625/4.6875 Hz; separate PlainText TCP RX at 41392, 1 Hz. Explicit bind logical slots; template stores no session IDs, runtime measurements or credentials.
- Earlier integrated regression: 414 services and 1172 UI tests passed, 0 failed, 28 ignored; targeted post-cardinality/capability/legacy-layout changes: 7 service +134 UI dashboard tests passed; actual release SHA256 2D9BB037579C0191C2A3BB99ED7D66F5B0118769B5F2EB5AC56F0EF2D6442761. Tests initially failed only because runner TEMP was denied; explicit disposable E: test TEMP/TMP restored ordinary storage tests without changing production security.
- Native UI visual review found two genuine polish issues: radar channels were arranged in multiple columns, and terminal header inherited numeric decoder warnings. It also exposed waterfall history eviction when navigating away prior to disconnect; source fixes and dedicated regressions added. LED vertical alignment refined. Do not cite the initial screenshots as proof of the final revised radar/LED/waterfall.
- Final dashboard commit: `ef97976`. Full corrected regressions: **414 services + 1177 UI = 1591 passed, 0 failed, 28 ignored** (`regression-final2.log`); independent single-column, terminal status and full 64-column waterfall disconnect regressions all pass. Final normal Release optimized executable SHA-256 `5FCE0847F56EAA64D7A6E64009F739BECB4C7118888AF3B8E516910251620094`. `cargo fmt` on changed UI/service packages and `git diff --check` pass. The token checker retains exactly 22 legacy hits (none in new components), unchanged threshold.
- Native normal Release: linked both actual localhost TCP peers, verified all eight cards live, imported/saved layout, then changed theme/actual card width. LED centered; wide radar one column; at 1026×721 with card narrowed using actual resize handle, graph above fixed legend; no misleading terminal decoder error. Switched to Home >16s while simulator sent records, closed both test TCP peers, returned: footer `已断开 · 2`, histogram/radar/log retain last captured values and waterfall `频谱快照 #4499 · 已断开 · 保留` with full populated historical strip; repeat screenshot confirmed values unchanged. No device hardware connected.

Final PNGs (native screen captures, not renders):

| File under fixture directory | SHA-256 |
| --- | --- |
| `03-final-light-overview.png` | `F4610BEBB022323E9E0F98DA25402A4E63D15F58B611AF64286C994F102328F2` |
| `04-final-light-analysis.png` | `6B5064E5BFA80841D9EBE615BE30E575EEB6033AB129F5D923BFC249237210DF` |
| `05-final-dark-narrow-radar.png` | `2CE717DEDE5416A19C7813BBF6D752088A784F4FA4C6A0CF18FD4126FFF12892` |
| `06-final-dark-disconnected.png` | `082B6D3ECDD7099F03F645384EC55ADD65C699DD9AF53704D94B1B45A94C4259` |

All four delivered in the user's chat.

## Remaining / not claimed

The second roadmap batch (GPS/map, trajectory, image, custom canvas), broader parser / transform coverage, and final mixed workload/physical-platform release acceptance remain separate. No arbitrary script execution, external service or hardware connection is granted by introducing display widgets. No GitHub push or release was requested. Do not overwrite unrelated documentation or provisional artifacts of the original Codex task.
