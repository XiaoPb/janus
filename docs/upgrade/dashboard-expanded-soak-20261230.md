# Expanded dashboard mixed-load soak (2026-12-30)

This is an additional explicit GPUI offscreen harness, not the shipping application or physical hardware. It uses the real AppService and two independent TCP loopback peers, 100 Hz x 32 JustFloat fields per source. Nine cards per source (18 total): table, XY, FFT spectrum, 6-axis orientation, four-line trend, number rows, offline Natural Earth GPS tracks (synthetic coordinates), XYZ position trajectories (synthetic positions), and spectral waterfall. No image widget, external map requests, or device writes. The 1920x3000 logical viewport intentionally keeps all 18 card headers visible. The previous six-card-per-source workload and its latency gates are preserved.

Reproduce from the repository root on Windows:

    pwsh -NoProfile -File scripts/test-dashboard-soak.ps1 -Expanded -Smoke -Release
    pwsh -NoProfile -File scripts/test-dashboard-soak.ps1 -Expanded -Release

The smoke uses 8 seconds, the long run uses 1800 seconds. The script records the exact test name and rejects an unexpected test result rather than accepting a similarly named output. Both runs must check every field from both feeds, correct per-stream sequence/watermarks, no feed loss, zero parse errors, visible card headers, the expected FFT peaks, and normal worker completion of the final FFT. Per-source latency measures the planned send time to the first covering GPUI draw, not GPU FPS or a separate timing of each widget's backend. P95 <= 50 ms and P99 <= 100 ms remain unchanged.

Corrected smoke: dashboard-release-expanded-smoke-20261230-172747-946 (ignored target/factory-checks directory), exact dual_expanded_soak test 1 passed, 0 failed. Per source: 800 frames, 25,600 fields, zero errors, P95 22.830/22.696 ms, P99 26.590/26.274 ms, 492 draw calls, 309/309 coalesced frames. Spectrum workers each advanced 26 times and reached the final sequence 800, max lag 27 frames. The earlier accidentally selected legacy smoke is not evidence for this workload; its associated long test was stopped and is excluded.

The 30-minute expanded run remains in progress at the time of this smoke record. Its final status and evidence will be appended independently; do not infer long-run success from the short test.
