# Capture/Replay v2 / 原始录制与离线回放 v2

## Scope / 范围

JCAP is an opt-in interoperable offline recording format. Existing DAT/IDX/LOG preferences and legacy recording behavior remain unchanged. Only typed source transport Data events for the exact live session are recorded. Replay, inspection and export use retained local file readers without opening a device, changing a session, executing a command or authorizing MCP/Lua. Only explicitly selected files and fresh destinations are used. A replay tab does not create a hardware session.

JCAP 是主动选择的本地录制格式，保留 DAT/IDX/LOG 的原有偏好和行为。只录制本次会话实际的 typed Transport Data，不录制同一数据的兼容投影。回放、查看与导出只使用本地只读文件，不打开设备、不改变会话、不执行命令，也不为 MCP/Lua 增加权限。仅使用用户明确选择的源和新输出路径。

## Binary format / 二进制格式

All integer fields are little endian; raw payload bytes are unchanged. Version 2 is identified by exactly `JANUSCP2`. A reader rejects an unknown header rather than guessing the wire format.

| Part | Layout |
|---|---|
| Header (33 bytes) | magic 8; transport code u8 (1 UART, 2 native BLE, 3 BLE AT, 4 TCP/RFC, 5 RTT, 6 MQTT); session ID u64; session epoch u64; capture start UTC Unix ms u64 |
| Frame | kind u8 (1 data, 2 footer); body length u32; body; CRC-32/ISO-HDLC over kind + length + body, stored u32 |
| Data body | ordinal u64 (0-based, contiguous); source transport event sequence u64 (strictly increasing; may skip non-data events); nondecreasing elapsed us u64; direction u8 (RX=0 TX=1); boundary u8 (stream=0, notification=1, message=2); retain u8 (0/1); QoS u8 (none=0, QoS 0/1/2 = 1/2/3); route tag u8; route bytes; payload |
| Route | tag 0 default (none); tag 1 additional RTT Up (u8); tag 2 GATT (service u128, characteristic u128); tag 3 MQTT topic (UTF-8 byte length u16, bytes; nonempty, no NUL) |
| Footer body (50 bytes) | frame count u64; terminal status u8 (0 complete, 1 queue overflow, 2 source gap, 3 I/O failure, 4 limit, 5 cancelled); first-missing present u8 and sequence u64; SHA-256(32) over header and full framed data records (including CRCs) |

`ordinal` is independent of source event sequence because status/control events share that source sequence and are not data frames. Dispatch uses captured monotonic time relative to capture start, normalized nondecreasing when ordered source events have earlier timestamps. Empty message/notification payloads are actual frames. CRC and SHA detect damage, not publisher identity or authentication.

时间戳是源捕获瞬间相对开始的单调时间，以微秒为单位；当有序数据事件的时间戳倒退时规范为不减。帧序号与源事件序号独立，后者可以跳过非数据状态事件。空消息/通知仍是一帧。校验用于识别文件损坏，并不认证创建者。

## Lifecycle / 生命周期

- A writer creates only an exclusive new `.jcap.partial`; the worker alone appends. It publishes a `.jcap` only after the complete footer, buffer flush, disk sync, file-identity checks and a no-replace hard link. If the final filename is occupied it cannot be overwritten. Failed/interrupted writer retains a partial with a usable prefix and, when possible, an explicit abort footer and first missing source sequence. A crash before a footer cannot claim completion.
- Queue budget: 256 entries and 16 MiB of reserved payload/metadata bytes per capture. Per-format limits: 1 MiB payload, 65,535-byte MQTT topic, 16 GiB file. Pressure or limits stop the recorder explicitly rather than silently losing rows. No catch-up or retry writes to the same partial.
- Reader validates header, bounded framing, CRC, source sequence/ordinal/time, then footer count+SHA and EOF. It builds an adaptive sparse index (initial stride 512, at most 65,536 checkpoints). It verifies source identity/metadata before and after transactions, including seek/export, and rejects known link/reparse paths under the existing local-directory boundary. A partial file, corrupt/truncated frame, extra tail or abort footer is not complete. Valid prefix playback/export requires explicit UI acceptance; source is never repaired in place.
- v1 raw index uses structural validation only, retains original absolute bytes/elapsed ms; it cannot prove completeness or cryptographic integrity. Reused/changed live input is rejected. Time/frame seeks and indexing run on workers, with cooperative cancellation.
- Export reuses the retained source reader, includes status metadata and each frame's complete uppercase payload HEX and available typed metadata; absent fields are blank/null. The output cap is 40 GiB; data is streamed into an exclusive temp sibling with a no-replace publication. Cancelled/failed export cleans only its own temp file. An explicit completed export is never replaced.

## Acceptance / 验收

Verify file identity, final byte/record order and checksums with independent fixtures; corrupt header, length, CRC, footer, trailing bytes, missing footer, source modification, queue pressure and source cutoffs fail explicitly. Verify actual loopback transport capture, and separately typed fixtures for BLE/MQTT/RTT without claiming native hardware results. Large synthetic files and forced writer termination are opt-in stress tests. UI shows integrity, source progress, recent 128 frames (256 byte preview each, real byte count), speed/pause/step/seek, direction/channel filters, local bookmarks and lossless export. No replay path is allowed to use a live transport or alter original files. Offline protocol-decoded plots and cross-file indexed timelines remain follow-on work.

## Windows local performance / Windows 本地实测

在同一 v0.5.0 候选 Release 测试二进制中，生成每帧 64 KiB 的确定性二进制内容（含 `00`、`FF`）。两个文件各自独立运行，逐帧比较所有字节、方向、源序号和帧号，回放前后计算原文件 SHA-256。定位计时含读取目标帧，选取100个覆盖全文件的位置。过程含操作系统文件缓存，**并非物理磁盘持续写速，也不是 GPUI、真实传输硬件或跨平台性能**。

| 原始载荷 / Payload | 完整记录 / Frames | 写入同步发布 / Write+sync+publish | 建索引校验 / Index | 全量逐帧校验 / Read | 100 次定位 p50/p95/p99 | 进程峰值 RSS / Peak working set |
|---:|---:|---:|---:|---:|---:|---:|
| 100 MiB | 1,600 | 1.135 s (88.07 MiB/s) | 0.070 s | 0.068 s | 1.875 / 5.635 / 6.733 ms | 6.52 MiB |
| 1 GiB | 16,384 | 1.164 s (879.50 MiB/s) | 0.578 s | 0.587 s | 2.892 / 5.380 / 5.679 ms | 6.60 MiB |

索引取消在从打开起 18.127 / 17.922 ms 内结束（不是从发出取消信号起的精确延迟）。单独实际子进程生成32条记录后，被父测试强制结束，未调用 writer finish/abort；没有生成最终 `.jcap`，恢复32/32条逐字节匹配的记录，原 `.partial` SHA-256 不变。此结果不保证突然断电时每个已入队或尚未落盘的字节均已持久化；恢复始终基于文件内可校验的实际完整记录。上述两个文件及中断测试均成功退出，临时文件由测试清理。

The two generated workloads ran separately, comparing every byte and metadata field for every record and checking the original file SHA-256 before and after replay and cancellation. Seek latency includes reading the selected frame. OS filesystem caches influence all throughput numbers; the results do not represent sustained physical disk speed, GPUI rendering, actual transport hardware or cross-platform performance. Index cancellation completed in 18.127/17.922 ms measured from the start of opening, not from cancellation itself. The independently spawned fixture writer was terminated after producing 32 records with no finish/abort: no final file existed, 32/32 actual records were recovered byte-identically and the partial hash was unchanged. This is not a power-loss durability guarantee. All opt-in tests completed successfully and removed their generated fixture files.

The path policy deliberately refuses known aliases/reparse points and Windows remote drive roots, but the existing POSIX local-directory checks do not attest every mounted filesystem as physically local or eliminate every hostile same-user parent-directory replacement race. Legacy v1 has no cryptographic integrity proof, including for deliberate mutations that preserve observed metadata. These limits are not permissions to open arbitrary paths or claim tamper-proof capture.
