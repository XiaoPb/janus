# Indexed CSV plotting / 大 CSV 索引绘图（v0.5.1 implementation）

## Scope / 目标

Large local files must open as one source without duplicating or rewriting the original CSV. Keep the existing in-memory path for small input (8 MiB, 100,000 rows, 2,000,000 cells) and live device plots; retain the explicitly selected v0.4.3 segment compatibility mode for existing recordings. Use a separate asynchronous indexed source when those import budgets are exceeded. A failed or cancelled import retains the previous valid chart. All file open, scan, range, exact-row and export operations execute on workers, never within GPUI rendering or pointer callbacks. No remote files, no new permissions or device traffic.

大 CSV 以一个数据源打开，不复制或重写原文件；小文件仍沿用 8 MiB、10 万行、200 万单元的内存路径，实时绘图不改变；历史录制的 64 MiB 分段读取作为兼容选项保留。超出小文件预算时使用独立后台索引。失败或取消不得替换旧有效图。文件扫描、范围查询、原始行读取和导出必须由后台工作执行，界面仅绘制结果快照。文件需为明确选择的本地文件，不新增联网、硬件或 MCP/Lua 权限。

## Data contract / 数据契约

- Enforced hard ceilings: 1 GiB source bytes, 10 million logical data rows, 512 columns, 100 million input cells, 8 MiB single logical record, sparse index ≤32 MiB and 16 MiB raw-block cache per source. Exceeding an actual enforced bound produces an explicit error; no silent truncation or renewed whole-file allocation. 
- UTF-8/BOM, CRLF/LF, physical skip, logical quoted records with escaped quotes and embedded newlines; blank cells remain missing and N/A remains opt-in. Header column names and selected index identity follow the existing strict grammar. Header/schema issues and invalid numeric values report the original record and physical location.
- Explicit numeric X uses the existing exact six-decimal fixed-point representation; timestamp X uses exact nine-decimal nanosecond ticks. The selected raw X field spelling is retained (including whitespace/scientific notation), separate from plotting ticks. X must be nondecreasing: duplicate values remain in original row order; exact hover selects the first equal row, nearest tie selects the predecessor. A decrease is rejected rather than reordered. Index/regular frequency uses the original zero-based row position across every chunk, not a per-chunk restart.
- The block index stores logical row ordinal, byte span, first/last X, original physical line and source identity/hash for loaded blocks. Retain the read-only file rather than silently replacing it by path. A changed/replaced file is rejected; rebuild requires deliberate re-selection. Same-user intentional mutation preserving observable metadata in a summary-only cache cannot be guaranteed detected without re-reading every byte; document this limit explicitly.
- The render projection is a bounded first/last/min/max envelope per display bucket and marks missing-value breaks conservatively. Never derive real raw hover, exact statistics or CSV export from decimated display values. Preserve at most four traces per chart, independent/grouped Y axes, per-trace offsets and linked X navigation. Empty/missing must not be replaced by zero or nearby nonzero values.
- No file I/O on GPUI paint, layout, hover, wheel or drag; background requests are generation-scoped and stale results discarded. Progress and cancel are visible. Bounded preview is separate from streaming export; an existing destination is not replaced.

上述上限均为待验收的严格上限而非容量承诺；实际发布前必须同步实现与说明。重复 X 不排序、不合并，逆序 X 明确拒绝；保留原始 X 字符串及缺测，索引和时间坐标跨块连续。展示用降采样和原始值查询严格分离，用户可见加载进度、取消、失败信息；关闭/切换数据源不能让旧请求覆盖当前图。

## Increments / 分批

1. Characterize unchanged CSV and live plotting model; establish a pure memory-only PlotSource contract with explicit metadata and original-row/range semantics. No behavior changes.
2. Independent `janus-services::indexed_csv`: strict streaming parser/index, bounded background range summary and exact row/nearest/export traversal, progress and cancellation, source integrity safeguards. Tests first cover malformed syntax, duplicate/decreasing X, cross-block offsets/gaps/raw X, caps, source changes and cancellation.
3. GPUI import + async request integration: current small-file preview and segment compatibility; validated index arrives before replacing old document. Model requests capture source ID/generation/range/columns/offset; stale results ignored. Render snapshots, exact readout and export backpressure; no file work in layout/paint. Full product regression before short bilingual help/notes and release candidate.

## Verification / 验收条件

- Preserve exact v0.5.0 baseline service CSV 12 pass and plot UI 160 pass / 1 ignored; all workspace tests after implementation.
- Generate test-only local UTF-8/quoted multiline CSV, missing cells, duplicates, invalid/reversed X, large/small/negative values, cross-block and last record; compare all original ordinals/selected values/metadata against independent ground truth. Explicitly exercise offsets, 4-channel legend/hover/grouped Y, range stats and canonical raw X export, cancellation, source modification, same-name replacement, unsupported path, row/column/cell/index limits and error retaining prior chart.
- Actual isolated 100 MiB and up-to-1 GiB workload (subject to specified limits) with source hash unchanged. Record indexing elapsed, first-query and seek/hover p50/p95, export throughput and process peak RSS; disclose OS cache influence, exact source/selected-column shape, hardware, test scope. Keep actual chart paint and file-only benchmarks separate. Do not claim macOS/Linux or physical device validation until done. No artificial full-memory limit increase merely to pass a fixture.

## Measured Windows service baseline / Windows 服务实测基线

| Fixture | 100 MiB | 1 GiB |
|---|---:|---:|
| Actual bytes | 104857588 | 1073741770 |
| Records | 832203 | 8521760 |
| Index | 0.933 s | 9.102 s |
| First 1024-bucket 4-channel overview | 0.929 s | 4.583 s |
| 100 representative nearest seeks p95 | 5.075 ms | 5.078 ms |
| Cached block p95 | 0.100 ms | 0.104 ms |
| Exact 10k-row statistics + envelope | 18.162 ms | 13.947 ms |
| Preview (1000-row cap) | 4.925 ms | 4.936 ms |
| 100k-row export | 139.657 ms | 135.730 ms |
| Index cancellation | 13.729 ms | 13.458 ms |
| Peak test-process working set | 7.52 MiB | 8.895 MiB |
| Sampled private bytes | 3.023 MiB | 4.32 MiB |

These are isolated Release service tests with a generated local UTF-8 CSV of ~126 bytes per row, explicit numeric X and four selected channels; OS file cache is involved. Independent source SHA-256 before/after, selected raw rows, exact statistics and actual export output were checked. These are not full application RSS or guaranteed SSD/hardware throughput, and do not establish Linux/macOS GUI or physical-device behavior. Native GPUI production-component tests exercise a real generated indexed CSV, chart rendering, hover/statistics and failed reload/cancel; they are not full desktop mouse-chain screenshots. Worst-case raw queries may reparse boundary blocks. The idle chart is a last accepted snapshot, with revalidation on subsequent requests/exports, not a periodic whole-file scan.

上述数据来自 Windows 本机隔离 Release 服务测试，使用约 126 字节/行、显式数字 X、四个通道的生成 CSV，涉及系统文件缓存。测试独立校验源文件前后 SHA-256、原始值、精确统计与实际导出。非完整 GUI 内存或磁盘/硬件吞吐保证。GPUI 生产组件测试使用真实生成 CSV 验证绘图、悬停、统计、取消及失败保留旧图，并非完整桌面鼠标链路；未进行 Linux/macOS 真实桌面及物理设备验收。空闲图保留最后已确认的快照，后续查询及导出校验源文件，不定期扫描整文件。

Final Windows Release workspace regression: 1,658 passed, 0 failed, 57 ignored across 59 targets (including doc tests); license script 5/5 and Wiki export 40 bilingual pages/33 existing images. The ignored large-file performance case was executed separately at both sizes. The actual Windows GPUI fixture exceeds both 8 MiB and 100,000 records. Windows rejects UNC/mapped remote paths before indexing; on Unix the absolute regular-file path is used, and network-mounted filesystems are outside the validated scope.
