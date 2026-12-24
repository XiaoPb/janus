# Application diagnostics / 应用诊断维护

## Root cause and design

The production logger deliberately accepted only a small fixed `runtime_log::Event` vocabulary. `live_network` discarded `TransportError::OpenFailed` details at the RTT failure boundary; `SessionEvents` dropped all error fields. One L0 error could be mirrored by two UI paths. The new `janus_core::diagnostic` contract permits only enum metadata, process-local sequence, internal opaque session/request IDs, and actual numeric OS/driver observations; no arbitrary Display/Debug is sent to the sink. An ID identifies the failure but does not prove disk write. The structured transport variant preserves the original behavioral result and human-facing message separately. Exact causal L0 ID is retained across completion and terminal error, service reports once and UI reuses it. Ordinary user cancellation is not an error; protocol polling `awaiting_reply` is an observation and confirmed terminal failures use the same correlation ID.

Default Info; Warn/Error reserved 64, others 192; worker favors high priority with 8:1 fairness. Count loss by severity (queue/disk) and flush summaries on idle/recovery/close if available, no claim of lossless logging during sustained failure/shutdown. Old log files remain untouched. New `log/app/diagnostics-v1/slot-NN/NN.log` eight locked, ownership-validated slots, four 1 MiB files each. No recursive deletion, refuse foreign/hardlinked/reparse content; POSIX uses existing recording directory component checks, not an adversarial same-user dirfd sandbox. Feedback retains last 64 successful event codes/IDs, not raw details. Explicit local capture files remain separate and may contain user data.

## J-Link USB Direct

Observed error `open failed: open probe: USB Communication Error` occurs before probe attach, chip/core preparation or RTT control block read (`rtt.rs::with_rtt`). The pinned probe-rs typed `DebugProbeError::Usb` is mapped before string conversion; original numeric OS code is preserved only if SDK provides one. Windows SetupAPI read-only device enumeration matches exact VID/PID and serial with an unambiguous selected debug interface; composite parent/adjacent CDC must not be guessed. Code 28 plus PnP problem flag => missing; verified started WinUSB => compatible; other verified active non-WinUSB binding => incompatible; precise local claim => busy; insufficient/ambiguous evidence => unknown. Preflight does not block open or change any OS driver; unsuccessful probe open retains actual reason and preflight in one incident. No Windows-specific hint on other platforms. The user's actual GR5525 configuration is not validated here. Official [probe-rs J-Link setup](https://probe.rs/docs/getting-started/probe-setup/#segger-j-link) explains WinUSB; keep working official SEGGER driver and use existing [J-Link local RTT Bridge](https://kb.segger.com/J-Link_RTT_TELNET_Channel) where applicable (default loopback port 19021, channel 0 only). No automatic driver switching, remote access, reset/flash, or Bridge fallback.

## User reproduction

1. Set **Settings → Storage → Application log level** to Info or Error; reproduce once. Record visible ID and local time.
2. Open **Application log folder**. Search new `diagnostics-v1` slots; the explicit root stays unchanged. Use a short reviewed excerpt, e.g. `domain=rtt operation=probe_open reason=usb_communication probe=jlink driver=missing pnp_problem=28` (an illustrative typed fixture, not a diagnosis of your driver).
3. Review before sharing; never send raw capture, tokens or firmware.

## Validation boundary

Windows local software fixtures: precise PnP pure matching (missing/compatible/incompatible/ambiguous/composite), typed probe-rs USB error mapping, real sink on disk with finite fields and no secret marker, priority/failed storage recovery, foreign-slot preservation, cancellation and paired causal ID, actual isolated child process with occupied localhost UDP port through service → actual production sink. Helper fixed 21-byte receipt and one-time atomic claim only after validated job/approval, no startup scanning other jobs. Failed helper restart leaves receipt and error ID; main application log is not guaranteed until validated handoff. CI handles cross-platform build/run. No physical probe opening, driver installation, device writing or real updater failure/installation on the user's computer.

## 中文验收说明

根因是在原 UI 连接结果路径只保留 `transport_error/rtt`，丢弃具体打开阶段及原因；多个观察路径重复记录。新版以服务已发生的类型化终态为唯一入口，保留内部会话代次、请求和诊断编号；RTT Windows 预检只读匹配所选探针，不能把驱动观测等同于故障根因。队列、文件与权限均有上限，应用日志不记录原始业务数据或设备地址。对用户提供的 GR5525 环境，只能确认其故障文本发生于 USB 打开阶段，实际驱动状态待用户依据新版日志验证。正常取消不报警；查询中的 `awaiting_reply` 警告不代表最终错误。

本次软件验证使用独立本机回环端口、临时目录与合成 PnP/SDK 错误，不操作实物、不更换驱动、不启动真实安装过程。旧用户日志原样保留。若升级助手无法重新启动应用，则保留其固定回执与错误对话框编号，不承诺错误会自动出现在主应用日志中。
### Final local qualification / 最终本机验收

- Windows Debug full workspace: 69 result groups, 1792 passed, 0 failed, 66 ignored (includes one isolated logger child result). Release: 70 groups, 1793 passed, 0 failed, 66 ignored. Both include actual UDP bind-conflict→service→persistent sink, typed RTT fields, reparse/ownership/rotation, helper receipt and protocol queue tests.
- License tests 5/5; packaging contract tests 19 total, 18 passed / 1 existing native installer opt-in skipped; official CI runs native Windows installer lifecycle separately. Seven workspace crates formatting checked; forty bilingual Wiki pages and thirty-three existing images exported. Physical probe/GR5525 driver, actual Windows update installation error, and non-Windows systems are not claimed locally.

## v0.6.8 layout update

New diagnostic segments now live directly in the unchanged application log folder, `log/app/janus-NN-NN.log` (for example `janus-01-01.log`, with the corresponding per-slot owner lock). The preceding diagnostics-v1 layout is historical: it is not migrated or deleted. Existing legacy logs and unrelated files are left untouched. WARN/ERROR sync immediately, and lower levels batch sync from the first dirty record at approximately 400 ms; failures may leave loss/uncertain persistence accounting.
