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

## 11:42–11:55 follow-up: window automation recovered and real GUI acceptance

The earlier GUI blocker above is superseded. Controlled comparison on the same Windows desktop using only the regular UI entry, unique app process and existing isolated test profiles:
- Official v0.6.10, fresh profile (privacy gate): native title Janus, window binding succeeds. Same official version with previously accepted profile: blank title and "Accessibility state unavailable".
- Current candidate before the fix, fresh profile (privacy gate): native title Janus, binding succeeds. Same current candidate with accepted profile: blank title and the same failure. Arke binding worked. No privacy setting was changed or bypassed to reproduce this.
- One source-line change in crates/janus-ui/src/lib.rs: ordinary main WindowOptions titlebar title Some("Janus".into()) instead of None, retaining appears_transparent and all custom caption controls. Local commit 472b57b. With the previously accepted **same** candidate profile, ordinary normal Release build succeeded and title Janus / PID 52696 / HWND 102700862 was returned. Binding, raising the target window, mouse actions and actual native screenshot all succeeded. This is direct before/after causal evidence on Windows; do not claim macOS/Linux GUI acceptance. Raising the bound app before capture is important when another app is foreground.

Candidate SHA256 F6FCB55679ECDE71776ACA1B8D927B871E37F4D4D607875AEB7A0143BD1D237B. Build log cua-isolation-1142/title-test-release.log. Post-title UI-contract 4/4 and Windows binary entry 2/2 passed; cargo fmt -p janus-ui -- --check and git diff --check passed. Global cargo fmt --all check failed on existing third_party formatting; no public dependency edits or gate waivers. Earlier full UI/service results refer to the prior build before the one-line title repair.

Latest exact-layout mixed Release smoke at target/factory-checks/dashboard-release-mixed-smoke-20261230-111931-454: both lanes 800 frames / 25600 fields, zero errors; P95 21.514/21.489ms, P99 23.728/23.728ms, 493 draws, 307/308 coalesced, 8.40s, 1/1 pass. Not 30min nor GPU FPS.

Real Windows visual review: ordinary Release (not internal Mock), actual TCP client connected to localhost:7513, explicit JustFloat protocol and source binding on the existing isolated P1 nine-card template. External Python fixture 25Hz / 13 fields, FFT peak 1.5625Hz with 7.5V amplitude verified on screen, live table/XY/heading/multi-value/3D/four-channel waveform visible. At 11:56 simulator log had 11,500 complete sent frames; this sender count is not a claim of zero decoder loss. Light/dark 1920x1080 and 1026x721 narrow window, values changed while number/unit/legend slots and 3D parameter groups stayed aligned; 3D row begins immediately under FFT/compass, narrow view reflows the cards, no overlapping readout text. Preserved distinct user-approved source and explicit missing heading for gravity-only pose. No physical hardware acceptance, no release/push.

Actual original window PNG files in target/dashboard-p1-check/cua-isolation-1142, shared with Kevin:
| File | Dimensions | SHA256 |
| --- | --- | --- |
| 01-light-live-top.png | 1920x1080 | 4A88FF6C8E08545289960F9E5A9A8620B6B5B7B0CEDAABAC129BFAA5BE4763C3 |
| 02-light-live-3d-wave.png | 1920x1080 | B028BDC016593FEC192C458BE38DDA2F3D10E50A881660F6F7316FEFBEF93940 |
| 03-dark-live-3d-wave.png | 1920x1080 | D69149108CFF1BD45AAF3DD46C806A51E778A1F99D05D1D545446733EC0EEEB7 |
| 04-dark-narrow-orientation.png | 1026x721 | ECB836302DEB05D1EF255899AB2EF31894E40384C7D601D64273699DFF8855AF |

These are the new actual screenshots, not the older 09:33 candidate. Native UI of this specific scope is verified; original 6.3 remains responsible for reviewing local commits and all remaining roadmap/acceptance scope after quota resumes. Do not confuse a successful nine-widget review with all phases of the full dashboard plan.
