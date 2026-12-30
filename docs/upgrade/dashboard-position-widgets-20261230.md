# Dashboard position widgets: implementation and acceptance (2026-12-30)

Implementation: `3e1c256` (11 files). The independent dashboard adds two new position widgets as separate renderer files, preserving the existing 24-column layout, source binding, portable template, theme and disconnect contracts. The legacy one-field protocol board rejects these new kinds.

| Widget | Exact configuration | Behavior / boundaries |
| --- | --- | --- |
| Offline GPS track (`gps_track`) | Latitude, longitude in that order, from same source/group and record; explicit degree units | Up to 128 exact records, geographic range and finite-value validation, explicit missing/gap line breaks, monotonic sequence/time, shortest antimeridian longitude unwrap, current coordinate marker and readout, north-up local aspect-preserving grid. It is a local approximation, not geodesic distance, navigation accuracy or an online basemap. Across disconnected segments the branch of longitude unwrap is not uniquely known; no segment is joined across a gap. |
| XYZ trajectory (`trajectory3d`) | Three explicit numeric position fields X/Y/Z, from same source/group and record; identical unit or all blank | Up to 128 exact records, fixed orthographic isometric projection, shared scale without per-axis stretching, centered fixed parameter readouts, marker for latest complete XYZ, gaps break the trajectory. No acceleration integration, no arbitrary 3D model or interactive camera. |

Global ingress sequence numbers may skip interleaved unrelated groups without loss; continuity follows the actual exact-group gap indicator, missing fields, monotonic sequence and timestamp. No device commands, online requests, or new dependencies.

## Final scope

At 13:06 Beijing the user explicitly deferred image integration. No image Kind, decoder, worker/cache, settings or live image capability is present in the current branch. The discarded prototype is retained only in ignored `target/dashboard-p1-check/position-widgets-1256/deferred-image-prototype/image-only-deferred.patch`, checked with `git apply --check` against the position-only source; it must not be applied without later explicit authorization and review. No native image acceptance was attempted. Earlier prototype build/test logs are not evidence of the final position-only candidate.

## Corrected final verification

- `cargo test --locked -p janus-services -p janus-ui --all-features --lib`: **414 services + 1188 UI = 1602 passed, 0 failed, 28 ignored**, including ordered portable layout, legacy rejection, exact-source snapshots, GPS antimeridian/invalid/missing/history, XYZ extreme finite/constant/subnormal projections and interleaved source sequences.
- `cargo build --release --locked -p janus-ui --bin janus-ui`, `JANUS_WITH_LUA=true`: optimized production build SHA-256 5AA66CCF227181194617D92A220CEB3F55A6DB440942173A33D72AFBC9B5B5FF. No Mock launch. Logs: `final-position-regression.log` and `final-position-release.log`.
- `cargo fmt -p janus-ui -- --check`, `git diff --check`: pass. Token checker retains 22 pre-existing hits outside touched files (no threshold change). Independent diff review found no blocker; scope limitation on GPS wrap branch across disconnected segments is documented above.
- Real normal Windows desktop: isolated test profile, external TCP `127.0.0.1:41395`, JustFloat 20 Hz x5 fields, no physical hardware; 36,000 possible encoded fixture frames self-tested, 4,094 frames actually sent during connected GUI session. Explicit source selection and template import/save through the normal UI, no fixture-driver or internal Mock. No user location data.
- At 1920×1080 light/dark, GPS crosses ±180° without a globe-spanning stroke, full 128-point/1-segment loop/current marker; XYZ shows helix, current markers and updates with 128/128 complete records. 1026×721 narrow view displays both cards and readable coordinates. Following explicit disconnection and returning to dashboard, both headers and footer show disconnected; snapshots remain stable across repeated renders and resizing. Verified last displayed lat 0.001494°, lon -179.999557°, XYZ 3.64471/19.6651/1022.75 m. Test TCP listener stopped after acceptance.

Original native screenshots in the test directory:

| Screenshot | SHA-256 |
| --- | --- |
| `01-position-light-live.png` | `31A74F44F1F2C0FD6B5B31EF83076B123D62FB76B766C7AB923120ADCF073456` |
| `02-position-dark-live.png` | `90823BF010A2511089FF4FEB13D99BD89F8C7E241C6099B6CD7734D1997D7556` |
| `03-position-dark-narrow-disconnected.png` | `8A20F01A21C6FCBCE8F545152F3ED9A92848E8134E8F6BC7B4E3708E4A927287` |

All three delivered to the user. Work is local only, awaiting the original 6.3 coordinator review. Remaining roadmap parser/transforms, additional GPS protocol decoders, optional map/advanced 3D, and final mixed/cross-platform acceptance are separate; image remains deferred by request.
## 14:13 follow-up: real offline map and interactive XYZ (supersedes fixed-view limitations above)

User selected a true offline basemap and interactive orbit/zoom. Code commits: 8b9878b (map) and 98018ec (XYZ). The existing exact-source row, 128-record bound, gap handling, latest marker and disconnect snapshot semantics are unchanged.

- GPS: embedded Natural Earth 4.1.0 physical land/coast polygons, 1:50m regional and 1:110m overview; both payloads total 526,436 bytes. Source URLs, official public-domain terms, source and packed hashes and reproducible packer are in gps_map_data/README.md. No political boundaries, street-level detail, map tile/server requests, geocoder, user-location transmission or extra runtime dependency. Canvas land/water/coast, route halo, markers and grid share projection; global canonical viewport is letterboxed 2:1, regional map fits local latitude-adjusted longitude aspect. Small local views may include a wider regional context. Explicitly not a navigation-quality map.
- XYZ: actual X/Y/Z numeric fields only, shared orthographic scale, independently colored axes, accent trajectory; left drag orbits, wheel zoom 0.5–4x, Shift-wheel retains outer board scrolling, Reset View restores 1.0x/default inclination. Runtime camera per stable widget only; no position inference, device write or serialized camera/session/measurement. Gesture owner guards board/card/revision/route and browsing mode; shell presses, release, outside movement, Escape, wheel and relayout cancel stale drag. Do not capture other controls. First GUI run exposed a possible stale drag / pointer mapping issue while desktop resolution changed; final candidate hardened pointer boundaries and passed actual repeat of rotate→wheel→outside theme click→focus return→reset without camera drift.
- Independent review: no blockers in clipping/bounds/data provenance, privacy, interaction or shell ownership; viewport geometry culling may be optimized with bounded cache/edge index if multiple map widgets at high redraw rates cause pressure. No multi-map sustained GPU FPS claim. Standalone optimized geometry-only 500-iteration per-iteration average SF 0.108 ms, Beijing 0.077 ms, world 0.170 ms (not render time or end-to-end).
- Final regression: 414 services + 1196 UI = **1610 passed, 0 failed, 28 ignored**. Additional canonical 2:1/world equal-degree and drag missed-release/relayout regression included. Cargo fmt -p janus-ui and diff check pass. Normal optimized Release with JANUS_WITH_LUA=true SHA256 AD1379232ADFC48F1CBDAE3DD4D50383964B3989E0B945BA07B1F255456354C1. Final logs under target/dashboard-p1-check/position-visual-1413/ (final-regression.log, final-release.log).
- Real Windows native non-Mock: distinct isolated test profile, generated external TCP fixture 127.0.0.1:41395, 20 Hz x5 JustFloat, synthetic SF Bay coordinates and helix, 36,000 frame encoding self-test. First candidate sent 9,364 frames. Final candidate 6,530 frames actually sent; saved board reopened through actual UI, explicit source rebind, resized via native UI and saved. Empty world map 2:1 overview verified visually; regional data drew coast/land/water, 128 points. Paused exact sample latitude 37.644436°, longitude -122.597992°, X -5.17638, Y -19.3185, Z 572.5; drag rotated projection; wheel zoom 1.2x; theme click and focus return stable; reset returned 1.0x and same actual numeric sample. Resume updated data, explicit disconnect retained last displayed latitude 37.685051°, longitude -122.638741°, XYZ -9.54317/-17.5763/1631.75 with 128 points; both cards marked disconnected. Listener stopped.
- Final screenshot originals saved in target/dashboard-p1-check/position-visual-1413/, 3840x2160, identical frozen sample (both captured via native Alt+Print and saved unchanged):

| Screenshot | SHA256 |
| --- | --- |
| 02-final-map-xyz-dark-orbit-zoom.png | 6C9366132234C7E934813A621451B9549720C85088515A5AE0964E3E1FE033A6 |
| 03-final-map-xyz-light-reset.png | B7A56AFF7CBAF6209FB38D920261EF56CD9F2C917E9102DC37B5110D5CD32627 |

No generic image widget, no network tiles, no physical hardware, no push or release. The original coordinator should review these changes alongside the earlier dashboard milestones and include any map-related resource/performance validation in the remaining overall mixed load and cross-platform acceptance.