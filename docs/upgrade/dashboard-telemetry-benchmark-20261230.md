# Telemetry parser L1 benchmark (2026-12-30)

Reproduce from the workspace root:

```powershell
cargo run --release --locked -p janus-protocols --example telemetry_bench -- 50000
```

The binary emits CSV. It calls the production SessionRegistry / StructuredDecoder directly and uses deterministic, valid binary telemetry generated independently of the decoder: JustFloat, COBS + MessagePack arrays, SLIP + big-endian unsigned 16-bit TLV. Each frame has 1/4/32 ordered numeric fields, including zero and escaped delimiter bytes. Input is pre-built (not included in timed section); read chunks span frames with 64/1024/8192 bytes. JustFloat is primed with its frame delimiter before measurement because its initial delimiter establishes synchronization. The untimed preflight checks exact field names/order and values with 7-byte fragments. Every measured sample is checked for correct numeric values/order, frame/field totals and checksum, and the decoder must report no errors or incomplete frame. Three repeats per cell.

Hardware: Windows local developer workstation, AMD Ryzen 9 9950X (16 cores/32 threads); single decoding thread. Not a dedicated isolated benchmark runner. 81 measurement rows, 4,050,000 decoded frames, zero failures; full local log in ignored target/dashboard-p1-check/invalid-visual-1548/native/telemetry-bench-final.log.

For 1024-byte chunks, median-throughput run per configuration:

| Format | Fields/frame | Frames/s | Fields/s | MiB/s | Chunk p95 (us) | Chunk p99 (us) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| JustFloat | 1 | 8,706,251 | 8,706,251 | 66.42 | 14.800 | 20.300 |
| JustFloat | 4 | 3,059,994 | 12,239,977 | 58.36 | 18.400 | 25.800 |
| JustFloat | 32 | 439,691 | 14,070,127 | 55.35 | 18.100 | 22.900 |
| COBS MessagePack | 1 | 10,435,363 | 10,435,363 | 49.74 | 20.100 | 27.800 |
| COBS MessagePack | 4 | 4,866,938 | 19,467,752 | 51.24 | 23.000 | 23.300 |
| COBS MessagePack | 32 | 716,367 | 22,923,753 | 49.75 | 28.500 | 29.100 |
| SLIP TLV | 1 | 10,040,362 | 10,040,362 | 47.95 | 20.500 | 22.800 |
| SLIP TLV | 4 | 4,172,404 | 16,689,615 | 67.77 | 14.700 | 20.000 |
| SLIP TLV | 32 | 579,531 | 18,544,984 | 71.43 | 13.800 | 18.600 |

This test isolates CPU framing + decoder + synchronous event verification. This is not an end-to-end transport benchmark, CSV logging throughput, GPU FPS, nor a guarantee on another host or arbitrary schema. Field values, wire formats, and chunk sizes differ from third-party benchmarks; do not claim direct performance superiority. Keep a separate L2 real TCP pipeline/CSV correctness test and L3 mixed-dashboard performance acceptance. CI can run a small correctness smoke using 1000 frames; establish a stable dedicated-runner baseline before introducing a hard performance gate. No new dependency or released code path.
