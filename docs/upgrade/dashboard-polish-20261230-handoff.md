# Dashboard polish follow-up (2026-12-30)
 
Scope: Kevin's feedback to center 3D readouts and remove avoidable vertical gaps, while preserving static number/legend coordinates. No release/push or physical-device tests.
 
## Source changes
 
- `0e29723` — deterministic per-section vertical skyline compaction, preserving horizontal position and card span. Desktop open compacts valid legacy layout in memory; merely viewing does not rewrite saved data. Edit commit/undo and redo use normalized geometry, and projection avoids leaving hidden or unused vertical rows. Pure vertical compaction does not disable edit gestures.
- `260d7d1` — fixed centered 3D orientation/6-axis readout block and equal-width slots; labels, values, raw-axis rows and status text are centered, independent of changing live values. Data, unit conversion, estimator, exact tooltip/copy unchanged.
- Prior `0e3f82f` — fixed number-row geometry and chart legend slots independent of live values; `5ed82e5` — headed CSV width handling.
 
## Evidence
 
At 10:47 the prior Release mixed dual 30-minute harness (before the two latest layout changes), `target/factory-checks/dashboard-release-mixed-30min-20261230-101658-201`, passed: per lane 180000 frames, 5760000 fields, 0 errors; P95 21.885/21.809 ms, P99 24.223/24.168 ms; 110463 draws, 69642/69641 coalesced, send P95 0.612 ms. FFT updates 6903 each, end seq 180000 both, max lag 27/28 frames. This is a GPUI Release harness, not a GPU FPS or physical-device result.
 
Latest four-file changes: all logs under `target/dashboard-p1-check/polish-1035-*.log`.
 
| Test | Passed | Failed | Explicit ignored |
| --- | ---: | ---: | ---: |
| Dashboard filtered | 110 | 0 | 5 |
| Plot board | 11 | 0 | 0 |
| UI contracts | 4 | 0 | 0 |
| Complete UI lib all features | 1149 | 0 | 25 |
| Complete services lib all features | 410 | 0 | 3 |
 
Totals for complete UI+services: 1559 passed, zero failed, 28 explicitly ignored. Rustfmt and git diff --check pass. The global token checker **fails** on 22 existing hits in seven files unchanged from 63a2ae2 and HEAD; no newly introduced hits, no lint waiver or release gate change. See `polish-1035-token.log` and `polish-1035-token-baseline.txt`.
 
CSV original 176-header/177-data trailing-empty sample passed exact X+175 values across memory/segment/index; 104 row cases × 3 routes passed, `target/csv-width-audit-9b52c694fcee4ee4834eaf80b43123df/result.txt`.
 
At 11:00 ordinary default-feature candidate + Lua worker successfully built. `target/dashboard-p1-check/release/janus-ui.exe` 95077376 bytes SHA256 `5CEEC843E8396FB34C3EB1C91F7E9643917A118DA2A58FE94C5502D794A27B51`; worker SHA256 `13F470AC9145464F478D23C22EC822F6FDFCEFC073EDF041722B6E190807DCBD`. The prior real screenshots from 09:33 are for a different build, not proof of the new changes.
 
## Outstanding real GUI verification
 
The new candidate is launched normally without Mock in a separate local test profile `target/dashboard-p1-check/polish-native-1105/profile`, PID 83376, external synthetic JustFloat simulator PID 27304, localhost port 7513, 25 Hz / 13 floating fields, source program `polish-native-1105/simulator.py`. Device/source must be explicitly connected/bound in real UI. The test board P1 多组件验收 is present. The source is synthetic and not a physical sensor; the current user Janus PID 39692 is untouched. Dot's native CUA initial binding returned Accessibility state unavailable for the new HWND 305468886; actual new screenshots are still required, do not mark visual acceptance complete. The original Codex conversation can use its supported native screenshot-only interface when quota returns. Simulator expires naturally in one hour unless restarted for acceptance. Verify screenshots show no artificial gap, fixed positions over changing values and centered 3D parameters across wide/narrow and light/dark independently; do not claim screenshot success from layout tests alone.
