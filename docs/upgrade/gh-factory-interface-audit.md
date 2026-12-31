# GH3220 与 GH3036 接口核查

首次核查基线为 Janus `acf5905`，本地采集与统计更新至 `f26c5e5`。对照[原计划第 8.2 节及第 4 节](janus-gh3036-parity-dashboard-plan.md)，逐项检查 Janus 的界面、Lua、服务、编码与匹配路径。GH3220 共 36 个应用接口，GH3036 共 14 个短命令。操作码用十六进制，其余数值默认十进制。这里记录接口覆盖程度，旧程序的 IPC 名称仅用于检索。

**证据范围**　代码链接指向实际入口或校验逻辑。软件证据包括构造帧测试、TCP 对端和独立 MCU 模拟器。模拟器的历史结果见[产测执行手册](48-gh-factory.md)及[GH3220 单步和整轮夹具](../../crates/janus-services/tests/gh3220_mcu_sim.rs)、[GH3036 单步夹具](../../crates/janus-services/tests/gh3036_single_sim.rs)、[GH3036 整轮夹具](../../crates/janus-services/tests/gh3036_mcu_sim.rs)。历史虚拟串口单步为 GH3220 7 笔、GH3036 16 笔，另有双芯片整轮及异常用例。只将这些结果归到实际覆盖的动作。未标注回环的项目以代码和离线测试为依据。本文没有新增真机验收，工程结果不可作为生产放行依据。

**执行门禁**　[协议页](../../crates/janus-ui/src/pages/protocols/schema_form.rs)按行类型构造命令，[Lua 签名表](../../crates/janus-services/src/lua_protocol.rs)单独列出允许的命令和调用方式。两者经过[服务事务层](../../crates/janus-services/src/app_service/protocol/transactions.rs)校验当前连接、绑定代际、路由、能力、在途请求和命令间隔。预览后提交时再次检查。设备接收、已发送、匹配应答、测量完成和退出恢复各有独立状态。

本次运行 `cargo test --locked -p janus-protocols --lib capabilities::`，23 项通过，覆盖类型化编码、回复匹配和受限命令契约。修复 B、P 事务门禁（`7325325`）后运行 `cargo test --locked -p janus-services --lib protocol_transaction`，24 项通过。

## GH3220 · 36 个应用接口

以下省略 `gh3220_` 前缀。单步命令使用 `gh-uprotocol`。界面和 Lua 中的命令 ID 使用 `gh3220.` 前缀。批次任务由工程构建中的独立产测面板操作。

### 连接与查询

|序号|参考接口|Janus 当前入口与软件证据|限制及待验收|
|---:|---|---|---|
|1|connect|[AppService::connect 与绑定](../../crates/janus-services/src/app_service.rs)建立传输后由用户[绑定协议](../../crates/janus-services/src/app_service/binding.rs)。虚拟串口夹具实际连接并绑定。|串口、原生 BLE、BLE AT 的物理端点、通知和写入路由仍须分开验证。|
|2|disconnect|[AppService::disconnect](../../crates/janus-services/src/app_service.rs)关闭具体设备，任务经 [Jobs::disconnected](../../crates/janus-services/src/app_service/factory_jobs.rs)处理。回环测试覆盖断连后的历史保留。|断连时未确认的恢复状态须人工核对，重连不能继承旧确认。|
|3|get_status|[本地只读项](../../crates/janus-ui/src/pages/protocols/local_readout.rs)只在有效绑定显示本机会话已连接。|不查询 1A。物理链路与芯片状态需独立证据。|
|4|get_device_info|[设备概览行](../../crates/janus-protocols/src/gh3220/schema.yaml)禁用。19、A0、25 可分别查询，[离线 App 状态机](../../crates/janus-services/src/factory_app3220.rs)按 19 的类型 1、14、17、16，再按 A0、25、1A 处理。|1A 改为手工 FF 请求，先核对 25 全零。通信确认可能写寄存器，无聚合入口。|
|5|read_version|协议页和 Lua 的 `version` 使用 19，类型 1、10、11、12、14–18。[查询匹配](../../crates/janus-protocols/src/capabilities/mod.rs)校验类型及返回。虚拟串口核对类型 1。|其余版本类型、有效长度及编码需按固件核验。|
|6|get_version_types|[本地目录](../../crates/janus-ui/src/pages/protocols/local_readout.rs)从内置版本选项生成双语十六进制列表，测试核对 01 Firmware。|没有设备发现或动态能力探测。|

### 普通设备操作

[单步编码和回归](../../crates/janus-protocols/src/capabilities/operations.rs)覆盖模式分离、寄存器字序、掩码、FIFO 和事件边界。[采样表单](../../crates/janus-ui/src/pages/protocols/sampling_form.rs)、[寄存器表单](../../crates/janus-ui/src/pages/protocols/register_form.rs)与[设备表单](../../crates/janus-ui/src/pages/protocols/device_form.rs)分别校验输入。下列单步操作均有协议页与 Lua 入口，原始发送例外。

|序号|参考接口|Janus 当前入口与软件证据|限制及待验收|
|---:|---|---|---|
|7|set_work_mode|`work_mode`，10，普通 mode 0–6 加非零已知 mask。测试区分单字节 MPT。|最近确认模式只反映本次绑定的应答。需核对已有采样及固件模式切换。|
|8|start|`start`，0C，提交 slot_en 和非零已知 mask。服务记录确认的启动掩码。|需验证组合功能、槽位和已在采样时的拒绝。|
|9|stop|`stop`，0C，指定非零功能掩码。表单测试核对启动槽位与停止选择独立。|不能凭本地掩码推断其他功能已停。需核验设备实际停止范围。|
|10|switch_slot_func|1C，slot、extra、mask、on，使用已知非零功能位。|固件对槽位组合、附加字段和切换顺序的响应待核对。|
|11|reg_read|03，十六进制地址，1–114 字。[查询夹具](../../crates/janus-protocols/src/capabilities/typed_command.rs)检查方向、长度及 CRC。|需实测地址边界、短包和迟到应答。|
|12|reg_write|03，1–114 字，Lua 使用 send。编码测试明确不等待同形回包。|需独立读回；发出和回显均不能证明写入。|
|13|load_reg_list|A1 单批 1–50 对。手工表单和 Lua 可构造请求，按大端写每个 16 位字。|参考辅助库对 1234=ABCD 产生 `34 12 CD AB`，Janus 为 `12 34 AB CD`。原 SDK 处理函数已验证大端解析，另在模拟后端通过 03 读回 0234。每次加载前需 25 全零。离线分批不能证明在线 App 可用。|
|14|chip_ctrl|17，限 5A、C2、C3、C4。服务在已知采样期间拒绝。|复位影响、丢失应答和恢复后的状态需按固件验证。|
|15|set_fifo_thr|`fifo_thr`，12，3–800。越界拒绝，不做钳制。|需验证上下界实际生效及 FIFO 行为。|
|16|set_report_event|`report_event`，13，允许掩码 0x7F77 内的位。|订阅确认不能证明 16 事件实际发出。需逐位核验。|
|17|debug_status|A2，kind 0–4 或 16。[查询夹具](../../crates/janus-protocols/src/capabilities/typed_command.rs)核对类型 16、长度及回显排除。|各类实际值及固件差异待验证。|
|18|package_test|05，数据 1–232 字节。匹配回送片段的前 n 字节，包含长度前缀。|需确认设备是否采用相同的截取方式。|
|19|send_raw|[协议声明](../../crates/janus-protocols/src/gh3220/schema.yaml)为 unavailable，Lua 无该命令。通用传输发送受会话占用检查。|保留原始发送限制。[独占测试](../../crates/janus-services/src/app_service/factory_jobs.rs)覆盖任务期间外部发送拒绝。|

### 采集、统计与配置

|序号|参考接口|Janus 当前入口与软件证据|限制及待验收|
|---:|---|---|---|
|20|capture_start|[组合行](../../crates/janus-protocols/src/gh3220/schema.yaml)禁用。普通 10、0C 和[协议 CSV 启动](../../crates/janus-services/src/app_service/protocol/capture.rs)可分别执行。|[离线状态机](../../crates/janus-services/src/gh3220_capture.rs)已测启动拒绝和录制失败回滚。在线缺少独占证据，不支持覆盖通道数。|
|21|capture_stop|组合行禁用。停止指定功能和 `stop_protocol_csv` 各有独立入口。|未建立自动收尾与外部采样的归属判定，不能代停其他任务。|
|22|get_capture_status|[本地只读项](../../crates/janus-ui/src/pages/protocols/local_readout.rs)读取当前绑定的 `protocol_csv_status`。|只表示本机录制状态，需另查设备是否在采样。|
|23|get_stats|[协议页](../../crates/janus-ui/src/pages/protocols/local_readout.rs)从会话 RX/TX 字节数扣除当前标签的显示基线。|不代表帧数、丢包数或固件统计。|
|24|clear_stats|仅重设本标签的显示基线，校验连接代际、绑定和路由。|不发命令，不重设状态栏、其他标签、协议计数或波形。|
|25|get_preferences|读取 [GH3220 自动录制偏好](../../crates/janus-ui/src/pages/protocols/csv_preference.rs)及设置页已应用的录制目录。|只支持 csv.enabled 与只读目录。没有独立目录、空闲关闭、强制通道数、自动停采或调试 TCP 设置。|
|26|update_preferences|本地切换后续 GH3220 绑定的自动录制，应用范围内共享。版本 1，文件加锁，重新比对原内容后原子保存。|不改当前录制或采样。内存模式不落盘，损坏或未知版本禁用自动录制并保留原文件。|
|27|get_command_codes|[内置目录](../../crates/janus-ui/src/pages/protocols/local_readout.rs)按两位十六进制码和标签展示，保留共用码，排除组合操作。|目录包含接收和受限项。需结合可执行行及当前绑定判断权限。|
|28|factory_test_validate_config|[配置导入](../../crates/janus-ui/src/pages/protocols/factory_job.rs)调用 [Profile::parse](../../crates/janus-tools/src/factory/profile.rs)及本地文件检查。测试覆盖 MCU 跳过寄存器目录。|GH3220 须明示 compute_mode。App 要求禁用 UID，验证配置不启动设备。|
|29|parse_ini|[registers::parse 与 load](../../crates/janus-tools/src/factory/registers.rs)校验 GH3220 App 的 .ini、SensorType、寄存器表和声明数量。|无独立协议发送。MCU 不读取 INI，App 的真实下载与回读尚缺。|
|30|factory_config_available|仅有 [local 声明](../../crates/janus-protocols/src/gh3220/schema.yaml)。显式导入时检查选定目录。|没有按名称查询远端或缓存可用性的服务。|
|31|factory_config_fetch|仅有 local 声明。用户选择本机 YAML 与相邻配置文件。|未接远端获取、版本认证、摘要校验及失败保留上版的流程。|

### 工程任务

[任务服务](../../crates/janus-services/src/app_service/factory_jobs.rs)按会话代际、绑定、路由和 run_id 持有任务。[工程界面](../../crates/janus-ui/src/pages/protocols/factory_job.rs)须启用 `factory-engineering` 才能运行。旧 IPC 名对应以下应用动作。

|序号|参考接口|Janus 当前入口与软件证据|限制及待验收|
|---:|---|---|---|
|32|factory_test_start|`start_factory_mcu` 冻结计划、预检和独占会话。虚拟串口覆盖 MPT 六项，服务测试核对复测隔离。|GH3220 App 只有[离线状态机](../../crates/janus-services/src/factory_app3220.rs)，无在线调度。需核实固件应答及无回显。|
|33|factory_test_stop|`cancel_factory` 对精确 owner 请求取消。虚拟串口覆盖活动项停止与退出。状态机测试覆盖失联。|待应答动作必须先结算，未知恢复不得视作停机完成。|
|34|factory_test_continue|`confirm_factory_environment` 只接受当前任务的环境等待。LPLCTR 前限时 120 秒。|取消、过期和旧轮确认失效。现场环境条件仍需人工确认。|
|35|factory_test_status|`factory_task` 提供阶段、测项、异常和恢复。[仪表盘](../../crates/janus-ui/src/pages/protocols/reference.rs)读取同一任务。|无跨进程在线续跑。需验证断线、重绑和真实进度显示。|
|36|factory_test_get_result|终态 `engineering_report`、[单轮 CSV](../../crates/janus-services/src/app_service/factory_jobs/engineering_csv.rs)、[工程历史](../../crates/janus-ui/src/pages/tools/factory_history.rs)及[显式归档](../../crates/janus-services/src/app_service/factory_jobs/archive.rs)。服务测试覆盖复测隔离、重启及前缀冲突。|进程历史保留 32 轮，重启须重新打开私有目录。日表 24 通道后留 8 个空列，无独立采样计时则留空。工装、固件与真实数据一致性待验。|

**附加命令**　A0、25 和 26 有独立入口。26 的级联控制只发送。1A 仅界面手工操作，14、2B 禁止主动查询，2C、0B、16 为接收方向。[受限命令测试](../../crates/janus-protocols/tests/gh3220_restricted.rs)覆盖禁用标记被改动以及受限帧不能满足版本查询。2C 只在布局已知时显示名称和通道数。六个 MPT 单步另见[表单](../../crates/janus-ui/src/pages/protocols/factory_form.rs)与[状态机](../../crates/janus-services/src/factory_mpt.rs)。10 07 进入，80 选项，83 等 FF 00，81 按本轮测项和字数取值，必要时 82 停止，10 03 退出。单步夹具覆盖空闲停止拒绝和活动停止，完整结果由整轮夹具核对。

## GH3036 · 14 个参考短命令

[协议声明](../../crates/janus-protocols/src/gh_rpc/schema.yaml)、[表单](../../crates/janus-ui/src/pages/protocols/rpc_form.rs)和 [RPC 编码及返回测试](../../crates/janus-protocols/src/capabilities/rpc_operations.rs)分别核对入口、参数和应答。CALL 以返回键和数据结构匹配。安全 SEND 要求同键 FIN，第二个类型化标量为本次 invoke，控制值 2 成功，1 或 3 拒绝。无序号的同键迟到 CALL 仍需隔离。

|序号|短名与键|Janus 当前入口与软件证据|限制及待验收|
|---:|---|---|---|
|1|V · GH3X_GetVersion|协议页和 Lua `version`，kind 1、3–10、32–36，返回 1–150 字节无符号数组。单步回环验证 1，编码测试覆盖算法版本。|HR、HRV、SpO₂、ADT、NADT 实际返回值及批量读取待核验。|
|2|W · GH3X_RegsWriteCmd|协议页和 Lua `reg_write`，单对，地址小于 0xFFFE。虚拟串口写 0x20=0x2919 后单独读回。|不支持多对普通写。需核验固件允许的寄存器与读回。|
|3|R · GH3X_RegsReadCmd|协议页和 Lua `reg_read`，1–200 字，末地址小于 0xFFFE。回环验证地址 0 与 0x20。|应答字数须等于请求数量。FIN 不回传地址，同长度迟到数据不能用于未经核实的 eFuse 读写。|
|4|B · GH3X_RegBitFieldWriteCmd|协议页、Lua 和服务事务禁用。Rust `BitWrite` 有[离线编码和越界测试](../../crates/janus-protocols/src/capabilities/clock_contract.rs)，要求 0 ≤ LSB ≤ MSB ≤ 15，值适配位宽。|仍需验证允许写入的字段、实际位序及读回。|
|5|C · GH3X_ChipCtrl|协议页和 Lua `chip_ctrl`，限 C0、C2、C3、C4。单步回环验证 C3。|各固件实际控制效果与复位恢复待核对。|
|6|D · download_config|协议页和 Lua `download`，开始 D0、结束 D1。服务要求至少一批已确认，预留 invoke，整轮回环覆盖正常下载。|不确定中断需要重连。不可用空 D1 或补发结束来声称回滚。|
|7|L · GH3X_RegsListWriteCmd|协议页和 Lua `reg_list`，仅 D 内每批 1–50 对，合计最多 300。工程任务从 *config 的 Register_List 拆批。|每批独立确认。独立组合下载行仍禁用，需验证实机批次边界和配置生效。|
|8|S · GH3X_SwFunctionCmd|协议页和 Lua `switch`，已知非零掩码，开为 0、停为 1。整轮回环使用 TEST1 的 0x40。|零掩码停机仅限工程任务内部。模拟器接受该请求但不必然停采，需实测物理状态。|
|9|P · gh_low_power_cmd|协议页、Lua 和服务事务禁用。Rust `LowPower` 离线编码可构造无回执发布，测试确认不等待回复。|缺少低功耗状态确认。需验证授权、状态读回和恢复。|
|10|M · GHSetWorkModeCmd|协议页 `work_mode` 需用户确认，工程任务内部使用 2/0。服务拒绝 1、已知采样或 CSV 未空闲；Lua 无入口。回环验证 2 和 0。|编码器能表示 1，服务仍拒绝。真机模式转换和清理待验。|
|11|TS · gh_timestamp_set|[离线夹具](../../crates/janus-protocols/src/capabilities/clock_contract.rs)固定 u32 小端及安全 FIN 匹配。协议页、Lua 和类型化命令均无执行入口。|时间基准、单位、边界和读回未核实。|
|12|TM · gh_time_set|同一离线夹具另核对有符号 i8 小时偏移。日期控件无发送能力。|实际偏移范围、夏令时、非整小时时区及固件时钟语义待核实。|
|13|FS · F_SetMode|协议页和 Lua `factory_set`，模式 01、02、04、08、10、20。单步回环覆盖 01、02，整轮覆盖六项。|安全回执只表示设定完成，不能替代数据采集及判定。|
|14|FG · F_GetMode|协议页和 Lua `factory_get`，同六种模式。合法无参 FIN 表示未完成，正常为 1–20 个 u16。单步回环覆盖空 FIN、初始化和 16 字 UID。|工程任务复核字数与通道映射。32 通道项目不可截为 20，需核对固件发布时序与实际宽度。|

**服务边界**　在核查基线上，本机 TCP 夹具复现了直接调用 `prepare_gh_rpc` 可为 B、P 生成发送凭据。修复后，[prepare_gh_rpc 与 submit_typed](../../crates/janus-services/src/app_service/protocol/transactions.rs)共用的 `validate_rpc_operation` 拒绝这两个变体。回归分别检查准备和提交，确认本机对端未收到字节。TS、TM 的通用 `prepare_typed` 在修复前已拒绝，无独立的 `GhRpcCommand` 变体。底层 `preview_gh_rpc` 仍可为 B、P 生成离线测试帧。

**额外入口**　`link_status` 的 kind 0 为独立查询，返回 0 匹配或 1 不匹配。批量位域未开放，G、Event、F、FW 为接收项。工程页可单独启动 MCU 或 GH3036 App 单项试采。后者只输出 `engineering_rpc_sample` JSON；完整 App 的 eFuse 路径限[合成 TCP 夹具](../../crates/janus-services/src/app_service/factory_jobs/gh3036_app.rs)。[溯源与结果校验](../../crates/janus-services/src/app_service/factory_jobs/engineering_csv.rs)按来源区分 MCU 31 列与完整 App 36 列，试采不进入归档。

**自动化边界**　[本机 MCP 查询表](../../crates/janus-ui/src/mcp_resident/protocol.rs)只列 GH3220 版本、最大长度、已开功能、寄存器读，以及 GH3036 链路和寄存器读，具体操作仍受授权约束。[MCP 离线演练](../../crates/janus-ui/src/mcp_factory.rs)使用合成 Rehearsal，未接管在线工厂任务。参考值监控使用[本机单调时间配对](../../crates/janus-services/src/app_service/protocol/dashboard/reference.rs)，不参与生产放行。

## 2026-12-31 增量接口复核（ec57059）

本节只追加当前正常工程 Release 外部虚拟串口及安全回归证据；先前各行所列真机限制不变。详细版本、原始控制帧、报告摘要及历史异常验证范围见[交付矩阵](gh-factory-delivery-matrix.md)。

- GH3220 连接状态（1A）与加载寄存器表（A1）：已在正常实际窗口通过 ELTIMA COM10、原生模拟器 COM9 核对版本，先分别查询 25 全零；1A 的 FF 占位请求收到 00，界面链路码 00；A1 地址和值保持大端，模拟地址 `0234=ABCD`，应答 00 后用 03 独立读回 AB CD。这两项原生窗口补验此前缺口已关闭。无真实设备，不能把 ACK 当成真实写入或休眠证明。
- GH3036 工程 App 单项：正常 `--app-stream` 原生模拟器，157 条 G 帧，单项真实界面和导出 `engineering_rpc_sample` JSON 均为 152 帧、零间断及重复、1.037997830862259 µV、恢复 confirmed；停止 TEST1、停全部、M0 都有 ACK。再次打开确认框取消不发帧。只运行本底噪，未进入初始化、UID、eFuse，不开放完整 App；此前历史原生窗口完成断帧后复测、运行中取消、断流超时/恢复未知、重连、短窗口失败及 MCU JSON/日表归档重启去重，本轮未重复这些场景。
- F2/F3、J32-8：`ec57059` 纠正真实 TCP 任务恢复未知时报告被 32 条历史上限淘汰导致的命名协议 CSV 放行。当前连接事务 `factory_reserved` 保留，录制与外发、重绑仍拒绝，其他连接录制不受影响。新增实测红绿用例，27 项产测服务及完整 396 项服务库测试通过（另 1 忽略）。没有开放任何新增设备写入路径。
- 完整 GH3036 App 依旧仅 TCP 合成完整流程，真实 eFuse、增益/电流多通道校准未验；GH3220 App 功能 0 的原生离线编码/状态机已验证有限样本，在线步骤仍未开放，完整计数零与 2C 缺证据。四条路径同工装真机比较、每模式 30 轮、实际链路边界、容差和生产签认均未完成。不能依据模拟器 PASS 推断物理测量或生产资格。
