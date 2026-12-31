# GH3036 与 GH3220 产测交付矩阵

按[实施计划](janus-gh3036-parity-dashboard-plan.md#62-按依赖排列的任务清单) §6.2、§9.2、§9.3 以 db2ed1f 为基线，补入 2026-12-29 的增量验证。每行列出代表性用例，链接指向测试所在源码。具体命令、支持范围和保留限制见[接口核查](gh-factory-interface-audit.md)的 GH3036 14 项及 GH3220 36 项。

[执行手册](48-gh-factory.md#本轮软件验证范围)记录 Windows f26c5e5 的协议 124、服务 361、工具 102、工程 UI 992 项通过，合计 1579 项，零失败，另忽略 14 项。默认 Release 和工程开发构建成功。该数字仅作历史对照。新增定向测试单列，不与基线相加。虚拟串口、TCP、离屏事件和离线样本均属软件证据。

## §6.2 与 §9.2

|任务|源码与代表用例|已验证范围及限制|
|---|---|---|
|A1|[`download_limits_and_order`](../../crates/janus-protocols/examples/factory_replay.rs)|两芯片模拟记录与回放可复核。C1–C4 同工装原始帧、界面判定与 CSV 对照待补。|
|A2|[`six_steps_batch_order_waits_exit_and_report`、`canceled_partial_table_and_rejected_end_are_quarantined`](../../crates/janus-services/src/factory_rpc.rs)|M、任务专用 S(0,1)、D/L/D 拆批及中断隔离。单批 50 对，总计 300 对。零掩码实际停采效果待核。|
|A3|[`mixed_functions_retain_integer_precision_and_gaps`、`slow_cursor_reports_eviction_once_and_filters_routes`](../../crates/janus-services/src/app_service/protocol/dashboard.rs)|分组读取和缺测保留。旧 CSV 与曲线列序仍需对照现场文件。|
|B1|[`two_live_sources_pause_and_rebind_independently`](../../crates/janus-services/src/app_service/protocol/dashboard.rs)|双源独立暂停、重绑。数值、文本、位域、表格、趋势、统计、范围和热力图共享读取。隔离窗口暂停时接收仍增长，未同时录制。|
|B2|[`persistence_refuses_malformed_or_foreign_existing_data`、`persisted_layout_restores_only_complete_matches_and_current_revision`、`templates_rebind_and_undo_without_serializing_runtime_state`](../../crates/janus-ui/src/pages/protocols/dashboard_template.rs)|按协议存布局，坏文件拒绝覆盖，缺字段不部分恢复。隔离窗口复核热力图重启。拖动、缩放及撤销另有离屏事件回归，原生手势待测。|
|F1|[`ordered_channel_rules_and_missing_data`、`rejects_unusable_configuration`](../../crates/janus-tools/src/factory/profile.rs)|规则按序覆盖，缺测保留。配置预检失败禁止启动。旧项目 32 通道 CTR 超过 FG 20 字上限，禁止截断。|
|F2|[`simultaneous_sessions_exclude_external_writes_and_stale_owners`、`full_mcu_run_is_command_only_through_environment_and_exit`](../../crates/janus-services/src/app_service/factory_jobs.rs)|按绑定独占，环境确认和退出按轮次处理。清理失败保留未知状态。各阶段故障注入尚未穷尽。|
|F3|[`restart_preserves_exact_bytes_provenance_and_unconfirmed_cleanup`、`concurrent_daily_sync_never_duplicates_or_reorders_rows`](../../crates/janus-tools/src/factory/archive.rs)|选定快照归档与日表去重。隔离窗口复测失败轮重启后手动重开目录，同步前后 CSV 摘要一致。单项试采仅 JSON。|
|F4|[`app_wrong_chip`、`app_gap`、`app_cancel`、`app_not_ready`](../../crates/janus-services/src/app_service/factory_jobs/gh3036_app.rs)|完整 App 仅合成 TCP 对端验证 eFuse、TEST1 和停采。实物读回、恢复寄存器和旧帧隔离待核。|
|F5|[`noise_reference_wrap_duplicates_and_gaps`、`ctr_prefers_ipd_and_actual_led_including_zero_denominator`、`gh3220_noise_and_ctr_match_independent_numeric_vectors`](../../crates/janus-tools/src/factory/compute.rs)|噪声和 CTR 数值向量已测。缺校准或无效分母不能通过。C3 多通道实测及容差签认待补。|
|P1|[`bit_write_and_low_power_remain_unavailable_in_catalog_and_schema`、`disabled_clock_contract_cannot_be_dispatched_from_catalog_or_schema`](../../crates/janus-protocols/src/capabilities/clock_contract.rs)|B/P/TS/TM 仅离线，缺位序、恢复和时钟语义证据。V 32–36 有软件契约。W 和其他命令限制见接口核查。|
|P2|[`round_trip_preserves_untouched_yaml_and_changes_only_explicit_rules`](../../crates/janus-tools/src/factory/threshold_edit.rs)|阈值另存后须重导入。参考值按本机单调时间配对，任务卡展示状态。自动化仅限授权查询和独立演练，在线工程报告未接远程查询。|
|V1|[`gh3036_native_mcu`](../../crates/janus-services/tests/gh3036_mcu_sim.rs)|虚拟串口回归已记录。真机、灰度、独立开关和回退演练尚未验收。|
|J32-1|[`gh3220_native_single`、`gh3220_native_mcu`](../../crates/janus-services/tests/gh3220_mcu_sim.rs)|单步与六项有模拟器帧。INI、A1、0B 另有离线夹具，缺同一真实固件的全链样本。|
|J32-2|[`mpt_receipts_and_results_follow_item_contract`](../../crates/janus-protocols/src/capabilities/operations.rs)|六操作要求匹配应答，FF 00 表示停止。空闲停止拒绝与活动停止均有模拟器记录。Lua 与 UI 全入口现场复核待补。|
|J32-3|[`preflight_requires_matching_complete_tables_and_disabled_uid`、`batches_are_frozen_and_rejection_stops_before_mode`](../../crates/janus-services/src/factory_app3220/tests.rs)|MCU 不读 INI。App 离线预检与拆批，1A FF 回显隔离、A1 大端和独立模拟读回通过。实机读回未验。|
|J32-4|[`uid_retries_once_and_late_environment_confirmation_is_rejected`、`idle_and_publication_deadlines_do_not_slide`、`rejected_start_exits_but_lost_exit_does_not_claim_recovery`](../../crates/janus-services/src/factory_mpt.rs)|全零 UID 仅重试一次，未发布有期限，退出丢应答不宣称恢复。|
|J32-5|[`function_zero_capture_is_only_published_after_stop`、`capture_deadline_cancel_and_failed_cleanup_preserve_cause`](../../crates/janus-services/src/factory_app3220/tests.rs)|离线只收功能 0，停采后发布。要求 UID 的项目拒绝执行。在线采集和物理校准未验收。|
|J32-6|[`mpt_threshold_failure_retains_zeros_and_unreported_channels`、`daily_projection_preserves_width_and_rotates_by_day_project_and_origin`](../../crates/janus-services/src/app_service/factory_jobs/engineering_csv.rs)|保留 MPT 计数、错误、采样时长和未上报空列。GH3220 App 完整在线报告及任务页待接入。|
|J32-7|[`selected_csv_is_only_finished_after_the_real_writer_publishes`、`reconnect_cannot_send_old_stop_or_consume_old_request`](../../crates/janus-services/src/gh3220_capture.rs)|组合启停仅离线，单独录制可用。统计与偏好为本机操作。36 项差异见接口核查，14、2B 禁止主动查询，1A 仅手工且须先验空闲，2C 仅接收。|
|J32-8|[`stale_replies_disconnect_and_timeouts_never_advance_a_new_run`](../../crates/janus-services/src/factory_app3220/tests.rs)|旧应答和断线有离线回归。四路径现场比对、偏差签认及独立灰度未完成。|

### 补充入口

- B2 [离屏拖动](../../crates/janus-ui/src/pages/protocols/dashboard/gesture_tests.rs) `dashboard_drag_uses_actual_hitboxes_and_commits_only_on_release`，松开后才提交。
- P1 [服务门禁](../../crates/janus-services/src/app_service/protocol/transactions.rs) `restricted_rpc_writes_are_not_dispatchable_by_direct_service_call` 验证零写入。[版本契约](../../crates/janus-protocols/src/capabilities/rpc_operations.rs) `algorithm_version_queries_share_the_bounded_version_contract` 检查算法版本。
- P2 [参考源](../../crates/janus-services/src/app_service/protocol/dashboard/reference.rs) `two_connections_use_host_time_and_retire_old_samples` 验证双源与旧样本隔离。[MCP 演练](../../crates/janus-ui/src/mcp_factory.rs) `built_in_factory_waits_for_both_local_decisions_and_cancels_once` 要求本机确认。参考值不参与判定。
- J32-7 [受限命令](../../crates/janus-protocols/tests/gh3220_restricted.rs) `restricted_rows_cannot_become_queries_by_editing_profile_metadata` 防止改配置绕过禁用。隔离窗口 f26c5e5 已核对清零和后续录制偏好，首次重启遇到前台故障，08:13 再次独立启动已验证新绑定不自动录制，手工启停正常，TX 0 B。输入为普通 TCP 字节，未产生有效 0B 记录。

## §9.3 四条路径

|路径|软件证据|未完成的现场条件|
|---|---|---|
|GH3036 MCU|[虚拟串口](48-gh-factory.md#2026-12-28-windows-原生软件模拟器回归) c25aec7 单步 16 笔，六项 1/16/2/16/16/16。短包、取消、超限和无应答有记录。[状态机](../../crates/janus-services/src/factory_rpc.rs) `empty_short_and_failed_results_never_switch_to_app` 验证 FG 失败不切换。|实物 FG 长度、配置生效、全停和恢复。|
|GH3036 App|[隔离窗口](48-gh-factory.md#windows-隔离窗口--断帧复测与归档) acf5905 与 a4c7504 单项试采取得连续 152 帧，另测取消、断流、窗口不足及重连。完整流程仅 TCP 夹具。|真实 eFuse、寄存器读回、多通道增益及 LED 电流校验。|
|GH3220 MCU|同一虚拟串口矩阵单步 7 笔，六项 1/16/4/24/24/24，无下载。短包、非零拒绝、空结果及取消有记录。|真实固件即时项、环境确认、迟到应答、重连及退出。|
|GH3220 App|[计算](../../crates/janus-tools/src/factory/compute.rs) `raw_0b_function_zero_window_calibration_and_truncation` 与 J32-3、J32-5 离线夹具。|实机电源状态、A1 全表读回、AGC 和停采复位。在线编排保持关闭。|

### GH3220 原生处理函数与 Janus 联调

Janus 17ccbea 与独立模拟器 9bc8e22，2026-12-29。操作方法见[手工链路检查与寄存器加载](48-gh-factory.md#gh3220-手工链路检查与加载寄存器)。模拟器在构建时从哈希固定的本地文件提取原始 25、1A、A1、03 处理函数和交换字节函数。通信确认、寄存器后端和休眠错误由夹具控制。原始固件不进入 Janus。

[独立联调测试](../../crates/janus-services/tests/gh3220_native_probe.rs)从 AppService 的本机 TCP 连接取完整请求，先向 Janus 回送原帧，再把同一请求交给独立探针标准输入，将其标准输出的完整应答回注。每次 1A、A1 前单独查询 25。未使用串口或实际硬件。

|情形|实测结果|
|---|---|
|正常|1A FF → 00，A1 02 34 AB CD → 00，03 单字读回 AB CD|
|确认失败|回显未完成事务，1A 返回 01，拒绝且没有加载|
|加载失败|A1 返回 01，03 读回 00 00，未写入模拟寄存器|
|休眠失败|后端计数 3 次，仍收到成功应答。不能据此确认休眠或恢复|
|采样中|25 返回 00 12 34 56 78，Janus 拒绝准备两条指令，后端调用均为零|

[事务回归](../../crates/janus-services/src/app_service/protocol/transactions.rs)覆盖错会话先成功、目标拒绝、错路由、过早与迟到应答、重查期限、采样和外部发送使预览失效。离线 App 核对拆批、拒绝、错误顺序和缺失读回。模拟器 CTest 17/17 通过。采样中的模拟器防护属于夹具，不代表实机固件自带互锁。原生界面启动限制见下文。未开放在线 App、2C 主动发送或 eFuse 操作。

复现时将 JANUS_GH3220_PROBE 指向独立仓库本地 Release 构建的 native3220_command_probe.exe。该变量仅供以下显式测试使用。

```powershell
cargo test --locked -p janus-services --test gh3220_native_probe -- --ignored --exact native_link_load_readback --nocapture
cargo test --locked -p janus-services --lib -- gh3220_link_and_table gh3220_idle factory_app3220
cargo test --locked -p janus-protocols --test gh3220_restricted
```

本轮 Windows 复测日志在 target/factory-checks/link-final。Lua 枚举首次失败，修复后 last-service.log 记录服务 374 通过。协议 125、工具 102、普通与工程 UI 各 995 通过，两种组合各 1596 通过、14 忽略、零失败。另有协议及回放 16 项、服务协议 6 项、UART 字节向量 1 项及上述五场景联调 1 项通过。两项默认忽略的串口用例后续单独执行，结果如下。19 张手册图解析通过。令牌检查仍报其他文件 22 处既有问题。

#### 8f2e5d0 补验 · 虚拟串口与原生窗口

2026-12-29 核实 ELTIMA COM9↔COM10 双向虚拟设备身份和独占可用性。设置 `JANUS_TEST_PAIR=COM9:COM10`，分别运行 [gh3220_uart](../../crates/janus-services/tests/gh3220_uart.rs) 的两个忽略用例。串行执行，结束后再次独占打开并释放两端。日志位于 target/factory-checks/link-final。

|用例|结果|证据|
|---|---|---|
|gh3220_pair|通过，4.18 秒|uart-pair.log 中包含停止采样后重查 25 全零、A1 双地址大端写入和 00 应答|
|gh3220_peer|通过，180.11 秒|uart-peer.log 与 uart-client.log 中的独立客户端核对 25、A1、两次 03 共四组完整请求应答及 CRC，读回 1234=5678、9ABC=FEDC|

此 UART 对端使用 Rust 内存表，允许任意测试地址。上述读回不能证明 SDK 支持虚拟地址，亦未覆盖 1A。原生处理函数的 1A 回显与 0234 读回证据仅来自上面的独立 TCP 联调。

原生 GUI 仅尝试一次。隔离普通版文件哈希与下表 Release 相同。Windows 显示“打开文件 - 安全警告”，桌面工具无法访问该对话框。已取消启动，未绕过提示。没有创建 Janus 窗口，临时本机转接端未收到协议帧且已退出。1A 和 A1 的按钮启用、实际点击以及应答显示仍未通过原生窗口验收。未重复启动工程版。

|本轮构建|SHA-256|
|---|---|
|普通 Release|`8889BF6738E783A281E2D4154C38A4ECB48E3493E814C3F1F40EFB1BB4833D72`|
|工程开发版|`135B3F4D29ED3E6EB8B83780A3DD07CFAF620249A2D6735649EEF650AAA0CB21`|

### 联合验收

[双芯片 TCP 集成测试](../../crates/janus-services/src/app_service/factory_jobs/dual_chip.rs)与[执行时序](48-gh-factory.md#同名项目并行单侧取消与复测)使用合成协议对端。两路采用独立动态端口，不复用同一虚拟串口。

|检查点|证据与结论|
|---|---|
|同屏任务归属|[two_factory_panels_keep_their_own_tasks](../../crates/janus-ui/src/pages/protocols/factory_job.rs) 用 GPUI 测试宿主在 1200 × 900 离屏窗口绘制两张真实产测面板，检查边界不重叠、切换标签仍按各自 owner 取任务。两者均为 station 项目。选中 GH3036 时通过服务取消 GH3220，前者仍运行，后者显示 CANCEL。正式页面按标签切换，此测试未操作原生双设备窗口或点击真实确认按钮。|
|同名项目、同名字段、取消和归档|`same_project_parallel_cancel_capture_retry_and_archive` 在同一服务依次启动同名 job，两轮执行重叠，分别核对 GH3220 和 GH3036 的 Frame 数据组。前者在第五项后取消，后者完成初始化与 UID 后的 CSV 持续录制。暂停时保留 1 条显示，恢复后 3 条，入队、写入、同步均为 3。复测拒绝旧确认和取消。三轮 JSON 逐字节读回，日表文件名含芯片，行内 archive_id 不跨芯片。|
|同地址重连、只录已有采样|`reconnect_same_endpoint_ignores_old_enter_ack_and_keeps_external_stream_running` 在新一轮 10 等待中通过服务事件入口注入旧连接与绑定前成功 ACK，新连接的真实 TCP 拒绝应答生效。再建连接，录制前、中、后各收一条 0B，同步计数为 1，未逐字节比对该行，对端未收到命令。没有开放 10/0C 自动组合调度。|
|B2 坏模板|[board_restart_isolates_same_names_and_keeps_damaged_layout_on_edit](../../crates/janus-ui/src/pages/protocols/dashboard_template.rs) 在真实文件重开时区分同名 RPC 流。截断文件后回退空布局，内存仍可编辑，损坏文件原样保留。|
|P2 读与操作|[factory_report_is_passive_and_expiry_revokes_pending_run](../../crates/janus-ui/src/mcp_desktop.rs) 验证读取不创建演练、不消费待确认票据，授权截止时关闭并拒绝旧确认。另测撤销和两次本机决定。仅 Windows 的 mcp-local-dev 离线接口。在线工程历史由本机选取，现有演练授权不允许读取在线报告或控制真机。|

在仓库根目录使用可写临时目录运行下列增量用例。Windows 验收使用 target/factory-checks 作为 TEMP 与 TMP。GPUI 用例需要 debug 测试构建。

```powershell
cargo test --locked -p janus-services --lib -- dual_chip full_mcu_run_is_command_only
cargo test --locked -p janus-ui --features factory-engineering --lib -- board_restart_isolates factory_picker_mcu_ignores factory_picker_3036_uses
cargo test --locked -p janus-ui --features factory-engineering,fixture-driver --lib two_factory_panels
cargo test --locked -p janus-ui --features factory-engineering,mcp-local-dev --lib -- factory_report_is_passive factory_run_approval_cannot built_in_factory_waits
```

本轮定向结果为服务 3 项（含抽取共用对端后的原六项回归）、布局恢复 1 项、离屏双面板 1 项、MCP 授权 3 项、普通工程版配置选择 2 项，合计 10 项均通过。并行场景加入暂停断言后单独重跑通过，不重复计数。UI 令牌检查仍报告其他文件的 22 处旧问题。

### 增量验收与故障恢复

- [原生双设备操作](48-gh-factory.md#windows-双设备窗口与单侧取消)在同一窗口对比两个不同字段。GH3220 取消后复测，GH3036 录制继续，最终 2064 条逐行核对通过。同名字段隔离另见服务联合测试与下节 CH1–CH32 验证。原生界面未并排运行两个完整产测向导。
- [app_disconnect_after_start_ack](../../crates/janus-services/src/app_service/factory_jobs/gh3036_app.rs) 的 TCP 对端写出启动应答后断开。服务报告断线、恢复未知，测量为空，仍能生成工程报告。未断言主机断线前已消费该应答。
- [archive_restart_isolates_runs_and_rejects_incompatible_reports](../../crates/janus-services/src/app_service/factory_jobs/archive.rs) 在临时目录将已有日表设为 Windows 只读，验证拒写，再测试文件锁冲突。失败后原表字节不变，两份 JSON 仍可读，解除冲突后同步并核对预期内容。没有填满系统盘、模拟断电或验证真实介质损坏。
- 代码 30cbaab，Windows 可写临时目录。分别执行 `cargo test --locked -p 包名 --lib`，协议 124、工具 102、服务 364、普通 UI 993，通过 1583，忽略 14。UI 加 `--features factory-engineering` 同为 993 通过、13 忽略。两种组合均零失败，不把重复用例相加。另跑 codec_fixtures、gh3220_restricted、rpc_frames、factory_replay 共 20 项，protocol_service 6 项，双面板 1 项、MCP 3 项，全部通过。手册 18 张 Mermaid 图解析通过。日志在本机 target/factory-checks/app-round-2 的 current-*、extra-*。

代码 30cbaab 的普通 Release 与 factory-engineering 开发构建均完成，有编译警告。该轮交付时仅追加文档，最新产物见上方 GH3220 联调记录。以下为本机 SHA-256，原生操作使用前述独立候选，未启动这两个新产物。

|构建|SHA-256|
|---|---|
|target/release/janus-ui.exe|`1A153B6198C9BBFC6ED4C6D86B44B0A223A84180EF773F4DE94E20FC67324EDD`|
|target/debug/janus-ui.exe|`55B24CD2FBC03B22867D1FEE6BCC637A4B297668F22C2DF7ADEE69C170A2E0DD`|

### 仪表盘连续运行记录

Windows 下从仓库根目录运行 `pwsh -NoProfile -File scripts/test-dashboard-soak.ps1`。默认 1800 秒，`-Smoke` 仅 8 秒。本轮使用 [80e1de3 的测试](../../crates/janus-ui/src/pages/protocols/dashboard/soak.rs)，2026-12-29 08:57 结束，test.log 记录 1 项通过、耗时 1806.76 秒，数据窗口 1800.015 秒。本机原始记录位于 target/factory-checks/dashboard-30min-20261229-082704-642。

双路本机 TCP 各以 100 Hz 输入 32 个同名 JustFloat 通道，分别用正负序号编码，经 AppService、解码、Feed 刷新、逐通道核值和 GPUI 离屏绘制。1920 × 1600 的两个面板各有最新值、趋势、统计、表格、范围和第二条趋势。按计划发送时刻至覆盖该批次的首次 draw 返回计时，包含发送抖动，按最近秩取分位。验收要求每路 180000 帧、5760000 个数值、零错误、Feed 无丢失、P95 ≤ 200 ms。

|路|帧数|字段数|丢失 / 错误|P50 ms|P95 ms|P99 ms|最大 ms|
|---|---:|---:|---:|---:|---:|---:|---:|
|0|180000|5760000|0 / 0|17.649|25.937|28.457|48.234|
|1|180000|5760000|0 / 0|17.112|25.489|28.035|48.234|

共 110321 次离屏绘制，约 61.3 次/秒。每路 69679 帧与后续帧合并绘制，历史环形缓冲淘汰 179744 条，保留最近 256 条。这两项均未计作采集丢失。没有测量 GPU 帧率、桌面合成或屏幕点亮时间。

以首个进程资源样本为零点，每五分钟取工作集和私有内存中位数。CPU 为窗口首末累计 CPU 毫秒差除以实际经过毫秒，单位为逻辑核。资源采样包含初始化、发送线程和测试校验，与数据窗口起点略有偏差。

|分钟|工作集 MiB|私有 MiB|平均 CPU|
|---|---:|---:|---:|
|0–5|78.492|53.434|0.6845|
|5–10|79.621|53.443|0.7141|
|10–15|80.496|53.457|0.5692|
|15–20|81.297|53.449|0.4975|
|20–25|82.211|53.379|0.4994|
|25–30|83.051|53.363|0.4938|

全部 1772 个采样点的工作集峰值 110.523 MiB、私有峰值 91.816 MiB，平均占用 0.5762 核。第 5–10 分钟与最后五分钟相比，私有中位数下降 0.080 MiB，工作集中位数上升 3.430 MiB。测试本身逐帧写入预分配的延迟与抖动数组，未分离其驻留开销。延迟和完整性达标，私有内存稳定，尚不能认定工作集完全趋平。没有关闭仪表盘的同负载对照。

### 2026-12-31 软件收尾补验（ec57059）

- Windows 当前工程 Release 使用 `cargo build --release --locked -p janus-ui --features factory-engineering --bin janus-ui`，构建成功；`target/release/janus-ui.exe` SHA-256 `2BF839428FAA0C80B1897A6566796C573CB86E6BA229EEACD3B0F39C2F238E1E`。使用已有隔离验收配置，正常入口、无 Mock，与独立模拟器 `9bc8e22` 联调。PnP 确认两端分别为 ELTIMA COM9→COM10、COM10→COM9，状态 OK，独占打开可用；每次只连接 COM10，模拟器只打开 COM9，测试后断开、退出并再次独占打开两端确认释放。无实际 DUT。
- 当日 09:30 独立模拟器复验（`9bc8e22`）：CTest 17/17，两芯片单步及六项整轮虚拟回环共 4/4，回环端口已释放。证据保存在独立模拟器 `build/review-20261231-092936`。此处不重复累加旧版本用例数。
- **F2/F3、J32-8：历史淘汰不解锁。** 新增 [`unknown_factory_recovery_blocks_csv_after_history_eviction`](../../crates/janus-services/src/app_service/factory_jobs.rs)：实际本机 TCP 发出 MPT Enter 后不给应答，连接保持、恢复 Unknown；另一连接正常取消 32 轮，原报告被淘汰、原事务保留位仍真。旧代码允许原连接启动命名协议 CSV，实际红测试失败；`ec57059` 修复后拒绝录制，原连接外发及重绑仍拒绝，另一连接可启停 CSV。简单协议 CSV 入口不接受 GH 两种协议。没有降低事务或重连门禁。`factory_jobs` 27/27，完整 `janus-services --lib` 396 通过、0 失败、1 忽略；该 crate fmt 检查通过。全仓 fmt 仍有第三方已有格式差异。红绿日志及完整服务日志见本机 `target/factory-checks/factory-csv-eviction-{red,green,services}.log`。

|路径与实窗操作|本轮实际结果|边界|
|---|---|---|
|GH3220 单步，设备版本与 25 查询 → 1A → 再查 25 → A1 → 03|界面明确 `SIM-GH3220-MCU`；25 应答五字节全零，1A 请求 `AA 11 1A 01 FF A5`，回 00，显示链路码 00；重新确认空闲后 A1 加载 `0234=ABCD`，请求 `AA 11 A1 04 02 34 AB CD 4D`，回 00；独立 03 读回 `AB CD`，界面一致。六次请求应答，日志 `target/factory-checks/gh3220-current-gui.log`。|只验证原生 SDK 模拟器内存；不证明真机连接、休眠或实际寄存器写入。GH3220 App 在线组合仍关闭。|
|GH3036 正常 App 单项（此前原生窗口仅断帧夹具）|确认 `SIM-GH3036-MCU`；先停止 CSV、已同步 0，再导入历史单通道本底噪方案（`app-round-2/gap.yaml`、一对寄存器；此次模拟器使用正常 `--app-stream`，未使用 gap 模式）。执行前明确 COM10、方案版本 1、底噪并单独确认。157 条实际 G 帧中计算完整 152 帧，0 间断/重复；界面 PASS 1.037997830862259 µV，单一结果行，3474 ms，恢复 confirmed、清理无错误。导出的 JSON `source=engineering_rpc_sample`、`selected_item=base_noise`。|本机软件夹具的单项试采，不是完整 App，也不进入每日产测归档。未进行初始化、UID/eFuse、光学校准或多通道真实性校验。|
|GH3036 正常收尾与再次发起取消|模拟器共接收 11 个控制请求：版本、M2、StopAll、link、D0/L/D1、TEST1 开、TEST1 停、StopAll、M0。完成后再次打开确认框并取消，控制帧计数仍 11，原 PASS 保持；模拟器日志没有新增控制请求。|运行中取消、断流、重连、短窗口以及 MCU 归档重启去重已经在历史原生窗口验收（见[执行手册](48-gh-factory.md#windows-隔离窗口--断帧复测与归档)），本轮未重复这些原生场景，不把历史不同版本当作本轮验收。|

本轮工件位于 `target/factory-checks/`：`gh3036-current-gui-app.log` SHA-256 `671F98CE0E338CBF6CB860B7A553BB29FC6D81D778844F9C09273CC9F339F69C`；`gh3036-current-gui-app-report-ec57059.json` SHA-256 `2C730F3E7AAF287EC4F9BCC628FAB2022432F79C43DBEE887E46EA90FCB13FBA`。全程只使用虚拟回环，不以软件 PASS 作为产线放行；完整 GH3036 App 仍限 TCP 合成全流程夹具，GH3220 App 仍限离线状态机和原生 0B 离线夹具（完整计数零及 2C 未验）。禁止为软件收尾绕过这些固件和实物门禁。

### 放行条件

四路径均未完成真机签认。按 §6.3 仍需同一 DUT 与工装对照、实际链路与重连、每模式连续 30 轮、分阶段取消及磁盘失败、测量容差签认。双路合成负载结果见上节，最高实际速率、原生显示延迟及现场仪表盘开关对照仍需实测。软件演练结果不能用于生产放行。
