# Expanded dashboard mixed-load soak (2026-12-30)

This is an additional explicit GPUI offscreen harness, not the shipping application or physical hardware. It uses the real AppService and two independent TCP loopback peers, 100 Hz x 32 JustFloat fields per source. Nine cards per source (18 total): table, XY, FFT spectrum, 6-axis orientation, four-line trend, number rows, offline Natural Earth GPS tracks (synthetic coordinates), XYZ position trajectories (synthetic positions), and spectral waterfall. No image widget, external map requests, or device writes. The 1920x3000 logical viewport intentionally keeps all 18 card headers visible. The previous six-card-per-source workload and its latency gates are preserved.

Reproduce from the repository root on Windows:

    pwsh -NoProfile -File scripts/test-dashboard-soak.ps1 -Expanded -Smoke -Release
    pwsh -NoProfile -File scripts/test-dashboard-soak.ps1 -Expanded -Release

The smoke uses 8 seconds, the long run uses 1800 seconds. The script records the exact test name and rejects an unexpected test result rather than accepting a similarly named output. Both runs must check every field from both feeds, correct per-stream sequence/watermarks, no feed loss, zero parse errors, visible card headers, the expected FFT peaks, and normal worker completion of the final FFT. Per-source latency measures the planned send time to the first covering GPUI draw, not GPU FPS or a separate timing of each widget's backend. P95 <= 50 ms and P99 <= 100 ms remain unchanged.

Corrected smoke: dashboard-release-expanded-smoke-20261230-172747-946 (ignored target/factory-checks directory), exact dual_expanded_soak test 1 passed, 0 failed. Per source: 800 frames, 25,600 fields, zero errors, P95 22.830/22.696 ms, P99 26.590/26.274 ms, 492 draw calls, 309/309 coalesced frames. Spectrum workers each advanced 26 times and reached the final sequence 800, max lag 27 frames. The earlier accidentally selected legacy smoke is not evidence for this workload; its associated long test was stopped and is excluded.

The 30-minute expanded run remains in progress at the time of this smoke record. Its final status and evidence will be appended independently; do not infer long-run success from the short test.

## Final 30-minute result

Corrected long run: dashboard-release-expanded-30min-20261230-172808-055, exact `dual_expanded_soak` test 1 passed, 0 failed, process exit 0; elapsed test 1800.55 s. The two feeds each delivered 180,000 frames and 5,760,000 fields (360,000 frames / 11,520,000 fields combined); every value/order checked, no errors or feed loss. The service history's 179,744 evictions per lane are expected bounded retention, not delivery loss.

| Metric | Lane A | Lane B |
|---|---:|---:|
| P50 (ms) | 16.113 | 16.024 |
| P95 (ms) | 24.316 | 24.231 |
| P99 (ms) | 29.012 | 28.967 |
| Maximum (ms) | 968.724 | 968.724 |
| Send P95 (ms) | 0.614 | 0.614 |
| Coalesced frames | 70,160 | 70,159 |
| FFT updates | 6,903 | 6,903 |
| FFT final sequence | 180,000 | 180,000 |
| FFT max lag (frames) | 27 | 27 |

110,316 covering GPUI draws; both latency percentile gates passed. The shared maximum latency of 968.724 ms is a tail outlier, not hidden by the passing percentile gates; this run alone does not establish its cause. FFT workers drained in 180 ms. The test asserts visible card headers, exact per-source values/order, and expected spectral peaks.

Resource sampling (1,766 samples over 1799.54 s, process only): working set 88.14 to 101.01 MiB (peak 101.69); private bytes 71.85 to 85.23 MiB (peak 86.54). Last five minutes working set 99.39–101.69 MiB / private bytes 83.88–86.05 MiB. CPU time 883.485 s, equivalent to 49.10% of one logical core over the sampling interval, not total-machine CPU utilization. No sustained unbounded growth observed during this run; longer soaks remain separate evidence.

Evidence: ignored `target/factory-checks/dashboard-release-expanded-30min-20261230-172808-055/{test.log,result.csv,spectra.csv,progress.csv,resources.csv,build.log}` and `target/dashboard-p1-check/expanded-soak-full-corrected-1728.log`. No native GPU FPS, physical-device, or cross-platform claim; no release or push.
