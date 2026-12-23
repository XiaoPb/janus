# Cooperative UI event scheduling / UI 事件协作调度 (v0.5.2)

## Contract / 设计边界

- The complete AppEvent FIFO remains the authority for MCP ingress/ACK, serial/RTT/VT100 stream state, network transitions and UI history. JCAP, protocol parsing, protocol CSV and service automation retain their upstream AppService dispatch. No lossy subscription is substituted for reliable data.
- Three UI callback entrances share a 512-event / 2 ms cooperative budget (first event always proceeds; an individual handler or L0 dispatch may overrun it). A one-slot wake carries no data. When a slice reaches its boundary, independently schedule another slice, even after the L0 wake queue is empty.
- Normal L0 dispatch remains the existing 32 raw events per device. While a GUI FIFO residual is known, full dispatch is deferred, then explicitly rearmed after the FIFO clears; after every eight busy GUI slices a sparse allowance processes exactly one raw event from the next ready ordinary session in exact-epoch round-robin order (pending timer sessions use their separate waterline). This is flow control, not an absolute byte/RSS ceiling and not a promise that a saturated physical UART never overruns.
- The ACK exception reads only the current exact pending timer session's already-queued L0 watermark (bounded channel capacity plus 32 startup records, normally 160 max per device). It consumes preceding events in original session order; only real L0 readiness or the timer callback requests it, never pure UI continuation. The usual producer, recorder, protocol, automation and bus handlers still receive every accepted event. A timer ACK not yet admitted to L0 remains subject to the original timeout. Other sessions remain eligible for the ordinary continuation.
- Every timer callback still checks resident trust expiry, current local draft/route guard, ownership and service automation state before submission. Source-order ACK time, not UI drain time, determines timeout.
- Sample display projection and owner notification follow a fixed 16 ms cadence; the last sample has its own deadline wake. Controls and lifecycle transitions are handled in FIFO and refresh immediately; a pending sample deadline is not erased. The existing per-device history cap, explicit truncation count, pause and frozen detached-window behavior stay unchanged.

可靠 FIFO 保留原样，录制、协议解析、自动化、MCP 原始收发与确认事件不走丢弃队列。界面每个协作工作片最多 512 条或约 2 ms，至少处理一条；单个处理器或 L0 派发可能超出该软预算。一个容量为 1 的续跑通知不承载数据，不需要新的底层事件也可继续消费。已知界面积压时暂停普通 L0 整批派发，每连续八个忙片按准确会话代际轮转取下一个有事件的非待确认会话一条原始事件，恢复后明确续跑。定时器待写入确认的例外仅处理当前准确会话在有界 L0 队列里的既有水位（通常 128+32 上限），保留同会话原顺序，不跳过数据，不修改授权范围；尚未进入 L0 的确认仍按正常超时处理。其他设备由原公平派发继续处理。样本只合并视觉刷新，16 ms 内不反复通知全部窗口，最后一批有独立定时唤醒，控制状态仍即时更新。既有历史容量与明确截断计数不变。以上不是绝对 RSS 上限、也不保证硬件饱和时永不溢出。

## Windows local baseline / 本机基线

- Four real TCP loopbacks, 8 MiB burst total: 2,060 transport packets, 135,222 AppEvents, 92.59 MiB/s; receive dispatch p95 23.927 ms, p99 26.846 ms. Per-route sequence and every byte verified.
- Fixed numbered 20-second four-TCP fixture: 13,107,200 bytes, 211,236 AppEvents, 3,202 transport packets, exact per-route SHA-256 and sequence. Sampled process (not entire application) single-core CPU 5.32%; 5–19 s RSS plateau 10,674,176–10,891,264 bytes, private 3,657,728–3,940,352 bytes. Synthetic 16 ms/512-event subscriber peak 1,072 pending, p95 37.395 ms, p99 49.468 ms; reliable subscriber p95 1.340 ms, p99 1.403 ms. Synthetic observer is not a GPUI window or source queue depth.
- Real virtual COM9/COM10 loopback standalone: 100 ms 130/130, peer p95 100.845 ms, p99 101.120 ms; 10 ms 510/510, peer p95 11.010 ms, p99 11.054 ms; no inferred missed slots. Both ports released. This is a virtual pair, not electrical hardware.
- Four real TCP concurrent bursts plus 10 ms timer with exact 250/250 ACK and peer records, 1,966,080 source bytes, one 491,520-byte JCAP recording with 120 records and CRC/source sequence/SHA verified; peer p95 11.357 ms, p99 11.793 ms. User-space TCP peer timestamp includes socket buffering.

以上为 Windows 隔离 Release 服务实测。20 秒固定数据的合成显示观察者只用于比较队列压力，不是应用绘图或 L0 深度；CPU 为单核等效、内存为该测试进程。虚拟串口与真实 TCP 回环均明确区分物理硬件。录制和 10 ms 定时发送并行实测验证真实数据，并非用图形帧率确认数据完整性。

## GPUI component comparison / GPUI 组件对比

Real production plot components in three offscreen GPUI window trees (fixed 90 × 512 injected text events and viewport resize plus explicit draws). Not native desktop dragging, GPU submission/presentation or display FPS. Before and after all 46,080 records were consumed, 2,000 retained and 44,080 explicitly trimmed by existing history policy.

| Metric | Before | Budget only | Budget + 16 ms cadence |
|---|---:|---:|---:|
| UI callback drain p95 | 6.483 ms | 6.663 ms | 0.063 ms |
| UI callback drain p99 | 7.136 ms | 7.343 ms | 0.085 ms |
| Three forced resize/draw iteration p95 | 19.542 ms | 20.026 ms | 20.192 ms |
| Three forced resize/draw iteration p99 | 21.802 ms | 21.363 ms | 22.241 ms |

The large drop in immediate callbacks is primarily due to deferring/coalescing visual notification, not a proportional reduction of total CPU rendering or a frame-rate increase. Forced drawing all three trees every iteration is intentionally the same workload, and its time did not improve. Individual handler costs and actual native drag/frame-time are still relevant for future profiling.

离屏 GPUI 生产组件的直接调用耗时下降主要来自通知延后与合并；相同的三窗强制调整尺寸与绘制整体耗时没有改善，不能宣称 GPU 帧率提高。真实桌面拖拽/呈现和长期全应用 RSS 另需专项验收。我们不会用减少 UI 帧或历史截断代替实际数据完整性验证。

## Reproduction and regression / 复现与回归

- `janus-services` opt-in tests: `stability_perf`, `throughput_v052`, `throughput_reliable_v052`, `uart_service_pair uart_timer_virtual_benchmark` (last requires explicitly authorized exclusive COM9:COM10).
- `janus-ui` all features: `throughput_fixture::` includes FIFO continuation, final quiet sample deadline, and actual local TCP ACK queued before a simulated timeout; `mcp_resident::fifo_fixture` exercises exact scoped synthetic ingress/ACK, stale epoch exclusion, closing one owner and preserving another.
- `ui_three_windows_resize_and_drain_baseline` ignored CPU benchmark, explicitly opt in with `--ignored --nocapture`. Its forced draw statistics are not native display timing.
- Original unbounded drain reproduced: one callback processed all 1,536 records instead of yielding. Timer-backlog edge reproduced: peer received actual data and L0 readiness occurred before simulated pending deadline, but completely skipping L0 caused `write timeout` with submitted=1/written=0. The fixed behavior processes only the pending timer session waterline and preserves preceding same-session RX and unrelated normal FIFO.

首次红测实际发现单片一次消耗 1,536 条；第二个红测真实 TCP 已收数据、L0 已通知，在待确认截止时间模拟推进后却错误超时。修复后的回归验证这些边界，而不是单纯调整计时阈值。

The starvation boundary was also reproduced with two actual TCP peers and a continuously nonempty GUI FIFO: the first ordinary turn did not occur. The sparse round-robin fix is constrained to one raw event per eight completed busy slices; the exact-epoch cursor follows current live handles, skips pending timer sessions, and wraps after disconnect/reconnect. There is no hard maximum on total latency or RSS during sustained input above consumption capacity.

### Sparse scheduling pressure / 稀疏调度压力验证

Real loopback service fixture under an always-deferred synthetic GUI workload: four ordinary routes plus concurrent numbered RX on the timer route, 2,457,600 total RX bytes, exact hash/order, 491,520 JCAP bytes/120 records, 250/250 TX ACK and peer reads; 10 ms peer p95 11.399 ms, p99 11.570 ms. Each ordinary route progressed by timer halfway (131,072–135,168 bytes) and completion (270,336 bytes), and eventually all bytes arrived. 4,345 service slices; sparse turns per ordinary route 124, timer route 48 when not pending. This is the service scheduler under synthetic deferral, not desktop latency or a hard overload bound. In the normal variant again: 250/250, p95 11.551 ms, p99 11.710 ms.

## Final v0.5.2 local verification

All 61 Windows Release test targets: 1,671 passed, 0 failed, 61 ignored. The following opt-in cases were then executed sequentially on the exact final Release test binaries (all six passed):

| Case | Result | Timing |
|---|---|---|
| 4 TCP burst | 8,388,608 B, 2,061 packets, 135,224 events, exact bytes | 91.17 MiB/s, dispatch p95 23.268 ms, p99 26.715 ms |
| 4 TCP, 20 s | 13,107,200 B, 3,200 packets, 211,232 events, all exact | Reliable p95 1.326 ms, p99 1.438 ms; synthetic display p95 38.190 ms, p99 49.085 ms |
| Normal TCP + timer + JCAP | 1,966,080 B, JCAP 491,520 B / 120 records, 250/250 ACK and peer reads | peer p95 11.491 ms, p99 11.754 ms |
| Deferred sparse scheduler | 2,457,600 B, JCAP 491,520 B / 120 records, 250/250 ACK and peer reads; ordinary progress at midpoint 131,072–135,168 B | peer p95 11.082 ms, p99 11.586 ms |
| COM9:COM10 virtual loopback | 100 ms 130/130; 10 ms 510/510, zero inferred skipped slots; both sessions closed | peer p95/p99 100.897/100.980 ms, 10.917/11.078 ms |
| GPUI 3 offscreen windows | 46,080 consumed; 2,000 retained; 44,080 explicitly trimmed | drain p95/p99 0.075/0.107 ms; forced resize + 3 draws p95/p99 20.770/21.479 ms |

20 s service fixture: sampled CPU 0.125 s (0.63% single-core), RSS plateau 10,752,000–11,026,432 B, private plateau 3,719,168–4,046,848 B. Synthetic observer peak pending 1,072. CPU varies between repeated runs, and this is not an application-wide performance comparison. Native GPU/compositor frame presentation, full application RSS during interaction, physical hardware saturation, and real Linux/macOS desktop measurements remain unverified locally. Both Linux and macOS locked dependency resolution succeeded; native build/test is the normal CI responsibility. Documentation export: 40 bilingual pages and 33 existing screenshots; packaging/release tests 39 passed, 2 platform skips; license generator tests 5 passed.

最终 Windows Release 完整回归 1,671 通过、0 失败、61 跳过（61 个测试目标），随后在同一版编译结果上显式执行上述 6 项压力/时序测试全部通过。其中 COM9/10 是虚拟串口，三窗口是实际组件的离屏测试；原始传输、录制和时序均明确校验，不代表原生桌面 GPU 帧率、全应用内存、真实硬件超载或 Linux/macOS 实机性能。
