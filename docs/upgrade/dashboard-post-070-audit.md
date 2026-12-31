# Janus 仪表盘 v0.7.0 后续审计

审计基线为 `master` 的 `e5d631dff9ec03e77019bbe5fc5affd46e0153b3`。对照[原计划第 10、11 章](dashboard-workspace-plan.md)逐项核查该提交的源码、测试断言、[正式版说明](../releases/v0.7.0.md)及已入库记录。下方路径相对本文件，行号按该提交定位。后续改动请另记提交和复测结果，保留基线结论。

**审计范围**　本轮只做静态复核。没有运行 Cargo、创建窗口或访问设备。已提交的 Windows 正常 Release 窗口记录、GPUI 测试窗口、软件回环和历史压测分开引用。工作目录中的未跟踪交接稿、未提交的三端清单与本轮在途实现均不计入基线。

## 优先补齐的三个场景

| 顺序 | 基线行为与影响 | 后续通过条件 |
|---|---|---|
| 1　切板复验绑定 | [Workspace::open](../../crates/janus-ui/src/pages/dashboard/state.rs#L81) 在 A → B 时释放 Hub，回 A 后无法识别先前的准确来源。用户需要再次选源，旧视口和暂停状态也已清空。 | 只在同一进程内保存可复验的绑定意图。回到 A 逐槽核对 session、epoch、binding 代际、协议与 RX 路由。原连接仍有效才恢复，历史缺口可辨。仅重连 A 时 B 不受影响。同名、失效、重启和外部导入均不得凭名称自动绑定。 |
| 2　跨分区拖动 | [Drag::snap 与 drop_card](../../crates/janus-ui/src/pages/dashboard/canvas.rs#L47) 拒绝原区外落点。已有属性里的“所属分区”可移动，但拖标题不能直接移入另一区。 | 以滚动后的目标区域换算落点，预览期间两区原样，成功只记一次撤销。目标过滤、折叠、越界、失焦、Esc、宽度或修订变化均不留下半次移动。保留属性入口，并验证图内手势不会移卡。 |
| 3　单卡放大与还原 | [工具栏](../../crates/janus-ui/src/pages/dashboard/controls.rs) 只切换窗口全屏。[卡片渲染](../../crates/janus-ui/src/pages/dashboard/canvas.rs) 没有原地放大单卡的状态。进入 Plot 会生成独立快照。 | 原窗口复用同一卡和同一来源，保留缩放、选区、图例、暂停及滚动锚。返回时不改桌面几何、布局历史、侧栏或原全屏状态。验证按 Esc 先退出菜单或取消手势，再退出聚焦。 |

现有组件截图不能证明这三项通过。切板复验优先，因为它涉及来源归属。后两项可在同一手势回归中验证。

## 26 项核对

基线共 **11 项已实现、5 项有差异、4 项待完善、6 项待补证**。“已实现”表示有可定位的实现和对应断言或使用记录。“有差异”列出与设计或验收口径不同的实际行为。“待完善”指基线缺少用户操作路径。“待补证”表示已找到机制，但尚缺该项要求的完整对照。各行只取一个主要结论，不能用行数推算测试通过率。

### P0　入口与技术验证

| 任务 | 结论 | 基线依据与剩余范围 |
|---|---|---|
| 0.1 | 已实现 | [图标映射](../../crates/janus-ui/src/components/app_icon.rs)、[资源清单](../../assets/icons/tabler/manifest.json)与[双语动作白名单](../specs/ui-copy-whitelist.md)覆盖仪表盘入口。 |
| 0.2 | 已实现 | [路由](../../crates/janus-ui/src/pages/mod.rs#L104)与[外壳](../../crates/janus-ui/src/shell.rs#L350)分派独立页面和底栏。进入空板无需创建连接或打开 CSV。 |
| 0.3 | 已实现 | [首页入口](../../crates/janus-ui/src/pages/home.rs#L472)、[搜索](../../crates/janus-ui/src/shell/search.rs)、[导航契约](../../crates/janus-ui/tests/ui_contracts.rs)覆盖 11 项路由及双语名称。设置仍在固定项。 |
| 0.4 | 已实现 | [页面](../../crates/janus-ui/src/pages/dashboard.rs)按有效宽度切换双栏和单侧覆盖。[几何测试](../../crates/janus-ui/src/pages/dashboard/native.rs#L23)覆盖普通编辑双收起、开合、完成和双语切换。主动添加时打开数据源是单独入口。 |
| 0.5 | 待补证 | [水位检查](../../crates/janus-ui/src/pages/dashboard/state.rs#L64)独立观察协议与原始 RX，[趋势测试](../../crates/janus-ui/src/pages/plot/workspace/board.rs#L1241)处理重复时间与缺口。还需记录纯文本单帧唤醒、四轴临界宽度的字体实测和抽取前后对照。 |
| 0.6 | 有差异 | [画布](../../crates/janus-ui/src/pages/dashboard/canvas.rs)复用 Kit 的只读 GridLayoutState，关闭内置拖动、缩放与压紧，Janus 计算布局和提交。未见计划所列原生 Change/Select 完整事件顺序实测，不应将适配层测试算作 Kit 对拍。 |

### P1　布局、数据与文件

| 任务 | 结论 | 基线依据与剩余范围 |
|---|---|---|
| 1.1 | 有差异 | [布局算法](../../crates/janus-ui/src/pages/dashboard/layout.rs#L68)在碰撞下推后按列压紧。[打开与提交](../../crates/janus-ui/src/pages/dashboard/state.rs#L90)也会压紧，测试明确期望旧稀疏板紧凑打开。原稿“刻意保留空行”不能作为现行承诺。窄窗投影另测，不能借机改写桌面布局。 |
| 1.2 | 待完善 | [交互回归](../../crates/janus-ui/src/pages/dashboard/integration.rs#L339)验证图内拖动不记布局历史，标题和角柄各记一次。跨区直接拖放缺口见上表。 |
| 1.3 | 已实现 | [服务 Feed](../../crates/janus-services/src/app_service/protocol/dashboard.rs)复用有界记录、单调主机时间和路由游标。测试覆盖 RPC 分组、序号回绕、缺测断点、慢游标和独立重绑。 |
| 1.4 | 待补证 | [来源 Hub](../../crates/janus-ui/src/pages/dashboard/sources.rs)与[刷新节奏](../../crates/janus-ui/src/pages/dashboard/state.rs)按水位合并。[Query::trace](../../crates/janus-ui/src/pages/dashboard/query.rs#L76)仍会复制轨迹向量。需要同源 12 卡的取批次数、分配量和空闲唤醒计数。 |
| 1.5 | 待完善 | [来源面板](../../crates/janus-ui/src/pages/dashboard/controls.rs)使用连接、组和字段的逐级选择。暂停前已失效与暂停后才失效有[分别断言](../../crates/janus-ui/src/pages/dashboard/sources.rs#L576)。同进程切板后逐槽复验仍缺。 |
| 1.6 | 待完善 | [连接页](../../crates/janus-ui/src/pages/connect/terminal_toolbar.rs)可打开仪表盘，[协议快捷操作](../../crates/janus-ui/src/pages/dashboard/sources.rs#L403)复核目标再绑定到当前板，之后选字段。计划中的目标板和字段确认后一次添加、原标签关闭及设备分窗回调仍需核对。 |
| 1.7 | 已实现 | [分区查询](../../crates/janus-ui/src/pages/dashboard/query.rs)限制槽与组，过滤处保留断点。[统计](../../crates/janus-ui/src/pages/dashboard/widgets/stats.rs)与[组件无效值过滤](../../crates/janus-ui/src/pages/dashboard/invalid.rs)分离。原生 CSV 对照见下文。 |
| 1.8 | 已实现 | [v2 模型](../../crates/janus-ui/src/pages/dashboard/model.rs)用 UUID 和逻辑槽，限制每板 16 槽、32 区、64 卡。[解码](../../crates/janus-ui/src/pages/dashboard/storage.rs#L14)限制 512 KiB，检查对象格式和重复键。许可目录属于本地构建产物。 |
| 1.9 | 有差异 | [迁移测试](../../crates/janus-ui/src/pages/dashboard/storage.rs#L942)覆盖七类、8/12/24 跨度与 RPC 空 ID。有效但无卡的 v1 文档会被[显式拒绝](../../crates/janus-ui/src/pages/dashboard/storage.rs#L38)。需单独决定空模板是否允许，不应放宽损坏文件校验。 |
| 1.10 | 已实现 | [本地库与关闭保护](../../crates/janus-ui/src/pages/dashboard/storage.rs)包含自动保存、另存成功后换身份、锁与原文件比对、导出不覆盖、损坏邻板隔离。仍需把断电和磁盘写满演练与单元测试区分。 |

### P2　趋势与 Plot

| 任务 | 结论 | 基线依据与剩余范围 |
|---|---|---|
| 2.1 | 已实现 | [Plot 工作区](../../crates/janus-ui/src/pages/plot/workspace.rs#L3789)和[内存数据](../../crates/janus-ui/src/pages/plot/memory.rs)处理快照断点、窗口和投影。PNG 走同一快照投影分支。颜色已有[正式版调整](../releases/v0.7.0.md)，不承诺旧图逐像素相同。 |
| 2.2 | 有差异 | [趋势适配层](../../crates/janus-ui/src/pages/plot/workspace/board.rs)共享 Plot 绘制原语，但保留自己的 Camera、View 和交互历史。两套交互仍需同输入对比键盘、缩略轴和框选。 |
| 2.3 | 待补证 | [序列校验](../../crates/janus-ui/src/pages/dashboard/model.rs#L230)包含隐藏线在内最多四线，独立 Y 轴可显式分组。[图表测试](../../crates/janus-ui/src/pages/plot/workspace/board.rs#L1316)核对断点、精确读数与极值。12 卡逐个切焦点与快捷键归属尚缺原生记录。 |
| 2.4 | 已实现 | [快照构造和提交](../../crates/janus-ui/src/pages/plot/workspace/board.rs#L377)按相同 X 合并，错相拆标签。一次接纳或拒绝整批，最多 8 份、样本载荷 16 MiB。该上限不含整个进程内存。 |
| 2.5 | 待补证 | [搜索定位](../../crates/janus-ui/src/session_windows.rs#L256)复核目标窗口，[Plot 分窗](../../crates/janus-ui/src/pages/plot/workspace/detached.rs)承接现有标签。缺快照专属的分出、搜索命中、接回、关闭和迟到手势完整往返记录。 |

### P3　组件、权限与验收

| 任务 | 结论 | 基线依据与剩余范围 |
|---|---|---|
| 3.1 | 有差异 | [组件家族](../../crates/janus-ui/src/pages/dashboard/families.rs)已覆盖旧七类及灯组。[表格](../../crates/janus-ui/src/pages/dashboard/widgets/table.rs)及[同帧取样](../../crates/janus-ui/src/pages/dashboard/widgets/mod.rs)只构造最近 12 行，未提供可回看全部历史的虚拟长表。 |
| 3.2 | 已实现 | [参考与产测投影](../../crates/janus-ui/src/pages/protocols/reference.rs#L535)按功能开关和精确归属读取，[任务测试](../../crates/janus-ui/src/pages/protocols/factory_job.rs#L782)覆盖不同 owner。参考不判 PASS，导入模板不给予任务操作权限。 |
| 3.3 | 待完善 | 窗口全屏可用，单卡聚焦与退出还原缺口见上表。整板独立分窗按原计划为可选项，不计入这一轮阻塞。 |
| 3.4 | 待补证 | [回环程序](../../crates/janus-ui/src/pages/protocols/dashboard/soak.rs#L97)和[显式入口](../../scripts/test-dashboard-soak.ps1)区分无板、旧板、新板、四线、混合、扩展负载。历史长测与最终短测均有记录，仍缺同提交同机轮换的 A/B/C 对照。 |
| 3.5 | 待补证 | [正常窗口验收](dashboard-invalid-native-20261230.md#L64)与[双语帮助](../help/modules/dashboard.md)提供实际画面。六材质、双语切换有测试窗口几何检查，原生逐材质像素、高对比、分窗与非 Windows 桌面仍需逐项记录。 |

## 验收证据与复测次序

1. [正式窗口与 CSV 对照](dashboard-invalid-native-20261230.md#L64)使用 Windows 常规 Release 和外部 localhost 数据。22 卡、4 区画面，热力图过滤前后 36/18 条，原 CSV 保持 36 条、120 个字段。单灯与灯组独立保存和重绑另测。候选窗口程序哈希以 `E2FDFA7D` 开头，[嵌入最终帮助的程序](dashboard-invalid-native-20261230.md#L78)以 `AAB1A0A2` 开头，不能把前一程序的原生截图标作后一程序的重新实测。
2. [扩展负载 30 分钟](dashboard-expanded-soak-20261230.md#L16)的双路分别收到 180000 帧、5760000 字段，零错误和游标丢失。两路 P95 为 24.316 / 24.231 ms，P99 为 29.012 / 28.967 ms，共同最大值 968.724 ms 的原因未定。[最终 8 秒烟测](dashboard-invalid-native-20261230.md#L74)各 800 帧，P95 为 24.991 / 24.751 ms。两轮都按计划发送至首次覆盖该帧的 GPUI draw 返回计时，不能换算为 GPU FPS。
3. 闭合前三项后，先复跑布局、来源代际、快照和手势专项，再用普通 Release 与隔离的本机回环复核两种语言、宽窄窗、失焦、暂停及 CSV。保留同一版本 A 无板、B 旧双板、C 新双源 12 卡各 30 分钟的原始采样。按[原计划](dashboard-workspace-plan.md#L494)核对每路 P95 ≤ 50 ms、P99 ≤ 100 ms，单列相对 B 的延迟倍数、C−A 和 C−B 的 CPU 核数差、两个五分钟窗口的内存中位数。建议上限 C−B 为 0.25 核，现有扩展组不能替代这项对照。

## 扩展暂缓与边界

- [扩展路线图](dashboard-expansion-roadmap.md)的 P0/P1 与原计划同名阶段范围不同。[帮助中的 17 类](../help/modules/dashboard.md)按可选字段和模式组织。只读终端从来源添加，工程任务另受构建及 owner 限制。已落地的离线 GPS、XYZ、瀑布不抵扣上述基线缺口。
- 优先排在主路径之后的扩展有表格复制与 CSV、只读终端跳回连接、单卡多路 FFT、时间与样本轴切换和布局预设。[JSON Lines](../../crates/janus-protocols/src/json_lines/mod.rs)仍是单指针映射，[原生帧](../../crates/janus-protocols/src/waveform/native/mod.rs)派生支持 affine 和 diff。通用多字段 JSON、移动平均、明确单位换算和仅展示限幅需另定数据契约。
- 通用图像、脚本解析器、在线地图和整板分窗不在这三项补齐范围内。[解析器基准](dashboard-telemetry-benchmark-20261230.md)仅说明软件解帧与解码，不代表设备吞吐、录制速度或原生窗口帧率。本轮未验证真实硬件、跨平台桌面或签名发布链。

## 2026-12-31 01:38 本地修复与回归（正式版发布之后）

实现提交 `30b337b`（尚未发布）。本次承接限额中断的原 6.3 实现，完整复核并补齐：

- 同进程切板只保存逻辑槽及精确会话、代际、路由的运行时意图；返回时重建 Feed 并核验，旧连接、旧 schema 或重连不会自动继承。外部导入不继承运行时状态，另存分离身份；不把原始记录、会话 ID 或凭据写入模板。
- 跨分区标题拖动按照目标区域计算预览；移动只产生一次撤销记录，取消/折叠/筛选/修订失效不修改原板。单卡放大使用同一视图，不改变布局历史或图表范围、框选、隐藏图例。
- 协议快捷入口使用独立待确认意图，验证原标签、会话和代际，在目标板/分区/字段选择完成后一次提交。取消不变更板结构，失效原标签不得凭同名设备复活。
- 数据表虚拟滚动保持同帧多列精确对齐，最多 128 个近期记录。红灯：滚至 49~54 行时重复显示最新帧 150 而非 101；修正多字段逆序后的起始偏移。软件 TCP 夹具须先发送 JustFloat 同步帧尾，之后严格核对 150 帧、首/中/末窗口及越界。

本地日志：`target/dashboard-p1-check/post070-0120/dashboard-debug-final.log` 187 通过、6 忽略、0 失败（含 GPUI 交互测试窗）；`origin-debug-final.log` 1 通过；`ui-full-release-final.log` 1223 通过、20 忽略、0 失败（优化 Release 全 UI 库）。格式与 diff 检查通过。普通 Release 实际界面复测、A/B/C 同机比较、其余原计划补证尚待完成；不得把测试窗或软件数据当作物理测量或正式发布。

### 同一实现的正常 Release 实窗复核

普通默认 features、`JANUS_WITH_LUA=true` 编译成功，程序 99,782,656 B，SHA-256 `B97601966C3D30209A6042ABDDAE6B9FEEE62733F7D269C355DB57986ACD64F5`；既有 Lua Worker 1,192,448 B。隔离测试配置，正常 Windows Janus 窗口 (1026×721)，外部模拟 TCP 127.0.0.1:41412，32 通道 JustFloat，25 Hz，非内置 Mock、非实体硬件。实际 UI 截图逐项查看（本轮未另存 PNG）：

- 协议页添加 CH1 前取消：仍为空板，无逻辑槽、无撤销项。后来 B 板确认 CH10，一次添加 S1 与一个卡片成功，真实数值持续刷新，保存成功。
- A 板导入双区布局并显式绑定。当温度卡跨区移动到第 4 区时，原区只剩波形；一次撤销还原、重做再次移动。保存的 A JSON 确认 Temperature 和 Synchronized data grid 属于 section 4，Signal waveform 属于 section 1。
- 暂停时波形 CH1=-2.40416、CH2=0.989949，窗口 41.077–51.271s，单卡放大再还原保持两值、同一时间轴与暂停状态。放大数据表显示 seq2471..2458，向下滚动显示2452..2439，四列同帧值不重复最新行。
- A→B→A→B 时仍有效的原连接自动恢复，不要求再次选源；停放期间超出历史窗会标明丢帧。当前 B 断开后确实保留 CH10=98.9266 并标“已断开”，停放的 A 返回时显示未绑定、源失效，不复用过时值；**停放板只保留身份意图，不保留实际遥测快照**。
- 已正常断开软件 TCP、退出独立本地实例并停止本轮 Python 进程。模拟器本次实际发送 5786 帧（包含协议绑定前帧）；自动 CSV 两段 3125+1947=5072 个完整记录，162304 个有限字段，逐帧 CH1..CH32 顺序完全一致。未将绑定前帧计为解析丢失。验收日志及布局位于 `target/dashboard-p1-check/post070-0120/`，模拟器日志追加保留此前运行段。正式 v0.7.0 不变，未推送新版本。

## 2026-12-31 P0/P1 integrated regression (local post-release, not a release)

Implementation `cb63a3a` completes the P0/P1 code scope: bounded exact table copy/export; exact existing live terminal jump (recording origin cannot open a live terminal); independent four-lane FFT; 1–4-column section presets with one undo; Plot/dashboard keyboard and pointer alignment, record-sequence axis and snapshot tear-off/redock; native JSON multi-field pointers with bounded rolling mean and explicit transforms; display-only finite numeric bounds; typed, independent CSV recording replay; template save/conflict/partial-write recovery.

- Debug protocol 139 passed, service 426 passed (3 ignored), dashboard final 206 passed (6 ignored), Plot 204 passed (1 ignored); final replay 7/7. Full optimized UI `1246 passed; 0 failed; 20 ignored` from `target/dashboard-p1-check/post070-0256/ui-full-release-review-final.log`. Scoped formatting and diff checks pass. Existing global UI token checker has 22 historical hits, no new hits. The normal default-feature Release build and Lua Worker succeeded; `janus-ui.exe` 100724736 bytes, SHA256 `F3960F0895A662CD24F27C399DD75DED86146FAA13D393F74C4AF12F0C574608`. A separate explicit hidden native test fixture passed Plot/dashboard snapshot detach, search, restore and stale callback fencing; it is not the ordinary Release acceptance.
- Ordinary Windows Release, unmodified backend setting, isolated local profile, external localhost simulators 41520 (JustFloat 25 Hz x8) and 41521 (GH µProtocol F1/F2). Actual FFT peaks 1.5625 / 3.125 / 4.6875 / 6.25 Hz at 1.25 / 2.5 / 3.75 / 5 V. Display bounds 0, 42, 100; unclipped table/curves -25, 42, 125. Actual record-sequence axis, pause, terminal jump to existing 41520 (TX 0 B), and distinct group exports observed. Three native table exports each match 128 newest-first exact rows and source/group/ordinal oracle. Independent replay layout loaded a 512-row wide CSV with `TimeMs`, completed at 4x, exported rows 512..385 with exact values, and did not expose a raw terminal. Seek to row 200 restarted the recording generation; original live board restored independently. Source file SHA256 unchanged (`4F20F6A25163794FF192A7D3040A564219272A4546566302A81EF0175B5752FD`). Native 1/2/3/4-column presets and single undo verified. Test instance and external simulator stopped. Oracle files and logs in `target/dashboard-p1-check/post070-0256/visual-fixtures/`. Windows screenshots were visually inspected during the interaction, not saved as new PNGs; the six-material/high-contrast/narrow-window geometry regression is not a compositor screenshot acceptance.
- Optimized Workspace, Mixed and Expanded smoke tests all passed with 800 frames / 25600 fields per lane, zero errors, all respective fixture cards visibly checked. P95 Workspace 19.529/19.486 ms, Mixed 21.795/21.632 ms, Expanded 23.292/23.221 ms (GPUI harness, not GPU FPS). Prior 30-minute Workspace fixture failed because the last card was outside the visible test viewport; the fixture is fixed to preserve workload/card heights and assert all required cards visible before/after the run. That earlier run is not accepted. Same-code A/B/C 30-minute runs and resource thresholds remain pending; no push or release.

## 2026-12-31 独立复审与同提交性能对照

### 原计划 §11.1 的 30 分钟对照

基线 `f4c8468`。Windows 同机、同一优化测试程序配置、显式本机 TCP、两路各 100 Hz × 32 字段。A、B、C 均为 1920×1600，扩展组为 1920×3000。每组每路 180000 帧、5760000 字段，记录与字段计数一致，解析错误和附着后游标丢失均为 0。每路历史淘汰 179744 条。延迟为计划发送到覆盖该序号的 GPUI 测试绘制返回，含调度和发送抖动，不能据此推算原生帧率。CPU 为进程 CPU 时间与采样墙钟时间之比，包含夹具开销。内存增量为 25–30 分钟与 5–10 分钟中位数之差。

| 实际工作负载 | P95 双路 ms | P99 双路 ms | 最大 ms | 核数 | 私有增量 MiB | 工作集增量 MiB |
|---|---|---|---:|---:|---:|---:|
| A 无板 | 16.143 / 16.108 | 16.839 / 16.822 | 81.178 | 0.0286 | +0.070 | +3.928 |
| B 原协议双板 | 16.943 / 16.923 | 17.735 / 17.716 | 22.417 | 0.0735 | −0.049 | +3.770 |
| C Workspace 12 卡 | 19.615 / 19.580 | 21.534 / 21.494 | 37.102 | 0.2207 | −0.012 | +3.670 |
| Expanded 18 卡 | 23.909 / 23.843 | 28.478 / 28.436 | 465.794 | 0.4788 | −0.020 | +3.656 |

- C 使用 `dual_workspace_soak`，每源按 CH1/2/8/16/24/32 显示最新值、趋势、统计、表格、仪表、趋势。C/B 的 P95 为 1.158 / 1.157 倍，C−A 为 +0.1921 核，C−B 为 +0.1472 核。C 的 P95 ≤50 ms、P99 ≤100 ms、相对 B ≤2 倍、额外 CPU ≤0.25 核、私有和工作集增长分别 ≤8/16 MiB，全数满足。共绘制 110261 次，两路各合并 69970 / 69969 帧。私有中位 64.855→64.844 MiB，峰值 65.707 MiB；工作集中位 79.555→83.225 MiB，峰值 83.852 MiB。
- 原后台脚本把 `-Expanded` 写入 C 日志。该组替换六种基础卡，加入运动、频谱、多线趋势等，再为每路加入地图、三维轨迹和瀑布，使用不同视口和异步计算。测试本身通过，资源比较因较 B 多用 0.4053 核失败，最大延迟尖峰成因未测。按原计划单列，保留超预算事实，尚未测出各组件的独立 CPU 贡献。未放宽门槛。
- 只补跑缺失的 Workspace，沿用已通过的 A/B。先前未产出结果的 Workspace 及中断 B 均排除。原始目录在 `target/factory-checks/`，后缀依次为 `042323-949`、`052014-992`、`082835-110`、`055015-896`。对照文件为 `target/dashboard-p1-check/review-063/compare-workspace.txt`，原脚本失败留在 `post070-0256/compare-soak-final-verified.txt` 与 `soak-runner-status.txt`。以上长测先于下列修复。

### 修复前后同用例核验

以下日志均在 `target/dashboard-p1-check/review-063/`。修复前 `red-protocol.log` 三项失败、`red-recording.log` 一项失败、`red-ui.log` 四项失败。所列用例现均通过。

| 本地提交 | 复现与原因 | 复核 |
|---|---|---|
| `b22226b` | UI 依赖启用 serde_json 任意精度，1.25 和 275e-2 两帧被当作对象。正负 2⁵³ 之间的 1 在普通求和中丢失。 | 使用真实对象键和内部数字标记不同的访问路径，保留重复键拒绝。检查转义同名键、有限小数和试解均值 2。归一后补偿求和，三种排列均得 1/3。 |
| `58df852` | 异步快照在界面另取时钟，实测 X 为 −2.4205 / 37.5795 ms。两行文件允许定位第 3 行。 | 从本代 Feed 锚定原点，打开和定位分别为 0/40 ms 与 40 ms。预读目标后暂存至播放，校验末行、越界、重复定位和等待间隔。长 CSV 的防公式前缀按文件中的实际字段名匹配，旧格式歧义见双语帮助。 |
| `44bbcc1` | 回放空分区可误入编辑，旋转放大轨迹时一次 Esc 同时退出放大。 | 入口和回调均保护回放，停止后仍可编辑。完整外壳验证首次 Esc 取消旋转、第二次退出放大。 |

协议库默认与任意精度分别 142/142。服务首次受沙箱 Windows 错误 5 影响，授权本机重跑 429 通过、3 忽略。Debug UI 四项复现转绿，含仪表盘、绘图工作区与帮助目录的定向集 232 通过、6 忽略。格式和差异检查通过。UI 令牌脚本仍返回失败，按路径及表达式对照此前 22 条命中无新增。对上一轮普通实窗保存的四份表格再次独立核值，各 128 条，实时、两个 GH 组和回放均符合各自顺序和原始值，输入文件哈希未变。

### Windows 普通 Release 实窗

本地代码 `44bbcc1`，优化全特性 UI 库 1248 通过、0 失败、20 忽略。普通 Windows Release 的 SHA-256 为 `654E0681A9E7D48B81BA331DC7CA3607A2D4867FF176A31321352552F924ED4C`，Lua Worker 为 `04D16D00F1C03AB9146F958DE630897361029006AAB2001748AFD6C45EE7A7ED`。实窗 PID 77928，使用独立本地偏好和原布局副本，通过实际文件选择器打开 512 行外部软件宽表，TimeMs 毫秒、跳过 0 行、1×。没有连接真实设备。窗口已正常退出，退出码 0。

- 29 份原始 JPEG 及 `sha256.txt` 在 `target/dashboard-p1-check/review-063/screenshots/`。00 是加载配置，01–06 按顺序为纯色、Mica、Acrylic、Mica Alt、玻璃、透明，分别保留设置和仪表盘画面。01–03 有浅色中文，03 还有浅深英文，04 为深色英文，05 为深色中英，06 为深浅英文。透明组在独立空白背景上取证。截图只记录本机当前选择与可见合成效果，不证明所有驱动均采用同一原生提供程序。
- `01-solid-zh-2560.jpeg` 为 2560×1440 播放中，四路峰值依次为 1.5625、3.125、4.6875、6.25 Hz，幅值依次为 1.25、2.5、3.75、5 V。限幅读数为 0、42、100，表格同帧保留 −25、42、125。切换到设置再返回后回放持续推进，末帧序号 512。
- 07 是高对比深色中英与开关。08 使用 Windows 窗口大小菜单缩至最小值，含边框实抓 883×721、883×561。长英文标题省略，播放和定位工具仍可见，语言切换后用户命名未变。布局前后 SHA-256 均为 `25521BE30CC0CEF8B239E2E018664F9469B57806D27841E59B9C8A9ACEB96457`。
- 09 验证定位 512 后暂停于 511，旧显示已清空。播放后仅末行，频谱等待样本。定位 513 实际显示 Replay failed，停止后恢复未绑定和编辑入口。源文件仍为 `4F20F6A25163794FF192A7D3040A564219272A4546566302A81EF0175B5752FD`。
- 上述为抽样组合。没有改变系统 DPI、遍历每种材质和主题的笛卡尔积或采集 GPU 呈现计时。未新增 macOS、Linux 实窗或硬件验收。原计划的 Kit 事件对拍、全尺寸字体矩阵、整机掉电和各池分项开销没有据此补记通过。现行布局仍自动压紧，v1 空板仍拒绝，表格上限为 128 行。

### 18 卡扩展组复测（2026-12-31，Windows）

**扩展组的 CPU 仍超预算。** 在同机相同负载的两次 30 分钟测量中，进程均值从 0.4788 核降至 0.3365 核。以原 B 的 0.07349 核为参照，差值为 0.2630 核，高出 0.25 核上限 0.0130 核。旧 A/B 来自 `f4c8468`，新 Expanded 来自 `560b675`。这项跨版本比较不改写上面同版 12 卡对照结论，也不能单独确定每个补丁贡献的核数。

#### 定位与修改

- 45 秒诊断分开计时，预热 1150 轮后，每轮双路瀑布绘制约 0.64 ms，地图约 0.52 ms（包含底图裁剪约 0.22 ms），三维轨迹约 0.09 ms。计时是阶段墙钟时间，不能相加推算 CPU。日志为 `review-063/diagnostic-{expanded,mixed}-45s.log` 首行目录内的 `build.log`。
- `ce3df62` 仅在同一有效列内合并最终 RGB 相同的连续频点。65 个频点的单峰用例绘制 3 块，逐点核色，悬停仍保留原序列。GPS 以精确视口和包含原点的像素边界复用底图路径，每图层一项，超过 1024 个输入顶点继续完整绘制且不缓存。轨迹和主题色实时绘制。覆盖反经线、极小视口变化、移位、缩放、浅深切换和超限绕过缓存。
- 第二次诊断在 18 秒预热后按正反顺序每 4 秒临时略过一类卡片的内容绘制。完整轮次均值 5.550 ms，略过趋势图为 4.116 ms，略过表格为 4.605 ms。结果含布局和其他卡片的相互影响，仅用于排序。见 `review-063/meter3.log` 指向的 `build.log`。全部临时诊断修改已按原字节撤回，正式夹具和脚本与基线一致。
- `560b675` 将两层表格单元格容器合并到交互标签，移入后才拼接提示文字。GPUI 调试窗口依次点击小数、缺测、最大无符号整数，剪贴板依次为 1.23456789、1.23456789、18446744073709551615。该测试需要调试断言。未修改共用绘图、频谱周期、采样精度、绘制节奏、工作负载或门槛。趋势图剩余开销尚未细分到曲线、轴标签和图例。

#### 完整负载结果

使用原脚本 `-Release -Expanded`，1920×3000，双路本机 TCP 各 100 Hz × 32 字段。每路 180000 帧、5760000 字段、错误 0、历史淘汰 179744、画面合并 69556。主循环 110478 轮，根渲染 112488 次。两路频谱运行中各更新 6900 次，首次显示后最大落后 27 帧，结束时均从 179981 经 74 ms 追至 180000。

| 路 | P95 ms | P99 ms | 最大 ms | P95 相对旧 B |
|---|---:|---:|---:|---:|
| 0 | 21.211 | 22.793 | 29.814 | 1.252 倍 |
| 1 | 21.136 | 22.737 | 29.814 | 1.249 倍 |

1766 个进程样本跨 1799.934 秒，最长间隔 1.043 秒。5–10 至 25–30 分钟，私有中位数 77.395→77.434 MiB（+0.039），工作集中位数 105.748→109.477 MiB（+3.729）。独立复算核对两窗口和 CPU。夹具本身通过，比较脚本仅 CPU 返回 false，保留退出码 1。12 卡同一新版本只补跑 8 秒短测，每路 800 帧、0 错误，P95 为 18.928 / 18.772 ms。

原始目录为 `target/factory-checks/dashboard-release-expanded-30min-20261231-121630-318/`，入口和复算记录为 `target/dashboard-p1-check/review-063/after/` 下的 `base.txt`、`inputs.txt`、`workspace-smoke.log`、`final-soak-C.log`、`compare-expanded.txt`、`status.txt`。其中 C 是比较脚本的输入槽位，实际测试为 `dual_expanded_soak`。

组件与趋势图调试集 110 通过，新增点击用例单独通过。全特性 Release UI 库 1251 通过、0 失败、20 忽略。普通 Release 与 Worker 均构建成功，UI SHA-256 为 `79BAB434F740351518519A032C269D6AE147C70DA185E963B6004AA14E0E5753`，Worker 同上。对应日志在 `review-063/` 的 `grid-debug.log`、`grid-hit.log`、`perf-*-release.log` 和 `perf-release-sha.txt`。格式和差异检查通过，令牌脚本仍报原有 22 条，按路径和表达式无新增。上节 29 张原始截图哈希复核通过，版本仍为 `44bbcc1`，未将其计作这次绘制优化后的实窗验收。


### 趋势图追加性能诊断（2026-12-31 13:37，北京时间）

**18 卡 30 分钟 CPU 门槛仍未通过。** 以下均为同机 `dual_expanded_soak` 的 8 秒诊断或候选短测，不能替代正式长测，不改变上一节的 0.2630 核增量与超预算 0.0130 核结论。只对真实绘制调用分段计时，不改变数据、刷新频率、卡片、曲线精度或验收阈值；未修改正式夹具与脚本。

1. 在 `7e3aabc`（代码 `560b675`）之后先细分趋势图绘制：主图/概览画布累计每次曲线路径构建及绘制约 0.185 ms（最后 256 次约 0.215 ms），网格约 0.012 ms、孤立标记和选区约 0.002 ms；主图投影约 0.014 ms，坐标轴与图例布局创建约 0.037 ms/卡。这些是分段墙钟时间，不等于进程 CPU。两路各 800 帧、25,600 字段零错误，P95 21.712/21.670 ms。证据 `review-063/trend-phase-smoke.log`，原目录 `target/factory-checks/dashboard-release-expanded-smoke-20261231-130717-630/` 的 `build.log` 和 `resources.csv`。
2. 在产测修复提交 `ec57059` 后验证完全相同形状的路径缓存候选。仅 Dashboard 专用主图/概览、最多 4 条且每条最多 256 点，绝对边界、线宽及逐点坐标位模式、gap 完全一致才复用逻辑描边；颜色按原顺序分别绘制，绝不去重颜色或丢弃点。3 项定向、207 项 Plot（1 忽略）、185 项 Dashboard 回归通过。三轮同夹具短测每路 800 帧零错，P95 21.3–21.6 ms。去首资源样本 CPU 核分别为 0.329/0.393/0.380，3 秒预热后 0.364/0.387/0.371；原分段计时短测对应 0.359/0.365 核。候选直接复用已编译测试程序执行原 fixture，采样逻辑不变；由于原诊断带分段计时且候选三轮未显示稳定收益，不据此宣称改善。证据 `review-063/trend-cache-tests.log`、`trend-cache-pages-{plot,dashboard}.log`、`trend-cache-smoke{,-1,-2}.log`，原目录 `dashboard-direct-release-expanded-smoke-20261231-{132453-206,132513-672,132522-456}`。候选已撤回。
3. 验证无状态主图/概览精确投影共享候选：仅范围完全一致、自动纵轴且比例为 1、可见输入在两个桶预算内均无需压缩时共享投影。两项 oracle 回归逐点比对坐标、gap 和颜色，覆盖分组、隐藏、缺测及范围/固定轴/缩放/窄窗触发的非命中路径。以同一个 Release 测试二进制（仅临时 `cfg(test)` 开关，普通程序不含开关），按 A/B/B/A/A/B 交替测试，A 独立投影、B 共享投影；每轮两路各 800 帧零错，实际合格计数均为 768/768。去首资源样本 CPU 核 A 0.3550/0.3291/0.3293、B 0.3268/0.3574/0.3268；预热 3 秒后 A 0.3561/0.3330/0.3255、B 0.3255/0.3408/0.3294。预热后中位差约 -0.0036 核，均值差约 -0.0063 核；收益有限且短测噪声较大，不能作为 0.013 核缺口的证明。`review-063/projection-oracle-diagnostic.log`、`projection-ab-{1-A,2-B,3-B,4-A,5-A,6-B}.log`、`projection-ab-sha.txt` 保留原始结果及输入/二进制哈希。临时开关和候选均已撤回。
4. 最后分开逐条曲线路径构造（含 `PathBuilder::build`）和 `paint_path`。累计 7,936 条曲线平均分别 15.807 和 30.709 µs；最后 256 条差分约 18.057 与 35.569 µs，约 66% 在 `paint_path` 阶段。两路各 800 帧/25,600 字段零错误，P95 21.175/21.073 ms。证据 `review-063/stroke-build-paint-smoke.log`，原目录 `target/factory-checks/dashboard-release-expanded-smoke-20261231-133228-487/` 的 `build.log`；现场分段代码字节保存于 `review-063/stroke-build-paint-diagnostic-workspace.rs`，工作树已完整复原。

GPUI 0.3.0 的 `PathBuilder::build` 生成 tiny-skia 描边闭合轮廓，`Path` 仅保存逻辑曲线；公开 `Window::paint_path` 每次经 `PaintedPath::new` 调用内部 `Path::bin(scale_factor)` 并对内容掩码裁剪，应用层没有可安全复用分箱 tiles 的公开接口。持续 100 Hz 动态曲线大多不是前一帧的精确形状，不建议复制/修改 GPUI、降低数据精度、减少曲线或省略颜色绘制。两项候选均不入库；原始与候选、临时计时代码只保留在 `review-063/`，正式 Plot/Dashboard 源码逐字节复原，未重跑 30 分钟长测。

下一步候选须先证明单项收益：每个 Y 轴的 5 个刻度目前分别由槽容器、文本、标记三个元素构成，可为 Dashboard 单独评估省去槽容器而保持绝对几何、文本裁剪、浅深主题与普通 Plot 行为完全等价。四线双卡约 40 个中间容器，收益未证实，需真实截图核对刻度及标签位置并独立 A/B 测量；另一方向是等待 GPUI 提供可正确复用路径分箱的公开接口。当前 Dashboard 已按滚动边界与一行 overscan 仅构建可见 `tile`，18 卡测试全部可见，不通过改变可见性规避负载。

### Final same-SHA B / expanded C verification (2026-12-31, Windows)

The 30-minute B (1920×1600) and expanded C (18 cards, 1920×3000) ran serially using the same optimized test executable built from `ca7da17` (SHA-256 `2B4732ECAC3371B9E733AF84557AA9E25E160D99D1BE059B4BAAC380BE8D0031`). Source status was unchanged between start and end; two independent localhost TCP lanes each sent 180000 frames and 5760000 fields in each case at 100 Hz × 32 fields, with zero errors. Both resource windows span approximately 1799 seconds and contain 1765 samples each.

| Case | CPU cores | P95 lane 0/1 (ms) | P99 lane 0/1 (ms) | Private growth (MiB) | Working set growth (MiB) |
|---|---:|---:|---:|---:|---:|
| B | 0.066827 | 16.906 / 16.890 | 17.639 / 17.626 | +0.035 | +3.773 |
| Expanded C | 0.333067 | 21.194 / 21.114 | 22.787 / 22.731 | +0.469 | +4.197 |

CPU delta **+0.266240 cores exceeds the unchanged +0.25 core gate by 0.016240**; latency, C/B P95 (1.254/1.250), private and working-set growth pass. The isolated C maximum was 684.764 ms; the precise cause was not established and it is retained, not discounted. The comparison script exited 1. This is not expanded acceptance; the original 12-card same-SHA A/B/C historical result still passed. Do not substitute the 18-card comparison for it, repeat to seek favorable measurements, reduce workload, or relax thresholds.

Evidence: `target/dashboard-p1-check/review-063/final-same-sha-ca7da17/` (status.txt, inputs.txt, test-exe.txt, final-soak-B.log, final-soak-C.log, compare-final.txt, compare-b-expanded.py) and actual per-lane/resource data in `target/factory-checks/dashboard-direct-release-30min-20261231-134249-817/` and `target/factory-checks/dashboard-direct-release-expanded-30min-20261231-141250-477/`. The trend profiling above gives candidate costs but does not establish a single responsible CPU cause.

#### Normal Release targeted native visual verification (15:09 local)

Both standard `cargo build --locked --release -p janus-ui --bin janus-ui` and `cargo build --locked --release -p janus-automation-lua --features worker --bin janus-automation-lua` succeeded. UI 100461568 bytes, SHA-256 `F466294EA5D147E7E0BB215494CD6934AF81FECB5D5E848E515D7E9AD5146672`; Worker 1192448 bytes, SHA-256 `04D16D00F1C03AB9146F958DE630897361029006AAB2001748AFD6C45EE7A7ED`. Five existing UI compile warnings. The normal executable was launched without mock or factory-engineering flags using an isolated copy of the earlier test profile, and imported the portable 22-card gallery template through the actual file picker. The selected ordinary TCP client was explicitly 127.0.0.1:41412; JustFloat/1 and single logical slot were bound in the actual GUI. The external Python fixture independently verified 32 synthetic channels, 25 Hz, exact wire shape and FFT bins (1.5625 and 4.6875 Hz); it sent 4331 frames before the test connection closed. Only simulated data was recorded, and automatic CSV recording was stopped immediately in the isolated prior test data directory. No physical data, device write or internet map service was involved.

Four original window captures (2560×1440, solid light high-contrast Chinese UI), hashes in `current-screenshot-sha256.txt`:

- `waveform-waterfall-current.jpeg`: two visibly distinct colors and independent fixed legends, main and overview waveform traces both populated; FFT shows the expected dominant 1.5625 Hz and 2.6 V; waterfall is still filling.
- `waterfall-full-history-current.jpeg`: full 16-second spectral history with both stationary frequency bands and amplitude color scale; successive spectral snapshots advance from #1830 to #2539.
- `gps-table-current.jpeg`: real Natural Earth 1:50m offline coast boundary, 128-point synthetic track and XYZ 128/128; synchronized four-field data table with newest-first exact sequence and changing raw data.
- `table-paused-scroll-current.jpeg`: actual GUI Pause freezes map/data; scrolling inside its virtualized grid changes the top visible sequence from 2920 to 2910, with descending distinct sequences instead of redrawing the newest row at a different scroll offset. This is a visual regression check, not an independent full numerical CSV export oracle.

All four captures, fixture files and build logs are under `target/dashboard-p1-check/review-063/final-same-sha-ca7da17/`, built on the same code as the final comparison. The only test Janus process exited, simulator disconnected and was stopped, and the exact loopback listener was confirmed released. The previously captured 29 cross-material images remain historical, not current SHA coverage. The expanded CPU gate is still red; actual Linux/macOS hardware and GPU FPS remain unverified. No publication.

### Waterfall exact palette cache diagnostic (2026-12-31 16:01 local)

The expanded C progress log has its strongest sampled draw disruption around 1515–1525 s: the 1520334 ms sample advanced only 269 draws in 5325 ms (typically about 306 per five seconds) and both latest checked-frame latencies were 44764 us. The following interval recorded 277 draws / 4668 ms and caught up. At 1519626–1520647 ms the corresponding resource samples showed 265 CPU ms / 1021 wall ms and the next interval 532 / 1067; no sustained CPU saturation was captured. These are coarse samples, not the timestamp of the actual 684.764 ms maximum; a common scheduling/UI/host stall is compatible with them, but its cause is not established. The historical threshold failure stays recorded.

A new candidate cached only the exact merged palette runs of immutable waterfall history (`Rc<VecDeque<Column>>` identity, `max.to_bits()`, exact accent/soft-accent colors), with copy-on-write invalidation on each accepted snapshot and one bounded cache (64 columns, at most 65 runs each). It preserved the former f64 normalization/rounding and mixed RGB results, actual time intervals/error stripes, current geometry and pixel edges for each repaint, and exact hover values. A same-binary test-only A/B switch retained the former uncached path; the new oracle compared exact `(Bounds, shade)` results for both geometries and themes, stale/new/max/config changes, gaps, zero and bounded eviction. Five waterfall tests and 186 dashboard tests passed. Source SHA before diagnostic was `c54c865`; test executable SHA-256 `DC33221553D05B2DB122A27C8282019A39F4E005E122BCABFC64DB19D65BB130` (diagnostic only, not the prior formal test binary).

Eight serial Expanded smoke comparisons used the same fixture and executable (A=old, B=cache, ABBAABBA); both lanes each delivered 800 frames/25600 fields, zero errors on every run. Mean process CPU cores from first/last resource samples: A 0.3449/0.3329/0.3309/0.3112; B 0.3409/0.3196/0.3155/0.3418. Group medians 0.3319 vs 0.33025 (only 0.00165 lower). Using first sample after 3 s, A 0.3457/0.3433/0.3432/0.3281; B 0.3433/0.3247/0.3374/0.3465; group medians 0.34325 vs 0.34035 (only 0.0029 lower). One matched pair regressed by 0.0306 cores overall, so no reliable margin against the required additional 0.01624 core reduction. P95 roughly 20.8–21.5 ms and no functional regression, but not a full performance pass.

The candidate and diagnostic flag were fully reverted; no production source change or formal repeat. Evidence and the withdrawn source/diff stay in `target/dashboard-p1-check/review-063/waterfall-palette/` (`sha.txt`, `tests.log`, `dashboard-tests.log`, `ab-*.log`, `summary.txt`, `run-diagnostic.ps1`, `waterfall-diagnostic-candidate.rs`, `candidate.diff`). Each AB log names its original resource/result directory. The temporary executable replaced the previous test executable at the same Cargo target path; do not mistake its hash for the formal run. The normal Release/Worker binaries were not rebuilt or changed. No publication.