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