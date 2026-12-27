# Janus GH3036 与 GH3220 产测、命令对齐与可组合仪表盘实施方案

2026-12-27 · 调研基线为 ComBridge `master@1e49bcb` 和 Janus `master@4e4d60b`。本文记录源码核查、定向测试和拟议实现。尚未连接设备，也未变更 Janus 代码。

## 1. 双芯片决策摘要

第 2–4 节核对 GH3036，第 5–6 节描述通用显示与 GH3036 实施，第 7 节记录首轮测试。**[第 8 节核对 GH3220](#8-gh3220-命令与真机产测对齐)，[第 9 节给出双芯片联合实施与验收顺序](#9-双芯片联合实施与验收)。**

| 问题 | 当前结论 | 对交付的影响 |
|---|---|---|
| 能否直接换 Janus 做 GH3036 产测？ | **不能**。Janus 的 GH3036 有单次 FS/FG。工具箱只有 GH3220 合成夹具演练，未发现 GH3036 真机任务执行器。 | 继续用 ComBridge 放行产品，先让 Janus 并行比对同一批样本。 |
| 能否直接换 Janus 做 GH3220 产测？ | **不能**。协议页提供 6 个真机 MPT 单步操作，工具箱提供独立的合成演练。缺少完整在线任务，初始化、停止确认与结果校验存在实质差异。 | 先修正 MPT 契约并验证 A1 字节序，再分别验收 MCU 和 App。 |
| GH3036 命令是否全部对齐？ | ComBridge 实际分派 14 个短命令。Janus 的协议页和 Lua 有 9 个对应入口，其中多个缩小了参数范围。B、P、M、TS、TM 共 5 个未开放。 | 产测首先缺工作模式 M、S 全停和自动配置事务。仅补齐 5 个按钮仍无法跑产测。 |
| 能否自由组合显示？ | 可以。Janus 已能解出算法、标志、AGC，但 GH3036 实时历史投影只输出 RAW、IPD、加速度。 | 先保留功能身份和原始字段，再做通用组件。产测与绘制共用解码结果，各自独立消费。 |

**建议里程碑**：第一版提供只读仪表盘与产测回放，第二版让 MCU 真机在工程模式试跑，第三版补 App 计算、结果归档、MCU 与 App 两种模式的固件验收。未通过 App 分支前，遇到不支持 MCU 的设备应停止并提示，不得显示完整兼容。

## 2. 核查方法与证据索引

下文 C 相对 `E:/Code/CPP/combridge-rust`，J 相对 `E:/Code/Rust/janus/crates`。行号按上述版本。先核对真正执行的分支，再对照表单、类型化请求、返回匹配和运行测试。入口可达仅代表源码存在对应路径，不保证指定固件或传输链路已验证。

| 证据 | 可复查位置 |
|---|---|
| C1 命令 | `src-tauri/src/gh3036/types.rs:252,503`、`manager.rs:1305–1318,1345–1655`（同目录）、`libs/protocol_rust/gh-rpc/src/commands.rs:7–53` |
| C2 执行 | `src-tauri/src/gh3036/factory_test.rs` 的 821、1001、1139、1278、1400、1426、1526、1583、1664、1769、1829、1956、2756、2812 行。四项测量实际走 run_hardware_test，勿据 2201 行起的旧分项函数推断固定时序。 |
| C3 数据与判定 | `src-tauri/src/gh3036/{factory_compute,efuse,threshold_config,config_loader}.rs`、`src-tauri/src/factory/threshold.rs`、`src-tauri/src/gh3036/manager.rs:1010` |
| C4 应用 | `src-tauri/src/commands/gh3036.rs`、`src/pages/Gh3036/useGh3036FactoryAdapter.ts`、`src-tauri/src/mcp/server.rs:2536` |
| J1 声明与编码 | `janus-protocols/src/gh_rpc/schema.yaml`、`janus-protocols/src/capabilities/{mod.rs:111,rpc_operations.rs:8,112,149}`、`janus-protocols/src/function_mask.rs:72` |
| J2 实际入口 | `janus-ui/src/pages/protocols/{rpc_form.rs:11–116,schema_form.rs:228–272}`、`janus-services/src/lua_protocol.rs:174,257,289–297`、`janus-services/src/app_service/protocol/transactions.rs:444,555–615,818` |
| J3 产测 | `janus-tools/src/factory.rs:17–29,338,445`、`janus-services/src/factory_files.rs`、`janus-ui/src/pages/tools/factory.rs`、`janus-ui/src/mcp_factory.rs`，以及 Janus 的 `docs/help/modules/factory.md` |
| J4 显示 | `janus-protocols/src/gh_rpc/{samples.rs:5–29,projection.rs}`、`janus-services/src/app_service/{binding.rs:11,protocol.rs:131,187,347–381,498}`、`janus-ui/src/pages/plot/workspace/{hardware.rs:527,source_devices.rs:19,functions.rs:389}` |

## 3. GH3036 真机流程逐步对比

下表为 C2/C3 的运行路径。Janus 的 `factory_job` 标记 unavailable，`factory_files / thresholds / evaluation` 标记 local。工具箱实际只接受 gh3220、gh-uprotocol 和 synthetic 夹具。两边有同名步骤，J3 的 JSON 计划与模拟读数无法替代真机操作。

| 阶段 | ComBridge 的动作与分支 | Janus 现状及所需工作 |
|---|---|---|
| 启动前 | 禁止重复启动。校验目录唯一 factory_config_*.yaml，按启用项找文件名含对应测试名、扩展为 ini 或以 config 结尾的配置，重名报错。 | 缺 GH3036 目录导入、项目/芯片、通道规则、配置预检和运行快照。gh3036.yaml 是协议投影配置，不能当工厂阈值文件。 |
| Prepare | M 2 → 等 100 ms → S(0,1) 全停。 | WorkMode 有编码，界面未开放。Switch 拒绝零掩码，连准备阶段都无法照原路径执行。 |
| ChipInit | FS 01 成功后等 500 ms，FG 01 返回非空 u16 时锁定 MCU，首值 1 表示初始化成功。非空但状态失败仍是 MCU。FS 失败或 FG 失败/无有效通道走 App，W(0020,2919) 后 R(0020) 比对，地址和值为十六进制。 | 已能单发 FS/FG/W/R，缺分支锁定和读回校验。探测失败需区分固件不支持、错误包、链路丢失。不能把断线当作允许继续写寄存器的证据。 |
| UUID | MCU 走 FS 02 → 100 ms → FG 02。App 仅对 GH3036/GH3038 前缀走 eFuse 读序列。原始非空且非全零为读到，归一到 32 字节，分别看两个 16 字节段非零情况交给通道判定。 | 缺 eFuse 控制、轮询、恢复和双通道评估。需覆盖短占位返回、全零、单半有效、完整 16 个 u16，区分读到与判定通过。 |
| 四项测量 | 依次 base_noise 04、ppg_noise 08、lpctr 10、lplctr 20（模式均十六进制），按 enabled 执行；初始化和 UUID 不受这四项开关控制。 | 六个 FS/FG 模式都可选，未串联测量、环境切换和判定。 |
| MCU 单项 | 加载寄存器表 → FS 对应模式 → 100 ms → D0/L/D1 → S(0x40,0) → 采集默认 3000 ms（可由 compute.timeout_ms 覆盖）→ S(0x40,1) → 1000 ms → FG 同模式。失败保留失败通道，不中途切 App。 | 已具备分批事务与非零 TEST1 开停。缺自动调度、时限、结果长度/通道映射和失败保留。 |
| App 单项 | 不发该项 FS/FG。D0/L/D1 后先挂 TEST1 收集器再启动，达到条件或超时后停采，用本项帧计算。 | 必须在 RpcSample 投影前收集，不能从波形反算。缺算法、校准和有效性检测。 |
| 环境确认 | 只要启用 LPLCTR，就在它之前等待人工继续，即使 LPCTR 关闭。 | 离线工具有同类交互。真机确认必须绑定当前任务、步骤和会话，取消后旧确认失效。 |
| 判定与结束 | channel_rules 首个匹配优先，回退 global_threshold。支持 lt/le/gt/ge/eq/ne/range/present。阈值失败按 fail_action 停止或继续，硬错误退出步骤循环。正常收尾 S(0,1) → 100 ms → M 0，按项目输出 factory_芯片_项目_日期.csv。 | 缺真机收尾、分项证据、复测记录和兼容 CSV。普通采样 CSV 无法代替产测结果。 |

**兼容时应显式处理的差异**

- C2 的 stop_test 清除 running，而收尾块要求 running 为真，人工停止可能绕过清理。Janus 应让停止、超时和窗口关闭进入同一清理路径，单列清理结果。已断线或配置传输状态不确定时不盲发命令，标记需人工复位/重连。
- C2 的初始化回退忽略 W 返回再看 R；建议 Janus 保留写错误并拒绝据旧寄存器值报通过。将这项和断线禁止回退列为有意差异，真机验收时单独签认。
- C3 噪声默认 100 Hz、跳过 200、至少 100、要求尾段连续；CTR 跳过 0、至少 100、默认不强制连续。App 默认超时 10 秒。移植按帧计数与时间戳去重、u32 回绕、七阶高通与总体标准差、ADC 换算、IPD 优先及正增益回退、AGC/LED 电流选择。无有效分母、缺通道或样本不足保留无效原因，不补零。

## 4. GH3036 的 14 个命令逐项核对

范围为 C1 的 get_rpc_commands 与 execute_rpc 交集。J1 的目录登记、编码能力、J2 的界面/Lua 入口分层统计。下表“有”指存在对应的类型化操作，需真实硬件服务、已打开且未过期的 gh-rpc 绑定、匹配的 profile 和合法事务状态。未逐一操作 GUI 或向设备发包。

| C 短名 | 线协议键 | Janus 入口 | 边界、缺项与验收重点 |
|---|---|---|---|
| V | GH3X_GetVersion | 有，部分 | 表单对 preview 的 version 特放行。支持 1、3–10，回复为 1–150 字节无符号数组。缺 32–36 的 HR、HRV、SpO₂、ADT、NADT 算法版本和旧版批量读取体验。 |
| W | GH3X_RegsWriteCmd | 有，部分 | C 可多对，J 仅一对，地址小于 0xFFFE。多对原子性需固件确认，不能以 L 替代普通 W。 |
| R | GH3X_RegsReadCmd | 有，受限 | J 表单长度 1–200，要求返回同长度 u16 数组。验证范围末端、越界、短包。 |
| B | GH3X_RegBitFieldWriteCmd | 无 | 有 BitWrite 编码，表单 unavailable，Lua 未开放。校验 lsb、msb 和位宽，写后回读。 |
| C | GH3X_ChipCtrl | 有，受限 | 仅 0xC0、0xC2–0xC4。保留白名单，逐固件核对其余控制码。 |
| D | download_config | 有 | Begin/End 两个阶段，空批不能结束。中断后若状态不确定需重连。 |
| L | GH3X_RegsListWriteCmd | 有，受限 | 只在 D 事务内，每批 1–50 对，总计 ≤300 对，每批需独立成功响应。缺兼容配置文件自动拆批。 |
| S | GH3X_SwFunctionCmd | 有，部分 | on 映射为 0，off 为 1。TEST1 位 6 可用。掩码必须非零且只含已知位，旧版 S(0,1) 不可用。 |
| P | gh_low_power_cmd | 无 | 有 LowPower 编码，未开放。此操作不期待回复，不应伪造设备确认。 |
| M | GHSetWorkModeCmd | 无 | WorkMode 可编码 0–2，缺表单和 Lua 操作。首先用受控任务路径接入 2/0。 |
| TS | gh_timestamp_set | 无 | 目录有键，GhRpcCommand 缺变体，需实现 u32、单位校验和匹配响应。 |
| TM | gh_time_set | 无 | 同上，另有 i8 小时偏移。日期选择器不代表可发送。测试负偏移、夏令时和无法用整小时表示的时区。 |
| FS | F_SetMode | 有 | 允许 1/2/4/8/16/32 十进制，等待匹配的安全 SEND 返回。响应成功只代表本次命令完成。 |
| FG | F_GetMode | 有 | 同六种模式，CALL 仅接受 1–20 个 u16。需追加每项语义校验、错误归因和超长结果策略。 |

### 不计入 14 个命令的功能

- Janus 另有 get_chip_link_status，当前 kind=0。批量位域 GH3X_RegsBitFieldWriteCmd 在底层常量中存在，C1 没有相应短命令。G、Event、F、FW 在 J1 属接收行。需分别验证样本、事件与不透明数据，不把接收行计作发送能力。
- C4 包含通道配置、发送/订阅、CSV 配置与换文件、配置加载下载、阈值生成/读写/校验、状态/继续/停止、结果查询、HR/HRV/SpO₂ 参考值注入清空及心率参考监视。Janus 已有绑定、录制与类型化操作，可复用基础能力。未找到 GH3036 专用参考监视、阈值编辑器、真机结果服务与旧接口一一等价的实现。建议把参考源及 CSV 对时作为单独验收项。
- C4 的 MCP 可管理 GH3036 任务。J2 有专用链路状态查询，J3 的 MCP 工厂路径使用合成夹具。界面、Lua、MCP 分别验收；先做只读进度和结果，再授权启动与确认。不能用原始发包绕开事务限制。

## 5. 可自由组合的显示方案

### 5.1 原因与数据路径

J4 的 gh_rpc::Sample 已有 id、frame_cnt、timestamp、slot_cfg、rawdata、ipd_pa、gs、flags、algo、agc_info。History::event 的 RpcSample 分支用 id 决定字段排序，随后仅把 Sample::fields() 的 rawdata[i]、ipd_pa[i]、acc[0..2] 写进普通记录。**同一路由多功能交替上报时，不能从字段名推回功能身份。** CSV 投影能访问更多原始值。现有 GhFrame、gh_groups、gh_records 服务的是另一个 GhSample 分支，其 u8 帧号无法代替 GH3036 的 u32 帧计数。

建议继续使用 Janus 的 Rust 服务与 GPUI 界面。下图中方括号表示新增部分。

```text
设备 → 现有解码 → StructuredEvent::RpcSample
                  ├─ 现有 CSV 投影与录制
                  ├─ [活动任务独占的 TEST1 收集器] → [测量、判定、报告]
                  └─ History::event → [含 RPC 身份的记录] → protocol_snapshot(after)
普通协议 Record / Line ────────────────────────────────┘       ↓
typed_status / 诊断 / [任务进度] ──────────────────→ [共享只读视图] → 多个组件
```

1. **在服务层保留身份。** 给 ProtocolRecord 增加可选 RPC 上下文，保留功能 ID、帧计数、原始设备时间、槽配置、格式版本，扩展记录内存计费。已有数值列与顺序保持不变。算法、flags 和 AGC 作为按需可选字段，保留整数精度与位宽。区分原始 AGC 字对和用于 CSV 的重打包值。缺 ID 归入未知组，禁止沿用上帧 ID。
2. **一次读，多处显示。** 复用 source_devices.rs 的来源选择。按 SessionKey + StreamBinding（含 generation）+ route 建一个读取游标，以协议、功能 ID、格式版本、字段路径路由到组件。每轮只取一次增量，组件共享最新值、定长窗口、事件队列。多设备可同屏，每条曲线和每个组件显式标记来源，不隐式对齐不同设备时钟。
3. **分开处理不同类型。** 普通协议读 fields/text，GH3036 读 RPC 上下文，GH3220 复用 GhGroup。Reply 在当前历史只累计计数，命令响应从事务状态读取；如需事件时间线，另加有界事件队列，按序号去重并记录丢弃量。禁止把回复画成采样点。
4. **测量与显示隔离。** 产测直接消费所属会话当前步骤的原始 TEST1，保留原始时间、帧序和有效性。采集器容量由经校验的计划限定，溢出显式失败。界面可降帧、暂停、关闭；不得影响收样、判定或录制。dropped、断线、过期值、缺测分别显示，趋势遇断点断线。
5. **字段语义由配置给出。** 字段目录包含稳定 ID、类型、单位、比例、枚举、有效标志、可选位定义与适用固件。未确认 algo 下标与真实指标的映射时显示原始名称，不直接标为心率或血氧。设备时间保留原值，过期判断用单调时钟，绝对时间遵守 Janus 显示偏好。

### 5.2 用户如何搭建页面

在协议页“查看波形”旁增加“添加到仪表盘”，也允许从波形工作区新建空白页。打开编辑模式后，从字段树拖入或点选字段，选择兼容组件，右侧编辑标题、单位、精度、颜色、范围、阈值和时间窗。可复制组件、换源、多选移动、拖拽缩放、撤销、锁定、另存模板、导入导出和恢复默认。建议 12 列吸附网格，窄窗口按阅读顺序折行，运行模式禁止误拖。首版只读，产测开始、继续、停止留在受控任务栏。

| 组件 | 输入与显示规则 | 建议批次 |
|---|---|---|
| 波形、迷你趋势 | 数值序列，多通道叠加或分组。复用现有绘图能力和完整波形页跳转。 | 首版 |
| 数值卡、文本卡 | 最新有效值、单位、时间、过期标记。支持协议字符串和版本回复。 | 首版 |
| 状态灯、位域表 | bool、枚举、整数位。未知显示灰色并带文字，保留原始十六进制值。 | 首版 |
| 通道表、条形图 | RAW/IPD/算法数组逐通道展示，显式显示缺列；测量完成后可叠加上下限和结果。 | 首版先表格 |
| 统计卡、仪表、热力图 | 有界窗口内 min/max/平均/标准差、量程、通道分布，显示窗口及有效数。 | 第二版 |
| 事件列表、产测步骤、结果矩阵 | 错误、应答、等待环境、每项各通道值与阈值。判定只读任务报告，界面告警不改变 PASS。 | 随任务接入 |
| 参考对比 | 设备值、参考值和差值。明确时间基准和最大配对间隔，超时显示未匹配。 | 参考源验证后 |

**示例布局**：上方四张卡各占 3 列，显示帧号、RAW0、IPD0、采样状态。中间左 8 列为 TEST1 趋势，右 4 列为 flags 位域。底部左 8 列为通道判定表，右 4 列为步骤和等待提示。普通串口用户可保留布局，把绑定换成温度、压力、运行状态和日志文本。

以下为拟议模板片段，当前版本尚不能导入。相同字段同时供卡片与曲线使用。

```json
{
  "version": 1,
  "sources": [{"id": "dut", "protocol": "gh-rpc", "functionId": 6}],
  "widgets": [
    {"id": "raw", "kind": "number", "source": "dut", "field": "rawdata[0]", "rect": [0,0,3,2]},
    {"id": "trace", "kind": "wave", "source": "dut", "field": "rawdata[0]", "rect": [3,0,9,4]},
    {"id": "bits", "kind": "bits", "source": "dut", "field": "flags[0]", "rect": [0,2,3,2]}
  ]
}
```

rect 为列、行、宽、高。模板只存逻辑来源和显示属性，运行时由用户关联设备。导入校验版本、类型、字段、重复 ID、网格越界、重叠、大小和组件数。未知组件保留占位，错误不覆盖当前布局。按独立版本文件原子保存，避免旧版配置读取失败。不保存会话 ID、凭据、原始采样或可执行命令，不自动重连。协议切换、重新连接、格式变化后清空旧值并要求重新匹配。

## 6. Janus 实施计划

### 6.1 模块与生命周期

- **janus-protocols** 维护 GhRpcCommand、线格式、参数与响应匹配。为全停增加专用 StopAll，仅允许零掩码加停止，普通 Switch 继续拒绝零值。对照 schema、profile、Lua 和 UI 做能力一致性测试。
- **janus-tools** 新增 GH3036 纯状态机、配置模型、阈值评估与计算模块。借鉴 Rehearsal 的时钟注入和报告结构，保留 GH3220 原有输入限制。用带单位、有效性和错误原因的值承载浮点结果，避免套用合成夹具的 u16。
- **janus-services** 管理配置文件、任务、设备独占、收样与报告落盘。以 run_id + SessionKey + binding + route + step_id 识别任务。启动前冻结配置摘要、固件与目标身份，检查 invoke 余量、磁盘及通道。执行期间拒绝冲突的手动、Lua、MCP 写入和换绑。保留只读显示。
- **janus-ui** 将“GH3036 在线产测”和“GH3220 离线演练”分开。预检页展示命令、项目、通道、将写入的配置和预计时长，用户确认后由服务执行。切页不中断。关闭活动任务前明确提示并等待清理状态，提供中文和英文文案。

任务状态建议为 Idle → Validating → Preparing → Probing → UUID → Measuring ↔ AwaitEnvironment → Cleaning → Reporting → Finished。业务结果 PASS/FAIL、取消、通信异常、清理状态和归档状态独立记录。只允许一次终结。必要项缺失、超时、清理未确认、归档失败都不可放行。每步记录请求摘要、响应、耗时、原始值、阈值、计算方式、原因和重试次数。

复用现有 prepare_gh_rpc 和发送/完成路径。普通 CALL 无 invoke，按键串行，超时后隔离迟到回包，不能让下一项 FG 接受上一项结果。安全 SEND 消耗唯一 invoke，批量下载逐批确认，开始前预留结束与清理额度。配置中断进入隔离后禁止自行绕过重连要求。写入和 eFuse 控制不自动重试。恢复前必须重新核对身份，重测生成新 run_id。

### 6.2 按依赖排列的任务清单

以下为估算人日，假设一名熟悉 Janus 的工程师，已有可用样机、配置与固件说明。设备等待和固件修改另计。清单独立于仓库现有 GH3220 计划。

| 编号 | 工作与依赖 | 人日 | 验收方法 |
|---|---|---:|---|
| A1 | 固化 C1–C4 参考数据和命令矩阵 | 2–3 | 两类固件各保留脱敏配置、请求/响应、TEST1、界面判定与结果 CSV，建立可重放用例。 |
| A2 | A1 后补 M、StopAll 与配置拆批 | 2–3 | 对比线上字节和响应，覆盖 0/1/50/51/300/301 对、错序、旧 invoke、D1 失败。 |
| A3 | A1 后扩展 RPC 记录与字段目录 | 2–3 | 同名跨功能交错、无 ID、回绕、断线重绑、缺测不串值，旧 CSV 和曲线列序不变。 |
| B1 | A3 后做共享读取与数值、文本、位域、表格、趋势 | 3–5 | 同一字段多组件一致，两设备同名字段隔离，暂停显示期间录制连续。 |
| B2 | B1 后做网格编辑、模板、持久化 | 3–5 | 完成添加、拖动、缩放、复制、撤销、重启恢复和坏模板回退。 |
| F1 | A1 后做旧配置解析、通道规则和报告模型 | 3–4 | 逐项对照阈值边界、启停、覆盖、单位、缺文件与重复文件。配置错误时零发送。 |
| F2 | F1、A2 后做任务独占、MCU 流程、环境等待与清理 | 4–6 | 模拟传输逐条断言顺序和超时。任一步取消只清理一次，失败继续后总结果仍失败。 |
| F3 | F2 后接在线页、结果 CSV、进度和复测 | 3–5 | 真机复核 MCU 模式，CSV 表头、列值、追加、换日与错误可追溯。 |
| F4 | F2、A3 后补 App 探测、eFuse、原始收集 | 3–5 | 验证设备允许的读取序列、恢复寄存器、延迟旧帧、重复帧、丢帧与超时。 |
| F5 | F4 后接噪声、CTR 和校准 | 3–5 | 对 C3 参考向量逐通道比值、单位和判定，校准缺失不得通过。 |
| P1 | A2 后补 B/P/TS/TM、算法版本和 W 等限制评审 | 3–5 | 14 行均有正反例。保留的限制逐条记为有意差异；未验证功能继续禁用。 |
| P2 | F3、B2 后接阈值编辑、参考监控、任务组件和自动化 | 4–7 | 配置往返、参考数据对时/清空、只读报告与授权操作分开验收。 |
| V1 | 上述完成后做硬件回归和灰度发布 | 3–5 | 按下表留存结果和偏差签认，可独立关闭在线任务或仪表盘。 |

**检查点**：A1–A3 确认协议与数据边界。B1/B2 可与 F1–F3 并行。F3 仅允许工程试跑。F4/F5 与 P1/P2 齐备后进入完整替代验收。第二批统计、热力图与高级模板另行排期。

### 6.3 验证与放行

| 场景 | 建议放行标准 |
|---|---|
| 协议 | 对每个入口复核参数、字节、响应和状态。覆盖分片、空包、错误类型、错误通道数、设备拒绝、过期回包和多任务争用。版本或固件不支持时给出明确原因。 |
| 真机 | 同一 DUT、同一配置、同一环境分次运行两套软件，避免同时占用端口。MCU 与 App 各覆盖正常、阈值失败、仅 LPLCTR、停止、断线、配置失败。按实际部署分别核验 UART、原生 BLE、AT BLE 的绑定、MTU/分片与重连，未测链路不列为支持。 |
| 一致性 | 同一原始输入重放时，整数、步骤、有效性、判定和结果列必须一致。浮点按项目标定容差核验并单测阈值两侧；现场重复测量按工装重复性评价。容差未签认前不放行。 |
| 稳定性 | 建议两种模式各连续 30 轮，无串任务、误通过或遗留采样。对每一阶段注入取消、掉线和磁盘写失败，确认无重复写入、虚假完成或静默丢报告。 |
| 显示性能 | 建议用两路各 100 Hz、各 32 通道、12 个组件连续运行 30 分钟，记录 CPU、内存、采集丢失、显示延迟。目标为显示延迟 P95 ≤200 ms，窗口填满后内存稳定，打开仪表盘不增加测量丢帧。另按最高实际速率复测。 |
| 回退 | 默认关闭未验收的在线写入。失败先结束任务并核实设备恢复，再退回 ComBridge。保留 Janus 原有协议页、波形、GH3220 演练及配置文件读取能力。 |

**实施前需从样机补齐的证据**：目标固件列表与测试工装、FS/FG 的真实返回长度及错误码、零掩码全停效果、超过 300 对的配置是否存在、APP 计算参数与算法字段字典、环境切换操作规程、结果 CSV 下游依赖。未取得证据前，优先做离线回放和只读显示。

## 7. GH3036 首轮验证记录

在 Janus 主目录使用 PowerShell 执行。首次测试的 factory_files 用例在系统临时目录创建文件夹时收到 Windows 错误 5。仅在测试进程中将临时目录改为已有 target 后重跑，并扩大筛选范围。

```powershell
$env:TMP = (Resolve-Path target).Path
$env:TEMP = $env:TMP
cargo test --locked --offline --no-fail-fast -p janus-tools -p janus-services -p janus-protocols --lib -- factory gh_rpc rpc_ gh3036 function_mask command_schema
```

结果为 janus-protocols 21 项、janus-services 6 项、janus-tools 7 项，共 **34 项通过，0 项失败**。涉及 RPC 编解码与返回匹配、配置事务、字段排序、命令声明和离线演练等。这是筛选后的库测试。ComBridge 本次仅静态核查，未运行其测试。未做 Janus 全量构建、UI 点击、现场收发、两套软件的真实测量比对或性能压测。本文工期、布局和放行指标均为建议值。

## 8. GH3220 命令与真机产测对齐

### 8.1 现状与证据

Janus 中有三层能力。协议页与 Lua 可调用 gh-uprotocol 单步操作；工具箱和现有合成 MCP 入口可跑离线 Rehearsal；尚未找到可替代 ComBridge 的 GH3220 真机批次执行器。保留前两层，新增独立在线任务。第 1 节的 14 个短命令只针对 GH3036。

| 核查点 | 代码位置（沿用第 2 节路径前缀） |
|---|---|
| C 普通命令与应用接口 | `src-tauri/src/commands/gh3220.rs`、`src-tauri/src/gh3220/manager.rs:490,552,690,743`、`libs/gh-uprotocol/src/cmd.rs`、`src-tauri/src/mcp/server.rs:2793,3140` |
| C 在线任务 | `src-tauri/src/gh3220/factory.rs:423,643,717,771,815,848,918,981,1119,1321,1483`、同目录 `factory_frames.rs`、`src-tauri/src/factory/{plan,ini,result_csv}.rs` |
| C 固件交互 | `src-tauri/src/gh3220/mpt.rs:61,201,281,301,340,415,462,506,627`、同目录 `mpt_tests.rs`、`session_tests.rs` |
| J 编码和事务 | `janus-protocols/src/gh3220/schema.yaml`、`janus-protocols/src/capabilities/operations.rs:107,140,206,354`、`janus-services/src/app_service/protocol/transactions.rs:375–425,485–519,741,1265` |
| J 用户入口与显示 | `janus-ui/src/pages/protocols/factory_form.rs:4–60`、`janus-services/src/lua_protocol.rs:238–288`、`janus-services/src/app_service/protocol/gh.rs:8,132,212,257`、J3/J4 |

### 8.2 普通命令和应用功能

按 C 的 **36 个 gh3220_ 前缀 IPC 函数**分组，下表省略前缀。一个应用函数可能调多条线协议命令。后面的 6 个 MPT 操作是底层步骤，不重复计入 IPC 数量。协议码均为十六进制。

| C 接口 | Janus 现状 | 对齐任务 |
|---|---|---|
| connect、disconnect、get_status | 有通用连接、会话与绑定 | 按实际串口、BLE 原生、BLE AT 目标验证 RX/TX 路由、切换与掉线。连接成功和芯片链路正常分开显示。 |
| get_device_info、read_version、get_version_types | 19、A0、25 查询可用，1A、device_info 行未开放 | 补 1A 及聚合查询。依次读固件、协议、芯片、驱动四版，再读最大长度、已开功能、芯片链路。1A 状态 0 为正常。缺失项单列，不能以端口打开推断正常。 |
| set_work_mode、start、stop、switch_slot_func | 10、0C、1C 有类型化入口，普通模式 0–6，非零已知掩码 | 测模式与开停顺序、slot、extra、组合掩码、拒绝响应，禁止混用 MPT 的单字节 10。 |
| reg_read、reg_write、load_reg_list | 03 单次 1–114 个字；写入不把本地回显当确认。A1 单批 1–50 对 | 补文件导入、校验、分批、逐批确认，必要时读回。A1 端序差异见下。 |
| chip_ctrl、set_fifo_thr、set_report_event | 17 允许 5A/C2/C3/C4，12 范围 3–800，13 掩码限 0x7F77 | 核对复位控制码、边界和固件支持位，验证事件订阅后的真实上报。 |
| debug_status、package_test、send_raw | A2、05 有入口，测试数据 1–232 字节。协议页 send_raw 未开放 | 对照调试返回与包测试回显长度。独立评审原始发送入口，产测期间禁止旁路写入，保留限制则登记差异。 |
| capture_start、capture_stop、get_capture_status | 具备单次采样和录制基础，组合行未开放 | 补自动模式配置、开采、只录已运行数据、停止归档和状态查询。部分启动失败要回滚，不能误停外部启动的采样。 |
| get_stats、clear_stats、get_preferences、update_preferences、get_command_codes | 具备通用统计、设置与声明目录 | 按字段核对计数范围、清零、持久化和命令枚举。暂不认定旧接口完全等价。 |
| factory_test_validate_config、parse_ini、factory_config_available、factory_config_fetch | schema 为 local，合成计划加载不能替代旧配置服务 | 补 YAML/INI、本地缓存和可选配置获取。远端失败保留上次有效文件，校验来源、型号、版本与摘要后才可运行。 |
| factory_test_start、factory_test_stop、factory_test_continue、factory_test_status、factory_test_get_result | local 行及离线演练，缺真机任务 | 接统一运行服务，绑定 run_id，提供进度、环境确认、取消、结果、历史和复测。MCP 与 UI 共用同一任务。 |

额外能力单列。J 的 26 ECG 级联有操作入口，14 ECG 分类和 2B 血压传输未开放，2C 功能信息、0B 数据和 16 事件为接收行。不能把这些行计为 C 已有的独立发送接口。

**A1 必须先核对固件。** C 的 Request::load_reg_list 对地址和值分别写小端，manager 直接发该载荷。J 在封帧前对每个 16 位字交换高低字节。以虚拟向量 (0x1234, 0xABCD) 为例，载荷分别为 `34 12 CD AB` 与 `12 34 AB CD`。用双侧编码测试固定差异，再选工装允许的测试寄存器，核对固件解析、抓包及读回。不能仅据 ACK 推断正确，也不应在真机自动试两种字节序。若固件有代际差异，按已验证的固件配置选择；未知版本禁用 A1 写入和依赖它的 App 流程。该项不阻塞免 INI 的 MCU 验证。

### 8.3 六个 MPT 操作的关键差异

| 操作 | C 参考契约 | J 现状与修正 |
|---|---|---|
| mpt_enter | 10 载荷 07，成功后等 300 ms | 已有模式互斥与稳定时间。增加任务独占和未确认进入的恢复处理。 |
| mpt_start | 80 载荷 item 0–5，全部等待 ACK，最长 10 s | **item 0 被设为 EchoOnly**，Lua 同样按 send 处理。改为等待确认，1–5 同步采用专用超时。 |
| mpt_status | 83 载荷 00，返回 item 和 running；仅 FF 00 代表空闲 | J 结构匹配允许 FF 01。需拒绝该组合。其他测项或当前项 running=0 均不算空闲。 |
| mpt_result | 81 载荷 00，返回 item、n、n 个小端 u16 | J 校验字节数自洽，未绑定本轮测项与规定数量。增加独立契约判断，保留原始错误载荷。 |
| mpt_stop | 82 载荷 00，等待 ACK，最长 2 s | **当前 EchoOnly，Lua 按 send**。改请求并等待，区分已发、确认、拒绝和超时。 |
| mpt_exit | 10 载荷 03，成功后等 200 ms | 已有稳定时间。退出成功才释放恢复责任。未确认时标记恢复未知，补救只允许原会话。 |

J 的通用 Status 识别 00、01、FF，事务层将匹配到的非零值记为 Rejected。C 对 WORK_MODE、SET、STOP 要求恰好一个字节且仅 00 成功。应给 MPT 独立匹配规则，其他非零也立即归为设备拒绝，空或超长为协议错误，不能一律等到超时。同步修改 operations.rs 中明确断言两个操作无需回复的旧测试、Lua 接口元数据、界面提示与帮助。

### 8.4 两条在线执行路径

**共同起点**：GH3220 读取 YAML 的 compute_mode，缺省 app。mcu 由固件计算并使用内置寄存器表，允许无 INI。app 由宿主采集和计算。禁止直接复制 GH3036 的 FS/FG 探测与自动降级。步骤采用 Prepare → ChipInit → UID → 已启用的底噪、PPG Noise、LPCTR → 环境确认 → LPLCTR → Cleanup。仅启用 LPLCTR 也要确认。计划与阈值在启动前冻结。

**MCU 路径**：进入 MPT 一次，各项按 80 → 83 轮询空闲 → 81 取已发布结果运行，最终退出 MPT。下表的 n 是返回的 u16 个数。

| item | 测项 | n | 通过完整性后如何处理 |
|---:|---|---:|---|
| 0 | CHIP_INIT | 1 | 返回值 1 表示 SDK 初始化成功，和命令 ACK 的成功值 0 分开。 |
| 1 | CHIP_UID | 16 | 全零重试一次，仍全零失败。按小端解字，再按每字高字节在前生成兼容的 32 字节 UID。传输异常仅在会话无歧义时允许重试。 |
| 2 | BASE_NOISE | 4 | 固定四通道，按通道评估。 |
| 3 | PPG_NOISE | 24 | 逐通道保留原始 u16 和阈值。 |
| 4 | LPCTR | 24 | 保留配置定义的单位，未标定不自行换算。 |
| 5 | LPLCTR | 24 | 环境确认后才允许启动。 |

- 83/81 单次查询 1 s，轮询间隔 100 ms，等待空闲预算为 max(12 s, 测项采样时长 + 5 s)，结果发布最多 8 s。使用绝对截止时间和可取消等待。初始化、UID 不强制睡眠 2 s。81 的 FF 表示未发布，其他 item 必须匹配本轮；n=0 不能通过，也不能据此断言无帧或硬件损坏。YAML 通道数不符单列提示，不改变固件规定的 n。
- 取消、测项已启动但状态不明时协调 82 和退出。正常 MCU 收尾只退出 MPT，不额外发普通 0C 或复位。无请求序号，迟到包不能归给下一轮。保留 Janus 现有超时隔离机制，明确区分正常等待和请求已超时；有歧义时只在可安全区分响应时做恢复，否则要求断开重连，不对新设备补发旧命令。

**App 路径**：以聚合设备信息中的链路正常和固件版本非空判断初始化。C 的 App UID 为预留项，显示“不支持，未参与判定”，不能显示读到有效 UID。若项目强制 UID，则预检拒绝该组合。每项解析对应 INI，执行 cross_check 并验证 SensorType=GH3220。A1 逐批成功后才发普通 10(mode=2, mask=0x0003)，再发 0C 开采(slot_en=0)。从 0B 原始记录中只收最低有效位对应的功能 0，避免混入功能 1。噪声窗口默认 3000 ms，CTR 默认 1500 ms，允许 compute.timeout_ms 覆盖。每项停采后按 GH3220 的 RAW、算法 IPD、AGC/LED 映射调用共用计算，结束时按 App 规则停采和软复位。J 应显式检查 A1 的非零状态和清理失败，单列与旧实现的差异。

**结果与仪表盘**：兼容 `factory/factory_gh3220_<项目>_<日期>.csv`，底噪 4 列，三组宽表各 32 列，固件 24 通道后保留空列。MCU 追加计数、错误码、采样时长，核对既有表头再追加。仪表盘复用 GhGroup 和 gh_records，按会话、route、function_id、revision 隔离，通道掩码变化重置显示。u8 帧号允许回绕，discontinuity 断线绘制，ordinal 是接收顺序。提供 24 通道结果矩阵、UID、MPT 状态、采样进度和环境提示。MCU 可只回结果，不能因无实时波形判失败；App 原始采集独立于绘制。

## 9. 双芯片联合实施与验收

### 9.1 调整第 6 节的实施顺序

双芯片执行时以本节为准。第 6 节的 A1、F1 先纳入 GH3220 样本与配置，F2 拆出公共调度和 GH3036 驱动，F3 共用任务页，V1 扩为四条路径验收。不要等 GH3036 全部完成后再设计 GH3220 接口。

| 共用模块 | GH3036 专属 | GH3220 专属 |
|---|---|---|
| 任务 ID、独占、配置快照、进度、取消、环境确认、失败累计 | FS/FG 探测，按返回锁定分支 | YAML 选分支，MPT 进入与退出状态、超时隔离 |
| YAML 测项、通道阈值、计算函数、诊断模型 | D/L/D、TEST1、eFuse、u32 帧计数 | MCU 免 INI，App 用 INI/A1、0B 功能过滤、u8 帧号 |
| 结果表、仪表盘网格、录制、导出、只读自动化 | RPC 上下文、算法映射、参考源 | GhGroup、UID 格式、24 通道矩阵和 MPT 追加列 |

建议在 janus-tools 中定义统一步骤及结果事件，janus-services 持有任务与设备，按芯片选择执行器。界面只提交开始、继续、停止意图并订阅事件。不同设备允许并行，同一设备只允许一个写任务。普通测项失败按 fail_action 停止或继续，继续时锁存失败。通信、设备恢复和归档异常分别记因；取消与超时竞争时按实际终止原因记录。离线演练、回放和真机报告携带来源标识，禁止混入生产统计。

### 9.2 新增任务与检查点

以下为 GH3220 **增量估算**，基于第 6 节公共模块已拆分的假设。编号 J32 与线协议码无关。

| 编号 | 依赖与任务 | 人日 | 验收检查 |
|---|---|---:|---|
| J32-1 | 与 A1 同步，建立六项 MPT、A1、0B、INI、CSV 样本 | 2–3 | 记录固件、来源与版本。保留正确帧和空 ACK、错项、短包、旧结果等反例。 |
| J32-2 | J32-1 后修正 MPT 匹配器、超时、Lua 和 UI | 2–4 | 逐条测试 6 操作。item 0 与 STOP 无 ACK 不得报完成，非零拒绝不误判超时，FF 01 不合法。 |
| J32-3 | J32-1、F1 后接配置缓存、INI 校验、1A 与设备信息、A1 批次 | 3–5 | MCU 无 INI 可启动，App 错型号零写入。验证 1/50/51 对及中间批失败，端序有实机证据才开放。 |
| J32-4 | J32-2、公共 F2 后接 MCU 状态机 | 3–5 | 六项 n 严格为 1/16/4/24/24/24。全零 UID 仅重试一次，未发布轮询有期限，退出失败不宣称恢复。 |
| J32-5 | J32-3、公共 F2 与 F5 计算模块后接 App | 3–5 | 多功能交错只取功能 0。核对窗口、原始值、AGC、结果和清理。UID 预留不得伪造通过证据。 |
| J32-6 | J32-4、J32-5、F3、B2 后接报告与组件 | 2–4 | 校验 24→32 空列、mpt_counts/mpt_error/mpt_sampling_ms、复测隔离、掉线和任务页状态。 |
| J32-7 | J32-3 后补组合采集、统计、偏好与自动化入口 | 2–4 | 逐行关闭第 8.2 节的 36 项接口差异。未支持或有意限制的项在交付清单明示。 |
| J32-8 | 联合 V1，四路径回归与现场比对 | 3–5 | 满足下表后按芯片和分支独立灰度。失败只关闭对应功能，保留离线和只读能力。 |

**增量合计 20–35 人日**，不含固件变更及等待工装时间。J32-2 与 J32-3 可并行。首个可试跑版本优先完成 GH3220 MCU 和 GH3036 MCU，两条 App 路径复用算法基准后分别验收。

### 9.3 放行矩阵

| 路径 | 必验正例 | 必验反例 |
|---|---|---|
| GH3036 MCU | 非空 FG 锁定、六模式、D/L/D、全停和模式恢复 | 初始化非空失败不得切 App，后续 FG 失败不得补算 |
| GH3036 App | 探测回退、寄存器读回、eFuse、TEST1 连续性 | 错误芯片、丢帧、错误增益或 LED 电流 |
| GH3220 MCU | 无 INI、即时项、六项数量、环境确认、退出 ACK | 旧 item、n=0、少一通道、非零 ACK、超时迟到、取消重连 |
| GH3220 App | 设备信息、INI、A1 读回、0B 过滤、停采复位 | 端序未知、跨功能串样、窗口不足、强制 UID 的项目 |

各路径沿用第 6.3 节稳定性与测量标准。另加一组两款设备同屏并行测试：相同字段名、相同项目名、同时运行、只取消一台、另一台持续录制。确认旧确认按钮无法推进新任务、旧回包不污染新连接、CSV 与报告按芯片和运行 ID 可追溯。逐路径保留软件版本、固件、配置摘要、原始请求响应、测量报告、偏差记录与放行人。

### 9.4 本轮补充验证

Janus 仍为 `4e4d60b`，复用第 7 节的临时目录设置。扩展测试命令如下。

```powershell
cargo test --locked --offline --no-fail-fast -p janus-tools -p janus-services -p janus-protocols --lib -- factory gh_rpc rpc_ gh3036 function_mask command_schema gh3220 mpt operations:: protocol_transaction gh_sample gh_group
```

janus-protocols 51 项、janus-services 29 项、janus-tools 7 项，合计 **87 项通过，0 项失败**，包含首轮筛选范围。当前 mode_and_sampling_formats_are_distinct 测试明确断言 MptStop 和 item 0 不等待回复，证明当前行为与 C 参考契约有差异。上述测试未覆盖实际设备、UI 交互和产线放行。本次交付为方案补充，未修改 Janus 实现。
