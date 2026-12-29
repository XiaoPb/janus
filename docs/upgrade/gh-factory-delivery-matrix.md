# GH3036 与 GH3220 产测交付矩阵

按[实施计划](janus-gh3036-parity-dashboard-plan.md#62-按依赖排列的任务清单) §6.2、§9.2、§9.3 以 db2ed1f 为基线，补入 2026-12-29 的增量验证。每行列出代表性用例，链接指向测试所在源码。具体命令、支持范围和保留限制见[接口核查](gh-factory-interface-audit.md)的 GH3036 14 项及 GH3220 36 项。

[执行手册](48-gh-factory.md#本轮软件验证范围)记录 Windows f26c5e5 的协议 124、服务 361、工具 102、工程 UI 992 项通过，合计 1579 项，零失败，另忽略 14 项。默认 Release 和工程开发构建成功。基线未重复全量执行。新增定向测试单列，不与基线相加。虚拟串口、TCP、离屏事件和离线样本均属软件证据。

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
|J32-3|[`preflight_requires_matching_complete_tables_and_disabled_uid`、`batches_are_frozen_and_rejection_stops_before_mode`](../../crates/janus-services/src/factory_app3220/tests.rs)|MCU 不读 INI。App 离线预检与拆批，1A 回显、A1 端序和读回待确认。手工 A1 固定大端。|
|J32-4|[`uid_retries_once_and_late_environment_confirmation_is_rejected`、`idle_and_publication_deadlines_do_not_slide`、`rejected_start_exits_but_lost_exit_does_not_claim_recovery`](../../crates/janus-services/src/factory_mpt.rs)|全零 UID 仅重试一次，未发布有期限，退出丢应答不宣称恢复。|
|J32-5|[`function_zero_capture_is_only_published_after_stop`、`capture_deadline_cancel_and_failed_cleanup_preserve_cause`](../../crates/janus-services/src/factory_app3220/tests.rs)|离线只收功能 0，停采后发布。要求 UID 的项目拒绝执行。在线采集和物理校准未验收。|
|J32-6|[`mpt_threshold_failure_retains_zeros_and_unreported_channels`、`daily_projection_preserves_width_and_rotates_by_day_project_and_origin`](../../crates/janus-services/src/app_service/factory_jobs/engineering_csv.rs)|保留 MPT 计数、错误、采样时长和未上报空列。完整 App 在线报告及任务页待接入。|
|J32-7|[`selected_csv_is_only_finished_after_the_real_writer_publishes`、`reconnect_cannot_send_old_stop_or_consume_old_request`](../../crates/janus-services/src/gh3220_capture.rs)|组合启停仅离线，单独录制可用。统计与偏好为本机操作。36 项差异见接口核查，14、2B、1A 禁止主动查询，2C 仅接收。|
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
|GH3220 App|[计算](../../crates/janus-tools/src/factory/compute.rs) `raw_0b_function_zero_window_calibration_and_truncation` 与 J32-3、J32-5 离线夹具。|1A 无回显证据、A1 端序与读回、AGC 和停采复位。在线编排保持关闭。|

### 联合验收

[双芯片 TCP 集成测试](../../crates/janus-services/src/app_service/factory_jobs/dual_chip.rs)与[执行时序](48-gh-factory.md#同名项目并行单侧取消与复测)使用合成协议对端。两路采用独立动态端口，不复用同一虚拟串口。

|检查点|证据与结论|
|---|---|
|同屏任务归属|[two_factory_panels_keep_their_own_tasks](../../crates/janus-ui/src/pages/protocols/factory_job.rs) 用 GPUI 测试宿主在 1200 × 900 离屏窗口绘制两张真实产测面板，检查边界不重叠、切换标签仍按各自 owner 取任务。两者均为 station 项目。选中 GH3036 时通过服务取消 GH3220，前者仍运行，后者显示 CANCEL。正式页面按标签切换，此测试未操作原生双设备窗口或点击真实确认按钮。|
|同名项目、同名字段、取消和归档|`same_project_parallel_cancel_capture_retry_and_archive` 同时启动 job，分别核对 GH3220 和 GH3036 的 Frame 数据组。前者在第五项后取消，后者完成初始化与 UID 后的 CSV 持续录制。暂停时保留 1 条显示，恢复后 3 条，入队、写入、同步均为 3。复测拒绝旧确认和取消。三轮 JSON 逐字节读回，日表文件名含芯片，行内 archive_id 不跨芯片。|
|同地址重连、只录已有采样|`reconnect_same_endpoint_ignores_old_enter_ack_and_keeps_external_stream_running` 在新一轮 10 等待中通过服务事件入口注入旧连接与绑定前成功 ACK，新连接的真实 TCP 拒绝应答生效。再建连接，录制前、中、后各收一条 0B，只同步中间一条，对端未收到命令。没有开放 10/0C 自动组合调度。|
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

### 放行条件

四路径均未完成真机签认。按 §6.3 仍需同一 DUT 与工装对照、实际链路与重连、每模式连续 30 轮、分阶段取消及磁盘失败、测量容差签认。显示性能待测双路各 100 Hz、各 32 通道、12 个组件连续 30 分钟的资源、丢帧和 P95 延迟。软件演练结果不能用于生产放行。
