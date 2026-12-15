# 26 · 设备协议工作区、命令目录与逐功能 CSV 执行计划

状态：**待实施**。对照 Janus master `cd103c3`、本机旧仓 `E:\Code\CPP\combridge-rust` @ `1e49bcb`（以下旧路径均相对该仓）、用户提供的 gh3036.yaml 与 gh3220.yaml v1.0 全文。两份配置是列规范，不是通信记录，不包含命令定义。旧仓实际前端在 src/，两仓均未找到 apps/src/；不要以缺失目录推断功能。延续 [协议阶段](24-protocol-stage-execution.md) 和 [多功能绘图](25-gh3220-multifunction-plot.md)，本文不签署硬件验收。

## 1. 把绑定变成可打开的工作区

本轮主任务已在 Windows 正式界面实连 GH3220，显式绑定 µProtocol，观察到 ADT、HR 两个绘图页及其原始 Frame ID，并正常断开。仅此两功能有本轮实机界面证据，不能外推 CSV、命令或其他功能。现状是新连接默认按纯文本处理，绑定前二进制通知会产生文本错误。P2 增加“未绑定，仅收原始字节”状态；用户已保存的明确设备配置可预选解码器，仍由用户确认绑定。不得靠包头猜协议或回放未绑定字节冒充实时接收。

- “设备协议”固定首页上方继续选择已打开设备、路由、协议/版本和声明文件，预览校验后显式绑定；底部 List 一行一条绑定，显示设备、目标、协议、活动功能数、最后接收、录制状态，操作含定位、解绑。列表来自 AppService::protocol_bindings，不从当前 UI 草稿猜。空态引导去设备页，绑定不主动连接、订阅、发包或建文件。
- 单击行在本模块标题栏第二行新建同级协议子 Tab，再点聚焦；Tab 键由 DeviceId、SessionKey、StreamBinding（含代次）和路由构成，不能用设备名称。固定首页不关闭，不再嵌第三层 Tab。关页只释放视图，录制中显示持续标识；解绑需确认停止、排空和关闭文件。断开、改路由、重绑即令旧页只读、撤销票据、结束录制，不自动把旧草稿重发给新设备。
- 页内左列按查询、寄存器、采样、控制、诊断、产测列出全部声明，标明只读、变更、仅接收、未支持及禁用原因；中间按类型生成表单和预览；下方有界 TX/RX 时间线（方向、请求号、目标、摘要、状态、耗时，按需展开字节及复制），可筛命令/事件，采样流仅聚合计数，不能挤掉 ACK。侧列功能清单提供 CSV 配置与绘图入口。窄窗以可折叠抽屉替代固定列，保持发送/预览可见；复用 GPUI Kit List、Select、Checkbox、输入、Dialog 和 R6 主题、状态栏、等宽标签，中英切换不改 ID。
- **声明≠支持≠正在上报**：加载后显示全部命名功能，状态分别为待观察、设备声明可用、收到有效样本、已停更、明确不支持。停止上报只标最后时间，不猜停机。未知 ID 显示“未命名 · 0xNN”，按该 ID 隔离，只读可查看已解码字段，不推断启动位，不自动写文件。功能号与可启停掩码分别建表，不能通用地左移 ID。
- 选择设备或单功能打开 Plot，按绑定/路由/功能/布局代次隔离，复用已有页。单功能页呈现所有实际可用列，可增删多个图，每图 1–4 线。未有数据可配置等待，不生成零点或虚拟通道。横轴按解码记录序号，每个样本共享 X；FRAME_ID 另列，跳帧断线，8 位 255→0 正常。暂停、切页、换线、降采样不影响 CSV。

## 2. 旧命令逐项核对

入口：旧 src/components/device/tabs/ConfigTab.tsx:16–35 实际挂载 Gh3220CommandConsole 和 Gh3036RpcList。下表是源码可达性，不是设备固件承诺。状态规则是 **Janus 拟实施**：Q 已连、已绑定、确定路由且可收发，可查询；I 另需确定空闲；A 仅本次已知运行掩码；F 产测独占；X 禁止发送。变更均预览后二次确认，未知状态只放行经核定的安全查询。数字未注为 u8，BE/LE 指多字节序。

### 2.1 GH3220 · gh-uprotocol v1

旧 src/constants/gh3220CommandSchema.ts:290–471 共 **22** 定义：status 5、sampling 6、register 6、debug 3、config 2。src/pages/Gh3220/DebugTab/{ControlSection,ChannelSection}.tsx 与 VersionTab.tsx:109 共用 API。src-tauri/src/commands/gh3220.rs:491 登记 20 常量；libs/gh-uprotocol/src/{lib.rs:21–140,cmd.rs:24–242,frame.rs:10–44,event.rs:7–18} 给出包格式。src-tauri/src/gh3220/{manager.rs:485–858,session.rs:94–140,types.rs:DEFAULT_COMMAND_TIMEOUT_MS} 决定真实调用。普通帧 AA 11、cmd、len、payload、CRC8；旧库 payload ≤233 B，另取当前编码器/设备更小上限。默认 2000 ms；下表 ACK 指单字节 00 成功、01 失败、FF 未实现，其余未知，不得套到所有响应。

|旧入口 / 码（十六进制）|请求 → 应答 / 限制|状态|
|---|---|---|
|readVersion / getDeviceInfo 19 GET_VER|type → 同 type、len、版本字节，严格验长。FW 01、Demo 0A、虚拟寄存器 0B、Bootloader 0C、协议 0E、支持功能 0F、驱动 10、芯片 11、算法 12|Q|
|getDeviceInfo 内部 A0 GET_MAX_LEN、25 GET_OPENED_FUNC、1A GET_CONN_STATUS|各 [00] → 最大长度、最大长度+BE32 已开掩码、链路码；旧组合先查 FW/协议/芯片/驱动再查这三项，共 7 次，不能把点击版本行变成全查|Q|
|setWorkMode 10 WORK_MODE|mode + mask LE32 → ACK，区别下述 MPT 单字节|I|
|start / stop 0C START_CTRL|启动 0 / 停止 1，mode、slotEn、mask LE32 → ACK；旧直接接口 mode=0，停止 slot=0，记住启动掩码|I / A|
|switchSlotFunc 1C SWITCH_SLOT_FUNC|slot、extra、mask LE32、开0/关1 → ACK|A，需支持位|
|regRead 03 REG_RW|0、count、addr BE16 → 操作/数量/地址头 + count 个 BE16，校验回显、长度和范围|I，只读白名单|
|regWrite 03 REG_RW|1、count、addr BE16、values BE16[] → 旧 manager:538 只等同码，未验业务状态；回包契约核实前禁用|I，写|
|loadRegList A1 LOAD_REG_LIST|地址/值均 LE16，旧按 50 对一批，1500 ms/批 → ACK；失败停止、记录完成批次|I，写|
|chipCtrl 17 CHIP_CTRL|硬复位 5A、RX 复位 5B、软复位 C2、唤醒 C3、休眠 C4 → ACK|I，破坏性操作单独确认，未知态禁用|
|setFifoThr 12 FIFO_THR_CONFIG；setReportEvent 13 REPORT_EVENT_SET|BE16 阈值或事件掩码 → ACK|I，写|
|debugStatus A2 DEBUG_STATUS|int/rst/spcs/spdo/conn/status = 00/01/02/03/04/10 → type、长度、4 字节，长度不得超过 4|Q，按固件限制|
|packageTest 05 PACKAGE_TEST|长度 + 数据 → 原始返回，不擅认回环成功|I，诊断|
|0B NEW_STRUCT_RAWDATA；16 CHIP_EVENT_REPORT|仅 RX：拆包后的记录；事件含事件值及 report_id，旧库可构造单字节 ID 的 ACK，但本计划不自动回发|X|
|14 ECG_CLASSIFICATION、26 SET_ECG_CASCADE、2B BP_DATA_TRANS、2C FUNCTION_INFO_UPDATE|仅登记，未见对应类型化请求及完整响应契约，参数、方向、超时待证|X|

前 14 个独立普通请求码含组合内部查询；另 2 个上报、4 个保留。captureStart/Stop 是采集编排（可含设置模式、启停与文件），不是新 opcode；getStatus/getStats/getCaptureStatus/getPreferences/clearStats/updatePreferences 属本地管理；sendRaw 是直接字节路径，旧标签借用 0B 不代表 0B 是可写命令。保持终端与声明页隔离，禁止 YAML 调用裸发或偏好写入。

专用产测见旧 src-tauri/src/gh3220/mpt.rs:29–66,184–330 及 factory.rs。F 独占且默认锁定：10 单字节 07 进入/03 退出，2 s；另 **4 个**码 80(item)→ACK 10 s，81(00)→item、n、LE16[n] 1 s，82(00)→ACK 2 s，83(00)→item、running 1 s。item 0–5 为 CHIP_INIT、CHIP_UID、BASE_NOISE、PPG_NOISE、LPCTR、LPLCTR，期望 n=1/16/4/24/24/24，FF 非有效结果。不把产测循环写成 YAML；由另行验收的 L2 工具持锁，普通页仅展示能力。

### 2.2 GH3036 · gh-rpc v1

旧 src-tauri/src/commands/gh3036.rs:151–171 → gh3036/types.rs:252–480、gh3036/manager.rs:1023,1251–1675；旧 libs/protocol_rust/gh-rpc/src/commands.rs:7–51 定义 **20 个 key**，其中 **14 个**管理器分派。src/pages/Protocol/Gh3036RpcList.tsx:78–278,350–572 与 src/devices/gh3036Sampling.ts 区分专用控件、下载组合与逗号扩展入口。下表 d 为有符号，* 为数组，使用旧 Package::pack 类型头与 LE 参数，不能将别名直接发到线端。旧 RPC 配置 timeout_ms=1000；call 返回参数，send 经安全请求等待协议响应但丢弃业务返回，publish 不等回执（libs/protocol_rust/rpc/src/core.rs:532 起）。不移植自动重试。

|入口 / 别名|wire key|入参 → 回执|状态|
|---|---|---|---|
|版本 V|GH3X_GetVersion|u8 类型 → call u8*|Q|
|读 R|GH3X_RegsReadCmd|u16 地址、d32 正数量 → call u16*|I，只读|
|写 W|GH3X_RegsWriteCmd|u16* 地址值序列 → send|I|
|扩展 B|GH3X_RegBitFieldWriteCmd|u16 地址、u8 lsb、u8 msb、u16 值 → send，0≤lsb≤msb≤15|I|
|芯片 C|GH3X_ChipCtrl|u8 控制枚举 → send；旧 UI idle/reset/sleep/wakeup，不复用 3220 枚举|I|
|下载 D / L|download_config / GH3X_RegsListWriteCmd|u8 阶段 / u16* 表 → send；旧 D(0)→L→D(1)，不得跳步或失败后自动宣告结束|I|
|启停 S|GH3X_SwFunctionCmd|u32 目标掩码、u8 启0停1 → send；停止用启动时掩码|I/A|
|扩展 P|gh_low_power_cmd|u32 掩码、u8 控制 → publish，只显示已发送、设备未确认|I|
|模式 M|GHSetWorkModeCmd|u8 模式 → send|I|
|扩展 TS / TM|gh_timestamp_set / gh_time_set|u32 时间戳 / u32 时间戳、d8 小时偏移 → send，单位未核定不开放|I|
|工厂 FS / FG|F_SetMode / F_GetMode|u8 模式 → send / u8 模式 → call u16*|F|

不在这 14 个别名中的 6 个：G(u8*) 为数据回调（manager.rs:1033）；Event(u8*)、F(u8*,u32)、FW(u8*→u8*) 保留事件/库解析，未证实可从该 UI 独立下发；GH3X_RegsBitFieldWriteCmd(u16*) 与 get_chip_link_status(u8→d8*) 仅列候选，不因格式常量存在就开放。旧配置文件、阈值、参考值、通道、统计和工厂作业的 Tauri 方法不是额外线命令。两个协议均可能以 AA 11 开头，按绑定选择唯一解码器，禁止碰撞后尝试另一种或用扫描名称自动判型。

## 3. 声明文件与兼容迁移

v1.0 只读导入，不改原文件，不从 CSV 自动授权命令。v2.0 用协议 ID、协议版本、芯片、声明版本四元组，基于内置经过源码复核的能力目录。示例是**拟议配置片段**，并非附件、有效载荷或已实现 API；完整出厂模板须覆盖上表，保留项只在能力说明里列出。

```yaml
version: "2.0"
chip: gh3220
protocol: {id: gh-uprotocol, version: 1}
unknown_function: observe_only
csv_profiles:
  legacy: {template: gh3220_v1, timestamp: device_or_empty}
  compact:
    info_row: 1
    info: "Version: GH3220"
    header_row: 2
    data_start_row: 3
    delimiter: ","
    encoding: utf-8
    columns:
      - {name: FRAME_ID, source: frame_id}
      - {name: HostRxMs, source: host_rx_ms}
      - {name: "CH{0-3}", source: "raw[{i}]"}
functions:
  - {id: 1, name: HR, label: 心率, csv: legacy}
  - {id: 6, name: SPO2, label: 血氧, csv: compact}
commands:
  - capability: gh3220.version
    group: 查询
    label: 读版本
    fields: [{id: kind, widget: select, options: [fw, protocol, chip, drv]}]
  - capability: gh3220.reg_read
    group: 寄存器
    fields: [{id: addr, widget: hex16}, {id: count, widget: integer, min: 1, max: 16}]
  - {capability: gh3220.reg_write, group: 寄存器}
  - {capability: gh3220.start, group: 采样}
  - {capability: gh3220.stop, group: 采样}
```

- 模板名仅引用本地已编译的列方案，不解析路径。字段缺省继承能力定义；声明只能改显示、排序、进一步限制可选值和范围。编译成不可变 Profile、FunctionSpec、ColumnPlan、CommandSpec，绑定固定修订摘要。导入展示差异、兼容警告、列预览及不可用项；手动应用才换代，失败保留上一份。禁脚本、表达式、URL、环境变量、任意路径、裸包、任意 RPC key、自动执行/重试及修改风险等级。拒绝重复键、标签、锚点/别名、多文档、越界数值、未知能力、递归引用、危险文件名。建议上限 256 KiB、深度 16、256 功能、128 命令、每表 512 列，展开前检查总量；返回行列和字段路径。
- GH3220 ID 0–19 依次 ADT、HR、HRV、HSM、FPBP、PWA、SPO2、ECG、PWTT、SOFT_ADT_GREEN、BT、RESP、AF、TEST1、TEST2、SOFT_ADT_IR、RS0、RS1、RS2、LEAD_DET（旧 src/devices/catalog/gh3220.functionNames.ts，Janus `gh3220::function_name`）。GH3036 ID 0–16 对应 ADT、HR、SPO2、HRV、GNADT、IRNADT、TEST1、TEST2、PPG_CFG0…7、CAP_CFG；6 是 AlgoMax/Test1 别名，17 是边界非功能（旧 gh3036/types.rs:68–111 与 libs/protocol_rust/gh-rpc/src/types.rs:153）。命名空间禁止共享数字表；无 ID 不归入 ADT。
- 两个 v1 均 UTF-8、逗号、信息行 1（Version: GH3036 或 Version: GH3220）、表头 2、数据从 3 开始。行号从 1 起，header_row=0 无表头；行位置冲突或数据早于元信息报错。列按清单顺序，花括号为十进制闭区间，不按字母排序；拒绝逆序、溢出、重复列和空列名。下列范围为 **1-based 文件位置**，名称后缀从原声明起算。

|模板|顺序与列号|
|---|---|
|共用 1–5|TimeStamp、FRAME_ID、ACCX、ACCY、ACCZ|
|3036 共 176|6–37 Ipd0…31；38–45 FLAG0…7；46–61 REF_RESULT0…15；62–77 ALGO_RESULT0…15；78–109 Rawdata0…31；110–141 AGC_INFO_CH0…31；142–173 LED_INFO_CH0…31；174–176 GYRO_X/Y/Z|
|3220 共 136|6–21 CH0…15；22–29 FLAG0…7；30–45 REF_RESULT0…15；46–53 ALGO_RESULT0…7；54–69 AGC_INFO_CH0…15；70–85 AMB_CH0…15；86–88 GYRO_X/Y/Z；89–104 CH16…31；105–112 ALGO_RESULT8…15；113–128 AGC_INFO_CH16…31；129–132 CAP_CH0…3；133–136 TEMP_CH0…3|

- hr_ref_column.REF_RESULT0 / spo_ref_column.REF_RESULT5：3036 为 46/51，3220 为 30/35，按展开列名反查校验，不能直接信数字；引用不等于存在参考源。factory_columns 为 3036 Rawdata0…31、3220 CH0…15 后接 CH16…31，仅工厂统计过滤全零列，空值≠零，不删除导出列。两者 factory_config.sample_rate=100 Hz；snr/ctr/noise 的去头/去尾/最短时长秒数依次 10/10/90、1/0/2、2/0/4；保留原参数，不推断为 BLE 实际频率，不覆盖 Plot 默认 25 帧/秒显示换算。
- gain_tia_map 0…6 对应 10/25/50/100/250/500/1000 KΩ，越界未定义。两者 chip_info 满量程 8388608、vref 1.8、tia_ratio 2，offset 分别 0/8388608。AGC_INFO_CH 的 gain[3:0]、背景[5:4]、DC 等级[7:6] 共用；3036 DC 码[15:8]、电流和[29:16]，LED_INFO_CH 的 DRV0/1 [11:0]/[23:12]（0.1mA），Ipd 无位裁剪、pA；3220 DC 码[31:23]、AGC 的 DRV0/1 [15:8]/[23:16]（0.784mA/LSB）。**bit23 重叠**未核定前保留原字并警告，不改位。3220 的 `led_cur rent_sum` 拼写异常且 optional，只提示手动迁移到 led_current_sum，同名冲突拒绝；两份 DRV3/4 optional 不凭空补源。保留 type/unit/desc/source/bits/null，解析位段用无符号字，绝不对原始落盘值重复做工程换算。

## 4. 分层实施与边界

1. **L1 只定义语义**：在 crates/janus-protocols/src/ 新增 profile、capabilities、csv_projection 模块，接 session.rs。GH3220 从 `gh3220::Sample` 取 frame_id、flags、gs/gyro、raw、agc、amb、cap、temp、按算法 ID 取 algo；raw 使用紧凑序号，0x33 的 4 列不是 6 个物理槽，FIFO ID 不写 CH。AGC 原字不作曲线，未提供的 FLAG/参考列留空。GH3036 取 gh_rpc/samples.rs::Sample 的 frame_cnt、id、timestamp、rawdata、ipd_pa、gs、flags、algo、agc_info；先从原 decoder 核实 AGC/LED 对顺序和轴定义，不只使用 fields()（当前仅部分字段）。保留整数宽度，缺失值 Option，未核实映射留空并统计。旧 gh3220/csv_writer.rs:193 是动态 raw/AGC 宽表，不等同附件，禁止照搬其补零和截位。
2. **L1 命令**：现有 session.rs::preview_command 对 µProtocol 仅 VersionQuery，`gh3220::classify` 只保留版本类型与长度，需增加应答原文与严格解析。`gh_rpc::known` 仅 GH3X_GetVersion/Event/F/FW/G，扩展类型表及回执解包，不能把通用 RpcFrame 的任意 bytes 当作 typed 参数。新增 TypedRequest、ReplyMatcher、DecodedReply，覆盖字节序、长度、分片、CRC、数组计数、版本子类型、读写方向；对不可核定项返回 Unsupported。L1 无文件 IO、无 GPUI、不能自行发送。
3. **L2 写入**：在 crates/janus-services/src/app_service/protocol.rs 解析成功后、History 驱逐与 UI 降采样之前分流至独立 protocol_csv worker。每路由/功能/布局/修订独立文件，显式开启后首条合法样本创建，一条解码记录一行，不合并通知。TimeStamp 只接真实设备字段；GH3220 无采样时钟时用 `0` 表示缺失，不视为设备时钟值。GH3036 先核单位，否则保留原值并注明单位未核实。主机到达时间、解码序号、按声明帧率估算秒数只能另列，禁止冒充设备时间。静态表头；写盘时所有缺失数据单元格（含 TimeStamp）填 `0`，保留真实零和原始 Frame ID，数据解码和 Plot 中缺失仍是 `None`；CSV 单靠数值无法分辨真实零和填充值，数值格式不依赖区域；新布局或超宽标记并分卷，未映射列可见计数，不静默截断。元数据禁止换行和公式注入，正确 CSV 转义；不改现有 bin/txt 录制。
4. **L0 文件 / L2 管理**：仅写设置页已生效的本地保存根目录，按安全功能短名建立一层子目录；协议工作区不另选目录。录制开始时锁定路径，设置后续变更只影响下一次；使用经过安全清洗的设备显示名、协议文件名和分段号，以无名设备序号作为回退，拒绝路径穿越，排他创建同目录 .partial，定期 flush（建议 1 s）、分卷和停止时 sync 后同目录无覆盖发布；显示已排队/已写/已同步行数。建议全局最多 8192 行且 16 MiB，任一超限即停止该记录流并上报首个缺口，不堵塞 RX；磁盘满、权限变化、断连与退出有明确错误和排空期限。崩溃恢复仅检查完整记录边界，保留残片另存，绝不覆盖原件。原始数据、UID、MAC、路径和寄存器内容不默认上传或进入诊断报告。
5. **L2 命令**：复用 app_service/commands.rs 的 preview_command → CommandPreview → send_command_request 和 30 秒一次性票据。新增 prepare_typed/submit_typed，票据绑定会话、协议代次、路由、配置摘要、参数、状态快照和不可变字节；预览显示目标、风险、字节和期望响应。用户改值、状态变化或断开立即失效。服务层重新验范围、地址白名单、确认和权限，不能通过旧自由 RPC/裸发入口替 YAML 绕过检查。写操作无默认目标，不能靠选中菜单、定时器、导入、重连或渲染触发。
6. **请求生命周期**：提交前登记等待项防快回包，区分已排队、传输完成、匹配回执、业务成功、拒绝、超时未知、取消。µProtocol 每条路由单在途，同码还要验证子类型、方向、地址/长度；超时后无可靠区分的新旧响应需隔离至重新同步，不能靠固定延迟误配。RPC 校验 invoke、方向、key、分片终结与格式；普通采样、事件、迟到包、回显不结单。写入无自动重试；未能证明业务成功标“设备状态未知”，不更新运行掩码。版本查询不自动串联其他请求。
7. **L3**：在 crates/janus-ui/src/pages/protocols/live.rs 的 targets、apply_protocol、retire_live 和 live_library 接绑定列表，拆 workspace、command_form、function_list，使用 protocol_summary、protocol_snapshot 及专用事务事件；Plot 复用现有选择模型。先实现只读和预览，再开放有证据的写入；保留文本、正则、分隔符、JSON 和通用 RPC 既有非模板流程。旧 v1 文件只在用户主动选择时迁移；若已生效保存根无效则提示在设置页修正，不回退到其他目录。

### 4.1 CSV 文件命名与发布规范

切换或关闭协议 Tab 不会更改录制状态。底栏显示当前缓存帧数和本次绑定累计解码的 RX 数据帧数。缓存最多 256 条或 1 MiB（先达到者为准），不用于判断传输丢包或 CSV 是否连续。CSV 由独立写入队列处理。

命名模块：`crates/janus-services/src/protocol_csv/naming.rs`。文件保存在 `设置 → 存储 → 保存路径/<功能短名>/*.csv`。协议工作区不提供目录选择；新绑定成功后默认按全部已声明功能录制。用户可以停止录制，调整功能后再开始；打开或切换 Tab 不会自动恢复已停止的录制。首个有效样本时由后台建立功能子目录，未收到数据的功能不创建空文件夹。录制卡片底部按功能列出写入中的实际 .csv.partial 文件；停止后完成同步并发布为 .csv，历史文件不会继续显示为正在录制。若 Janus 无法写入选定目录，状态栏显示可操作的原因；可在保存设置选定对应用可写的本地目录，然后手动再次开始。不会改权限、自动改用其他目录或补写已丢失的帧。YAML 只能定义列和显示，不可指定保存路径。不要求从文件名反推身份；以下为**格式示例**，并非真机采样文件：

```text
HR/HR-GH3220_Nordic-GH-uProtocol-20261214T151013000Z.csv
HR/HR-GH3220_Nordic-GH-uProtocol-20261214T151013000Z-s0002.csv.partial
```

|位置|来源和生命周期|
|---|---|
|HR/|协议内置的稳定功能短名，大写；不是界面译名、YAML 可编辑标签或设备名。相同短名的不同协议以文件名中的协议 ID 区分。|
|HR|大写稳定功能短名，与目录同名，不用可编辑 YAML 标签或界面译名。|
|GH3220_Nordic|录制开启时锁定设备显示名。移除界面包装和非法文件名片段；没有可用名称时用 `Device03` 一类匿名回退。不得把 MAC、UID 或连接地址当设备名。|
|GH-uProtocol / GH-RPC|固定协议文件名（纯 ASCII，避免 μ/µ 字符混淆）。|
|YYYYMMDDTHHmmssSSSZ|录制开始时主机 UTC，精确至毫秒，同一次分卷沿用；不取设备时钟、通知时间、Frame ID 或本地时区。|
|-s0002|仅碰撞或续卷添加；首个候选默认无后缀，第二段起用至少四位序号。分卷按实际分配值 +1（溢出停止），同毫秒不同设备同名也不会覆盖。|
|.csv / .csv.partial|完成态 / 写入中或待恢复；导入、统计默认忽略 partial。|

1. 功能键仅接受稳定 ASCII 键（首字符字母，后续字母、数字、下划线或短横线，共 1–32 字符）。设备显示名是文件名片段而不是路径，保留合法中文，经清洗后禁止路径分隔符、控制字符、实际连接地址；最终文件名必须符合 Windows 保留名称限制。保存根必须解析成受支持的本地绝对目录；默认别名 `data` 解析为当前可执行文件同级的目录，不依赖启动时的工作目录。已保存的绝对路径与旧 `Documents` 别名继续有效，不搬移已有文件。禁用父级穿越以及功能目录符号链接或重解析点；Windows 要求普通盘符路径，含临时后缀全路径不超过 259 个 UTF-16 码元。上游负责确认实际目录的本地性及访问权限，不把任意导入文本传给分配器。
2. reserve 用 create_new 排他创建 .csv.partial；已存在最终文件或残片均跳过，创建后复查最终名以处理并发发布窗口。最多探测 1000 个序号，不回绕，不清理旧文件，权限和容量错误立即报告。写入失败保留残片。
3. 写入方完成 flush、sync_all、关闭文件后，publish 在同目录通过 hard_link 原子创建最终文件名，再去掉临时名。晚到的同名目标、卷不支持硬链接或权限不足：保留 partial 并提示原因，不回退到覆盖式 rename 或直接复制。第二步清理失败时两个名字指向同一份完整内容，报告“已发布，残片未清理”，不能重写任一文件。此为单文件发布，不承诺目录级断电事务或跨功能同时提交。
4. 兼容证据：旧仓 src-tauri/src/gh3036/csv_writer.rs:178 与 gh3220/csv_writer.rs:184–190 均按功能目录，文件名为 gh3036_功能名_YYYYMMDD-HHmmss_序号.csv 或 gh3220_功能名_YYYYMMDD-HHmmss_序号.csv（本地时间，秒级）。旧文件只读，不能将其时间推断为 UTC；不批量重命名，不沿用旧 CSV 信息行中的设备地址。两份用户 YAML 均**未规定文件命名**，以上新增规则属于 Janus。

## 5. 执行顺序与可复核验收

每行一个分类提交；下一阶段依赖上一阶段的契约。主目录串行集成，不增加常驻 worktree。测试名为拟新增，过滤后 0 条视为未验收。

|阶段|交付与门槛|
|---|---|
|P1 docs → feat(protocol): profiles|冻结上表与 v1/v2 迁移；测试 176/136、交错段边界、46/51 与 30/35、header_row=0、范围炸弹、重复/错拼、位重叠、无 ID、未知能力和无副作用。|
|P2 feat(ui): binding tabs|固定首页、底部绑定、按行开页、预声明功能和命令预览。重复点击不分身；同名两设备、重绑、关闭、断连、窗口缩放与中英文截图独立审查；尚未接通的发送禁用。|
|P3 feat(protocol): typed commands|逐项对照旧库构造器和独立固定向量双向验证；覆盖 03 与 A1 端序、0C 启停、10 双长度、MPT 占位、坏 CRC、截断、错误类型、跨协议同头、RPC 有符号与分片。枚举每项必须有编码/解码测试或禁用原因。|
|P4 feat(services): transactions|双击只发一次；迟到、快应答、回显、并发 Notify、错路由、超时、断连、代次替换、变更后旧票据、禁用能力、无确认写入均有断言。|
|P5 feat(services): function CSV|两设备同功能、同包多帧、不同功能、帧回绕、丢帧、缺列、零、布局 A→B→A、队列饱和、磁盘满、重名、异常退出恢复；读回逐行核对列、帧号、行数和原始整数，Plot 暂停不丢录制。|
|P6 feat(ui): integrate + verify|命令表单、日志与 CSV 状态接入；逐项验无自动发送。独立截图复核列表、命令页、预览确认、错误态、Plot 同功能多线。只有固件契约和授权齐全的变更命令才解锁。|

在 Janus 根目录执行以下离线回归，另检查真实设备专测默认 ignored：

```powershell
pwsh -NoProfile -File scripts/check-format.ps1
cargo test -p janus-protocols profile
cargo test -p janus-protocols typed_command
cargo test -p janus-services protocol_csv
cargo test -p janus-services protocol_transaction
cargo test -p janus-ui protocol_workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

**单独真机门槛**：只用获准 GH3220_Nordic，单实例、真实 BLE 连接、明确选择 Notify/写路由并绑定 gh-uprotocol；记录构建版本与脱敏会话，分两个时点核对 RX 字节、有效包、功能 ID、每功能记录增量、实际通道、FRAME_ID、Plot 最新 X/可见曲线和 CSV 已写行。预声明但未收到的功能不算通过。只发单次经核准的只读版本查询，记录匹配类型、长度、返回及耗时；没回包标超时，不把 TX 成功当 ACK。受控停录后重新读文件，逐功能用相同采集区间核对有效记录数、缺口与首末帧；断开后旧页不得继续涨数。设备不在线、未发某功能或缺 GH3036 真机时逐项标未验证，不能拿旧记录、模拟数据或两份模板代替。写寄存器、模式、启停、复位与产测只做离线契约测试，需另行明确设备、参数、允许动作和恢复方案才做硬件专项。

## 6. 首批落地与验收

- 已实现：内置 GH3220/GH3036 声明、校验后显式应用本地 YAML、按设备打开协议标签、功能名称与 Plot 入口、沿用设置页保存路径的分功能 CSV、手动预览和确认的类型化查询。BLE 新会话未绑定时仅展示原始字节。
- GH3220 开放已核定的版本、最大包长、已启动功能和调试状态查询，分别显示 TX、匹配回包和超时；GH3036 的新 SALL 请求仅能预览，旧固件的关联契约未核实。寄存器及启停命令的旧库字节向量只用于离线测试，写寄存器、启停、复位和产测均未解锁或在真机运行。
- 上一版（2026-12-14 22:55，CSV 缺失值仍留空，文件命名亦为上一版）Windows 正式 Release 在隔离会话通过真实 `GH3220_Nordic` 验收。先在设置页应用本次测试目录，再在协议标签勾选 ADT 和 HR 后启停，工作区没有选目录步骤。成功在 `ADT/`、`HR/` 生成两个最终文件；分别 20、100 条记录，各 136 列，`FRAME_ID` 每行有值且保留独立序号，无设备时钟则 `TimeStamp` 留空。共同步 120 行，无残片；设备未收到应用层命令，验后断开。
- 自动验收：全工作区所有特性离线测试 577 通过、10 项按设计忽略；fmt、严格 Clippy 通过。GH3036 的 176 列、64 位整数及残片另存使用离线样例检验，没有 GH3036 真机验收。异常退出时残片保留，当前恢复入口在服务层，未加正式界面按钮。
