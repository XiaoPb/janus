# GH3036 与 GH3220 产测执行手册

[双芯片实施方案原稿](janus-gh3036-parity-dashboard-plan.md) · [离线演练操作](../help/modules/factory.md) · [协议回放](#回放与验收)

基线为 Janus 4e4d60b 和 ComBridge 1e49bcb。原稿保留调研时的状态，本页区分可用入口、离线验证和待实现的在线流程。**当前不能用 Janus 自动放行产品。** 单条命令完成、数据完整、通道达标、设备恢复、结果归档是五个独立检查点。

|使用场景|今天可做的事|仍需验证|
|---|---|---|
|GH3036|协议页或 Lua 单条命令、寄存器表预检、工程构建的 MCU 任务、离线 MCU 回放与配置比对、App 单项 RX 计算|零掩码实际停采、eFuse、App 在线任务和真机比对|
|GH3220|协议页或 Lua 单步 MPT、工具箱合成演练、离线 MCU 回放判定与 CSV、工程构建的 MCU 任务、App 单项 RX 计算|固件 ACK、A1 端序、正式自动任务和真机比对|
|两者共用|协议页 YAML 预检、波形与数据录制、协议标签内的可组合仪表盘和模板导入导出|自动恢复布局、正式归档、真机一致性|

## 选配置与运行

绑定后先查看底栏的 CSV 状态。如已自动开始录制，在「功能与 CSV 录制」中点击「停止录制」，等写入收尾完成后再切换工作模式或启动任务。工程版导入可运行的 MCU 方案后，运行按钮旁也能手动停止录制。录制中或仍在同步时不能运行，产测期间本页不能开启录制。不要在任务中重绑、重启录制或从其他页面发送指令。

在已绑定协议的设备标签中打开**产测 → 导入产测配置**，选本机的项目 YAML。配置读取在后台进行，切换设备不会把结果带到另一标签。先核对项目、分支、启用项和通道数。普通构建开放预检与既有单步命令。整轮 MCU 写入仅在启用 `factory-engineering` 的工程构建中可用。

|芯片与路径|本机输入|发给设备|
|---|---|---|
|GH3036|YAML 同目录下按测项查找扩展名以 config 结尾的文件，如 Base_Noise.config，解析 Register_List|预检零发送。工程任务确认后，每个启用的测量项分别执行 D0、逐批 L、D1，初始化和 UID 无需下载|
|GH3220 App|YAML 同目录下按测项查找 .ini，核实 InitInfo 中的 SensorType=GH3220|预检零发送，A1 仍需核实端序|
|GH3220 MCU|YAML 仅供主机决定测项和判定规则，不查找任何寄存器文件|只发 MPT 命令，不下载配置，不发 A1、普通采样或复位命令|

```mermaid
flowchart TD
  A[选择本地 YAML，核对绑定型号] --> B{芯片与测量路径}
  B -->|GH3036| C[仅匹配扩展名以 config 结尾的文件]
  C --> D[Register_List 按行检查地址和值，最多 300 对]
  B -->|GH3220 App| E[仅匹配 .ini，检查 SensorType]
  E --> F[按编号重组明文寄存器表，核对声明数量]
  D --> N{各测量项均不超过 20 通道}
  N -->|否| G[仅预检，不开放整轮运行]
  N -->|是| O[确认 MCU 设备及写入所选寄存器表]
  O -->|工程构建且用户确认| P[锁定会话，M2 准备和 FS/FG 初始化]
  P --> Q[逐项下载、TEST1 开停和读取 FG]
  Q --> R[收尾并检查恢复结果]
  F --> G
  B -->|GH3220 MCU| H[跳过目录和寄存器文件]
  H --> I[显示本地测项和通道数]
  I -->|工程构建且用户确认无回显| J[锁定会话，进入 MPT]
  J --> K[启动、查询状态、读取结果]
  K -->|下一项为 LPLCTR| L[确认环境切换]
  L --> K
  K -->|结束| M[退出 MPT，等待恢复]
```

两个型号的寄存器文件可以同目录，按扩展名区分，大小写不敏感。同一启用项出现多个适用文件、缺文件、错型号、数量不符或损坏的寄存器对均拒绝该次导入。GH3220 的 driver-config 和 virtual-register 紧凑节不参与下发。旧调研中 GH3036 兼容 .ini 的规则不适用于这里。

工程构建中，点击**运行**前核对设备标签、项目名、版本和测项。GH3036 要确认固件支持 MCU 产测、设备已停采且允许写入所选配置。GH3220 要核实链路无本地回显。两者在 LPLCTR 前都需人工确认环境，限 120 秒。点击**取消**后等待收尾，再关闭标签。设备失联或恢复未确认时不要继续写入，按工位规程复核和重连。每项 PASS 仅表示该项判定，未完成正式归档前不能放行。

## 保存两种芯片的 MCU 工程记录

工程构建中，等本轮收尾结束后，在原产测页点击**导出产测记录**保存 JSON，或点击**导出产测 CSV**保存通道长表，分别选择新的本地 `.json` 或 `.csv` 文件。先导出再复测或重新导入 YAML。导出固定为点击时的这一轮，取消选文件不会修改记录。文件已存在时另选新名称。记录含原始 UID 字，请按工位数据要求保管。

```mermaid
flowchart TD
  A[本轮进入终态] --> B[检查测项结果与设备恢复状态]
  B --> C{原绑定页仍可用且本轮记录存在}
  C -->|否| D[不能从页面导出，不推断恢复成功]
  C -->|是| E[点击导出并冻结本轮快照]
  E --> T{导出格式}
  T -->|JSON| F{选择同后缀的新路径}
  T -->|CSV| F
  F -->|取消| G[保留本轮记录]
  F -->|确认| L{后台检查后缀和快照，按格式编码}
  L -->|失败| J
  L -->|成功| H[同目录临时文件写入并同步]
  H --> I{无覆盖发布成功}
  I -->|否| J[检查目录权限和文件重名后重试]
  I -->|是| K[按工程记录保存，禁止自动放行]
```

|字段|读取方式|
|---|---|
|schema、source|版本 1。GH3036 为 engineering_rpc_mcu，GH3220 为 engineering_mpt。TCP 回环或独立软件模拟器也可产生这两种记录，不能据此证明真机运行。离线回放来源为 offline。|
|run_id、started_unix_ms、elapsed_ms|本进程任务号、开始时间的 Unix 毫秒、单调计时的整轮耗时。|
|profile|项目、版本、YAML 摘要、启用项、单位和判定规则。主机留存，不下载到 MCU。|
|downloads、failed_phase|GH3036 专有。列出本轮预检的测项、寄存器文件摘要及对数，不表示这些配置都已生效。failed_phase 指中断流程时的阶段，允许继续的门限失败仍需逐行检查。|
|rows|含原始 words、逐通道判定、重试标记、耗时和失败原因。GH3036 的空 FG、字数不符也可形成失败行。缺行不能算通过。|
|fault、last_rejection|本轮失败或取消原因、最近一次拒绝的协议值。GH3036 保存控制返回码，GH3220 保存拒绝载荷。|
|recovery、cleanup_error|恢复状态与独立的清理错误。confirmed 只确认退出流程，unknown 需要检查设备。|

**单轮 CSV** 为 UTF-8 BOM、CRLF、31 列。文件上限 8 MiB，单个文本字段上限 64 KiB，超限拒绝导出，不截断。文本中的换行会转义，可能被表格软件解释为公式的前缀会加单引号。每个计划通道占一行，按测项再按从 0 开始的通道索引排列。用 source、run_id、started_unix_ms 和 config_sha256 核对同一轮。words_hex 保留整项原字，各通道重复显示，不能按行拼接。GH3036 的 16 字 UID 分两半判断，value_kind 为 uid_half_valid，GH3220 的 UID 按 16 个字分别列出。门限看 operator、limit、upper_limit，实际值看 value、unit。

|需要判断|检查列|如何处理|
|---|---|---|
|测项有无结果|item_status|completed 表示本项结束，failed 查 item_fault，unreported 表示没有结果行。|
|通道是否达标|channel_status|met 达标，not_met 未达标，missing 缺值，not_evaluated 未判定。后两种 value 留空。|
|整轮和清理|fault、recovery、cleanup_error|单通道达标不能抵消别的失败。恢复未确认时不要继续写入。|

JSON 和 CSV 均为单轮工程记录，不自动追加、换日或签核，也不替代 111 列离线 CSV。断开导致原绑定页不可用时，服务层可检查已结束任务，界面尚无独立历史记录页。

## 协议仪表盘

在绑定的协议标签内展开**仪表盘**，有解码数据后点击 **+ 字段名** 添加卡片。编辑时可复制、删除、左右排序、调整宽度和撤销。拖动标题至另一张卡片松开可排序。拖动标题两端的竖线，在卡片区域内松开，宽度吸附到可用的 8、12 或 24 栏。窄窗只能放满宽时不显示拖柄，仍可用按钮修改布局。每次有效拖放可一步撤销。卡片的切换按钮显示下一种可用视图。文本与 AGC 双字可切换最新值和表格，数值还可查看趋势，整数标志支持位图。完成编辑后可暂停和继续，暂停不停止采集或录制。

每页列出 8 个字段，最多收集 1024 个候选字段、16 张卡片、32 步撤销。表格显示最近 5 行，趋势显示最近 128 条同组记录，横向按记录次序排列。缺测显示为 —，不会补零。

在编辑模式选择**导出模板**保存到新 JSON 文件。关闭标签或更换绑定后，在新标签等待解码数据出现，再选择**导入模板**。文件不超过 64 KiB，版本 1 包含 protocol 和按显示顺序排列的 cards，每张卡片保存 stream、source、kind 与 span（8、12、24 栏）。不保存连接、协议代际、采样或命令。逐项匹配当前字段，全部匹配后才替换布局，可撤销。当前格式按顺序自动排版，不接受原稿中的自由矩形草案，也不自动重连。

## 当前支持的协议命令

下表以协议页为准，单列 Lua 与工程任务的差异。名称列加前缀 `gh3036.` 或 `gh3220.` 即为完整能力 ID。参数中的数量、时长与枚举默认十进制，操作码和模式列用十六进制。设备必须已连接并绑定匹配协议，具体能否执行还受会话状态、采样状态、权限和在途事务限制。列表不代表所有固件和链路已验证。

### GH3036 · gh-rpc

14 个参考短命令中协议页开放 10 个，另有链路检查，共 11 个入口。其中 M 为协议页确认操作，Lua 保持原有 10 个入口。D 的开始与结束算同一能力。CALL 按键关联，安全 SEND 必须匹配返回键与 invoke，控制返回码 2 才表示成功。超时后不能把迟到的 FG 当下一项结果。

|短名|能力名|RPC 键|参数、响应和限制|
|---|---|---|---|
|V|version|GH3X_GetVersion|kind 为 1 或 3–10，返回 1–150 字节，算法版本 32–36 未开放|
|R|reg_read|GH3X_RegsReadCmd|地址可为 0，count 为 1–200，默认 1，末地址小于 0xFFFE，返回等量 u16|
|W|reg_write|GH3X_RegsWriteCmd|regs 仅一对，地址小于 0xFFFE|
|C|chip_ctrl|GH3X_ChipCtrl|ctrl 仅 0xC0、0xC2、0xC3、0xC4|
|M|work_mode|GHSetWorkModeCmd|2 进入产测、0 退出，停采且 CSV 空闲时由用户确认。禁止模式 1，Lua 不开放|
|D|download|download_config|begin 为真开启，为假结束，禁止空事务结束|
|L|reg_list|GH3X_RegsListWriteCmd|D 内每批 1–50 对，合计 ≤300，逐批确认，不能替代普通 W|
|S|switch|GH3X_SwFunctionCmd|mask 仅已知非零位，on 真编码 0、假编码 1，TEST1 为 0x40|
|FS|factory_set|F_SetMode|mode 为 01、02、04、08、10、20，成功仅确认设定|
|FG|factory_get|F_GetMode|同 FS，正常返回 1–20 个 u16，按测项复核字数。合法无参 FIN 表示未完成|
|独立查询|link_status|get_chip_link_status|kind 为 0，返回 0 匹配、1 不匹配|

未开放的参考命令为 B 位域写、P 低功耗、TS 时间戳、TM 带偏移时间。B/P 有底层编码，TS/TM 仅有目录项。bit_list 未开放。G、Event、F、FW 为接收方向。S(0,1) 只在工程任务内部作为准备与收尾命令发送，普通 S 和 Lua 仍要求非零掩码。

**单步排查。** 读取地址 0 时检查数量输入框实际为 1。FG 必须在本次挂起请求的键上收到合法终止帧。没有参数时协议页显示“未完成”，一个值为 0 的 u16 显示“0”，到期仍无有效回复才按超时处理。返回错键或畸形帧不会当成有效结果。读取 UID 等长列表后，可悬停结果查看完整内容或点击复制。单条 FS 只选择模式，未执行下载和采集时 FG 可能没有数据。

### GH3220 · gh-uprotocol

共 22 个入口，含 4 个查询、12 个普通操作、6 个 MPT 操作。同码不同载荷必须结合当前模式解释。普通采样与 MPT 互斥。

|操作码|能力名|参数、响应和限制|
|---|---|---|
|19|version|kind 为 1、10、11、12、14–18，校验类型和非空长度|
|A0|max_len|无参数，返回非零最大长度|
|25|opened_func|无参数，返回 5 字节，首字节不能单独作为开关|
|A2|debug_status|kind 为 0–4 或 16，有效数据 1–4 字节|
|03|reg_read|addr、count 1–114，检查地址、数量和数据长度|
|03|reg_write|addr、values 1–114 个字，只发送，需独立读回|
|A1|load_reg_list|regs 每批 1–50 对，Janus 按大端字发送，参考辅助库按小端，现场未定版|
|10|work_mode|mode 0–6、非零已知 mask，区别于单字节 MPT|
|0C|start|slot_en、mask，启动采样|
|0C|stop|mask，停止指定功能|
|1C|switch_slot_func|slot、extra、mask、on，普通采样掩码均限非零已知位|
|17|chip_ctrl|ctrl 为 0x5A 或 0xC2–0xC4|
|12|fifo_thr|thr 为 3–800，越界拒绝|
|13|report_event|mask 不得超出 0x7F77，订阅成功不保证事件出现|
|26|ecg_cascade|op 1 配 value 0/1，op 2/3 配 0，只发送|
|05|package_test|data 1–232 字节，检查包含长度前缀的回送片段|
|10|mpt_enter|07，确认后稳定 300 ms|
|80|mpt_start|item 0–5，全部等待单字节 ACK，最长 10 s|
|83|mpt_status|00，返回 item 和 running，仅 FF 00 为空闲，FF 01 拒绝，限 1 s|
|81|mpt_result|00，返回 item、n 和 n 个小端 u16，须匹配已确认启动的测项及规定字数，FF 00 未发布，限 1 s|
|82|mpt_stop|00，等待单字节 ACK，限 2 s，确认后清除结果归属|
|10|mpt_exit|03，确认后稳定 200 ms|

**单步命令变更**　Lua 的 mpt_start（含 item 0）与 mpt_stop 均须使用 request。10 产测模式、80、82 仅单字节 00 成功，非零、空或多字节应答均拒绝并保留原载荷。启动下一项后不沿用上一项结果。未收到应答时保持等待，到期按原事务隔离。80 00 和 82 00 的发送与成功应答逐字节相同，必须确认链路无本地回显。单步操作不会自动轮询或判定。工程任务由服务层调度轮询。

|手工操作|收到的载荷 HEX|界面和后续操作|
|---|---|---|
|查询状态 83|FF 00|测项为“无”，运行状态为“已停止”。此时可读刚完成项的结果，不能据此判定该项通过|
|查询状态 83|02 00 或 02 01|分别显示测项 2 已停止、运行中。自动流程要等 FF 00，不能只看第二字节|
|读取结果 81|FF 00|结果未发布，等待后再次查询。禁止把 FF 当成测项或用零填充结果|
|空闲时停止 82|01|设备拒绝，当前命令行提示“设备拒绝”。不能把收到回包等同于已成功停采|
|活动时停止 82|00|停止确认，已启动项的结果归属失效，不能再用旧结果完成该项|

拒绝、超时和失败反馈只对应当前请求及选项。旧版 v0.6.10 与独立软件模拟器手工交互时，83 的 FF 00 已有回包，但界面灰色“运行中”会造成误读。上表给出当前代码的解析和处理规则，历史交互不能替代这一版的 GUI 验收。

1A conn_status、14 ecg_classification、2B bp_transfer、2C function_info 未开放为主动命令。0B 数据和 16 事件为接收方向。聚合设备信息、组合采集、原始发送、配置获取与批次任务不计为单条协议命令。36 个应用接口逐项差异见原稿 §8.2。

复核入口见 [类型目录](../../crates/janus-protocols/src/capabilities/mod.rs)、[RPC 编码](../../crates/janus-protocols/src/capabilities/rpc_operations.rs)、[µProtocol 编码](../../crates/janus-protocols/src/capabilities/operations.rs)、[协议表单](../../crates/janus-ui/src/pages/protocols/)、[Lua 绑定](../../crates/janus-services/src/lua_protocol.rs) 和 [事务层](../../crates/janus-services/src/app_service/protocol/transactions.rs)。

## 当前工具箱流程 · 仅 GH3220 合成演练

```mermaid
flowchart TD
  A[内置合成夹具或导入两份 JSON] --> B{版本、身份、阈值和夹具合法?}
  B -->|否| X[拒绝启动]
  B -->|是| C[准备并按固定顺序取启用项]
  C --> D{下一项}
  D -->|LPLCTR| E{人工确认环境切换?}
  E -->|确认| F[读取该项模拟值]
  E -->|超时或取消| J[记录错误或取消]
  D -->|其他项| F
  F --> G{按时返回且通道数匹配?}
  G -->|否或模拟掉线| J
  G -->|是| H{逐通道阈值通过?}
  H -->|是| C
  H -->|否| I[锁存失败]
  I -->|continue| C
  I -->|stop| K[清理离线状态]
  D -->|已完成| K
  J --> K
  K --> L[查看报告与原始通道值]
```

工具箱的计划和夹具各 ≤128 KiB，均为 version 1。夹具须声明 synthetic，型号、协议、固件与计划一致。运行中取消或关闭不会停止实体设备。结果只用于检查流程和门限。

## 在线任务总流程 · 工程构建的 MCU 路径

```mermaid
flowchart TD
  A[选择已绑定协议的设备和项目 YAML] --> B{预检并冻结配置}
  B -->|失败| X[拒绝本轮，零写入]
  B -->|通过| C{用户确认且设备空闲?}
  C -->|否| X
  C -->|是| D[锁定会话、连接代际、路由和任务 ID]
  D --> E{芯片}
  E -->|GH3036| F[M2 与零掩码准备，禁止自动转 App]
  E -->|GH3220 MCU| G[10 07 进入 MPT，不下载配置]
  F --> H[初始化、身份和已启用测量]
  G --> H
  H --> I{当前项}
  I -->|仅阈值失败| J[记录通道、规则和原值，锁存失败]
  J -->|continue| K{还有测项?}
  J -->|stop| M[进入唯一清理路径]
  I -->|通过| K
  K -->|有| L{下一项是 LPLCTR?}
  L -->|否| N[执行下一项]
  L -->|是| O{本轮环境已确认?}
  O -->|是| N
  N --> I
  O -->|超时或取消| M
  K -->|无| M
  I -->|硬错误、取消或失联| M
  M --> P[单列恢复结果和测项判定]
  P --> Q[原绑定页手工导出工程 JSON，不自动放行]
```

1. 同一会话只允许一个写任务。启动前检查绑定、当前路由、自动化、Lua 占用、录制、在途事务和命令间隔。运行期间禁止外部写入、重绑和开始协议 CSV。不同设备可各自推进。切页不改变归属，重测生成新任务，旧确认不能复用。配置快照保留摘要、项目版本、测项和阈值，固件标识与工装信息仍须另外记录。
2. 两芯片均按下表顺序执行。LPLCTR 即使单独启用，也须在启动该项之前暂停，按工位规程切换环境后由操作员确认。规程和标定值须经现场签认。
3. 通道采用首个匹配的 channel_rules，否则用 global_threshold。支持 lt、le、gt、ge、eq、ne、含端点 range 和 present。记录单位、有效性、实测值、阈值与失败原因。缺测、缺标定或无效分母不补零。continue 只影响是否继续，不能清除先前失败。

|顺序|测项|3036 模式 HEX|3220 item|3220 MCU 字数|核查要点|
|---|---|---|---|---|---|
|1|CHIP_INIT|01|0|1|结果首值 1 才初始化成功，命令 ACK 为另一层|
|2|CHIP_UID|02|1|16|全零与半段有效分别记录，按芯片处理|
|3|BASE_NOISE|04|2|4|四通道原始值与阈值|
|4|PPG_NOISE|08|3|24|逐通道噪声|
|5|LPCTR|10|4|24|保存配置单位和校准来源|
|6|LPLCTR|20|5|24|人工确认后才允许启动|

表内字数列只约束 GH3220 MCU。GH3036 初始化固定 1 字、UID 固定 16 字，四个测量项按 YAML 要求的通道数严格匹配，分别最多 20 字。独立模拟器默认的四项长度为 2、16、16、16，仅适用于该软件夹具。现场须核准实际固件的通道映射和标定。

## GH3036 MCU · 进入、初始化和 UID

```mermaid
flowchart TD
  A[冻结 YAML 和各启用测项的寄存器表] --> B{FG 宽度、命令能力、invoke 余量及会话状态合格}
  B -->|否| X[拒绝启动，零写入]
  B -->|是| C[M2 应答后等 100 ms，发送 S 零掩码停止请求]
  C -->|确认| D[FS 01 成功后等待 500 ms，再 FG 01]
  D --> E{恰 1 个字且值为 1}
  E -->|否| Y[记录失败并收尾，不转 App]
  E -->|是| H[FS 02 成功后等待 100 ms，再 FG 02]
  H --> I{恰 16 个字且未全零}
  I -->|否| Y
  I -->|是| J[按顺序分成前 8 字和后 8 字]
  J --> K{两段均至少一个非零字且规则通过}
  K -->|是| M[按序执行启用的测量项]
  K -->|否| L{记录通道失败，检查 fail_action}
  L -->|continue| M
  L -->|stop| Y
  C -->|超时或失联| Z[恢复未知，禁止后续写入]
```

1. YAML 可省略 compute_mode 或设为 probe。工程页按 MCU 执行，初始化和 UID 必须启用。每个测量项匹配一份配置，1–300 对，任何地址不得达到 0xFFFE。参考 YAML 中两个 32 通道 CTR 项超过 FG 上限，界面标出“超出 FG 返回上限”，不开放整轮运行。禁止截断通道或为通过预检擅改项目门限。
2. 安全 SEND 的 invoke 在一个连接内不复用。启动所需余量为 6 加上每个启用测量项的 5 和该项 L 批数。固定的 6 次对应 M2、准备 S、两次 FS、收尾 S、M0。FG 是无 invoke 的 CALL。余额不足时在 M2 前拒绝，应确认设备状态并重新连接。
3. 每笔 RPC 时限 2 秒，收到应答后至少间隔 100 ms 再发下一笔。空 FG 记为 unpublished，短包或返回字数不符记为 invalid_reply，全零 UID 记为 empty_uid。这些情况中止本轮。UID 的两段分别映射为通道 0、1，非全零时以 1 判定，全零段缺测且失败。模拟器默认前 8 字为 0xAAAA、后 8 字全零，只能判为失败；continue 允许保留这项失败后继续采集。
4. 当前在线任务不自动执行 App 的 W/R 探测或 eFuse 读取。原稿中写 0x0020 后读回、按型号读取 eFuse 并恢复寄存器的步骤仍需另行验证。断线、无应答或空数据不构成切换到 App 的授权。

### GH3036 单项时序 · MCU 已接入，App 在线采样待验证

```mermaid
flowchart TD
  A[选择启用项，必要时等待环境确认] --> B{锁定分支}
  B -->|MCU| C[FS 当前模式，等待 100 ms]
  B -->|App| D[预检当前配置]
  C --> D
  D --> E[D0 确认后开始下载]
  E --> F[L 每批最多 50 对，校验键和 invoke]
  F -->|成功且有余量| F
  F -->|全部成功| G[D1 确认结束]
  F -->|拒绝、超时或错序| X[中止，状态不确定需重连]
  G -->|失败| X
  G -->|成功| H{锁定分支}
  H -->|MCU| I[开启 TEST1，默认等待 3000 ms]
  I --> J[停 TEST1，等 1000 ms]
  J --> K[FG 同模式，校验通道数与原值]
  H -->|App| L[先挂本项原始 TEST1 收集器再开采]
  L --> M[满足窗口或到期后停采]
  M --> N[检查序号、有效样本、校准与算法]
  N --> O[按通道判定并记录]
  K --> O
```

**MCU 工程任务。** 每个测项重新发送 FS 并独立下载配置。D0 开始暂存，L 保留文件内原始顺序和重复地址，D1 才提交。TEST1 开关分别为 S(0x40,0) 和 S(0x40,1)。从开采应答开始等待，默认 3000 ms，可由该项 compute.timeout_ms 覆盖。停采应答后等待 1000 ms，再读同一模式 FG。短包和多余字均不截断为合格通道，保留已收到的字，通道值标为缺测。合法零值仍按项目阈值判断，采集时长须与固件实际统计窗口匹配。

**App 在线设计。** 此分支尚未从工程页运行。计划不发送该测项 FS/FG。默认上限 10 s，噪声以 100 Hz 跳过 200 帧、至少收 100 帧并检查连续尾段，CTR 默认跳过 0 帧、至少 100 帧。按 u32 回绕、时间戳和本项边界去重。已实现的离线原始 RX 分析见[App 单项原始 RX 离线计算](#app-单项原始-rx-离线计算)，不能从抽稀波形反算。

### GH3036 MCU 取消与收尾

```mermaid
flowchart TD
  A[取消或正常结束] --> B{有未完成的事务}
  B -->|有| C[等待本请求的匹配应答，不重复提交]
  C -->|超时、失联或状态不明| U[恢复未知，禁止继续写入]
  C -->|已确认| D{当前进度}
  B -->|无| D
  D -->|尚未提交 M2| N[未进入产测，直接结束]
  D -->|D0 已确认但 D1 尚未提交| U
  D -->|TEST1 已启动尚未停采| E[跳过剩余采集等待，显式停 TEST1]
  E -->|应答不明| U
  E -->|已确认| F[发送 S 零掩码停止请求]
  D -->|已进入且无未完成下载或采样| F
  F -->|已确认| G[等 100 ms，M0 退出]
  F -->|拒绝或超时| U
  G -->|已确认| H[记录退出确认，保留失败或取消原因]
  G -->|拒绝或超时| U
  U --> R[人工复核并重新连接]
```

下载中断后不发 D1 补交剩余部分。配置拒绝或状态不明时也不盲发 S 或 M0。在 TEST1 启动应答到达前取消，若收到成功应答，仍须发一次 S(0x40,1)。**S(0,1) 的应答不能证明所有采样已停止。** 独立模拟器保留零掩码不执行停采动作的行为。confirmed 表示本轮命令收尾已确认，不证明设备其他功能的物理状态。

## GH3220 MCU · 固件 MPT

```mermaid
flowchart TD
  A[YAML 选 MCU，无需 INI] --> B[10 07 确认，等 300 ms]
  B --> C[取启用项，item 5 先确认环境]
  C --> D[80 加 item，最多等 ACK 10 s]
  D --> E{单字节 00?}
  E -->|否| X[记录拒绝、格式错误或超时]
  E -->|是| F[83 00 查询状态]
  F --> G{状态}
  G -->|当前项仍非空闲| H{空闲预算剩余?}
  H -->|是| I[等 100 ms]
  I --> F
  H -->|否| X
  G -->|FF 01 或外项| X
  G -->|仅 FF 00| J[81 00 获取结果]
  J --> K{结果}
  K -->|未发布| L{发布等待不足 8 s?}
  L -->|是| M[等 100 ms]
  M --> J
  L -->|否| X
  K -->|错项、短包、字数不符| X
  K -->|完整| N{UID 首次全零?}
  N -->|是，仅一次| D
  N -->|否| O[检查初始化、UID 或通道阈值]
  O -->|还有项且允许继续| C
  O -->|结束| P[10 03 确认后等 200 ms]
  X --> Q[检查原会话和测项状态，进入异常清理]
```

83、81 单次各限 1 s。工程任务收到 80 确认后最多等待空闲 12 s，收到 FF 00 空闲后最多等待结果发布 8 s。轮询不重置截止时间。当前 item 的 running=0 仍非 FF 00。结果载荷为 item、n、2n 字节，FF 00 表示未发布，不能把已知 item 加 n=0 当成等待信号。UID 按小端解字，首次全零只重试一次，再次全零必须失败。没有请求序号，同一 item 的旧包仅凭载荷无法辨别，在线保留超时隔离。

## GH3220 App · 在线设计，当前仅预检和离线计算

```mermaid
flowchart TD
  A[YAML 选 App] --> B{强制 UID 或 INI 缺失、错型、冲突?}
  B -->|是| X[预检失败，零写入]
  B -->|否| C[核对版本、最大包长、已开功能与 1A]
  C --> D{固件版本非空且链路值为 0?}
  D -->|否| Y[停止任务并记录原因]
  D -->|是| E[UID 标为不参与，取下一个测项]
  E --> F[确认环境、检查本项 INI 与端序证据]
  F --> G[A1 每批最多 50 对]
  G -->|非零或超时| Y
  G -->|还有批次| G
  G -->|全部确认| H[普通 10 模式 2，mask 0x0003]
  H --> I[挂收集器，0C 开采，slot_en 为 0]
  I --> J[仅取 0B 功能 0，检查 u8 帧号和窗口]
  J --> K[0C 停本项采样]
  K --> L[映射 RAW、算法 IPD、AGC 和 LED 后计算]
  L --> M[逐通道判定]
  M -->|继续| F
  M -->|完成| N[核实停采与软复位结果]
```

每个启用项先 cross_check 并确认 SensorType=GH3220。噪声默认 3000 ms，CTR 默认 1500 ms，可按已校验的 compute.timeout_ms 覆盖。功能 1 即使同时上报也不计入本项。1A 和 A1 仍有待核验的协议差异，此路径不可放行。

## 异常收尾与归档

```mermaid
flowchart TD
  A[正常结束、取消、超时或断线] --> B[冻结终止原因，拒绝新步骤和旧确认]
  B --> C{仍是原连接且应答可区分?}
  C -->|否| D[不再发命令，恢复未知，要求人工复核]
  C -->|是| E{执行路径}
  E -->|3036 MCU| F[如有必要先显式停 TEST1，再 S 零掩码和 M0]
  E -->|3220 MCU| G{仍可能有活动测项?}
  G -->|是| H[82 00 等 ACK 最多 2 s]
  G -->|否| I[退出 MPT]
  H -->|可安全退出| I
  H -->|状态不明| D
  F --> K[分别记录操作和恢复结果]
  I --> K
  D --> K
  K --> L[核查工程记录，原绑定页可手动导出]
```

GH3220 MCU 退出不另发普通 0C 或复位。工作区关闭不能替代取消和收尾。实际可导出的字段见[工程记录](#保存两种芯片的-mcu-工程记录)。正式归档仍需补齐设备、固件和工位信息，验证复测、追加、换日及写失败。计划中 GH3036 文件按 factory_芯片_项目_日期.csv 命名，GH3220 的 24 通道扩展到 32 列时余下 8 列留空，保留 mpt_counts、mpt_error、mpt_sampling_ms。回放、合成演练与真机统计分开。

## 回放与验收

### 2026-12-28 Windows 原生软件模拟器回归

Janus COM10 与独立模拟器 c25aec7 COM9 使用 ELTIMA 虚拟串口对，115200、8N1、无流控。每个独立用例启动新实例并核实版本。以下记录只覆盖模拟器 MCU，不证明电气时序、实际寄存器效果或光学精度。不要对真实设备执行这些测试。

|场景|GH3036|GH3220|
|---|---|---|
|AppService 单指令|16 笔通过，含空 FIN、0 地址读取、0x20 写回读和 M2/M0|7 笔 MPT 通过，含 FF 00、空闲停止拒绝及采集中停止|
|正常六项|完整 UID，19.98 秒，字数 1/16/2/16/16/16|11.86 秒，字数 1/16/4/24/24/24，不下载配置|
|取消|前两项完成，取消后收尾确认|前两项完成，取消后收尾确认|
|fail 2|底噪超限，锁定失败|底噪超限，锁定失败|
|short 3|PPG 返回 15 字，标记 InvalidReply|PPG 返回 23 字，拒绝该结果|
|reject 4|未收到 FS 确认，恢复未知|设备拒绝，退出确认|
|timeout 5|未收到 FG，恢复未知|收到 05 00 空结果，判拒绝，不能记作无响应|
|半段 UID|默认占位后半段全零，继续策略完成六项且整体失败|该双段规则不适用|

13 个整轮用例的模拟器日志均记录非法 TX 帧数为零。对应测试入口为 [GH3036 单步](../../crates/janus-services/tests/gh3036_single_sim.rs)、[GH3036 整轮](../../crates/janus-services/tests/gh3036_mcu_sim.rs)、[GH3220 单步与整轮](../../crates/janus-services/tests/gh3220_mcu_sim.rs)，默认忽略。输入、启动要求和期望值见各文件开头和断言。

隔离工程 GUI 实测 GH3220 单步进入后查询，FF 00 呈现「无」「已停止」。空闲停止应答 01 时，停止行出现「设备拒绝」。退出后从只有 YAML 的目录导入，确认无回显、运行、确认环境切换，六项均完成。另存 JSON 后读回 source=engineering_mpt、recovery=confirmed，结果字数与上表一致，含人工等待的总耗时 19537 ms。

隔离工程 GUI 实测 GH3036，使用完整 UID 夹具。模拟器日志为 41 对 RX/TX，非法 TX 为零。前五次交互依次为版本 SIM-GH3036-MCU、底噪 FG(4) 空 FIN 显示「未完成」、寄存器 0 读 1 字返回 0x4B4A、切换至产测、返回 MCU 在线。第一次点切换后取消，没有多发模式帧。

随后在同一绑定导入 YAML 和四份各含一对寄存器的配置。确认框列出 COM10、项目和版本，并提示写入寄存器表。运行至 LPCTR 后界面等待环境确认，点击确认才继续 LPLCTR。余下 36 对交互以停采、M 0 收尾。六行均为 PASS，导出 JSON 读回 source=engineering_rpc_mcu、耗时 27104 ms、恢复 confirmed、清理无错误。原字数依次为 1、16、2、16、16、16。UID 的两个存在性判定均为 1，原字分别为 0x0101–0x0108 和 0x0201–0x0208。以上为软件夹具数据，不能用于光学校准。

在 Janus 根目录执行以下 PowerShell 命令。示例程序只读标准输入，输出 JSON 到标准输出，错误时返回非零退出码。输入最多 128 KiB。

```powershell
$fixtures = 'crates/janus-protocols/examples/fixtures'
Get-Content -Raw "$fixtures/mpt.json" | cargo run --locked -q -p janus-protocols --example factory_replay
Get-Content -Raw "$fixtures/download.json" | cargo run --locked -q -p janus-protocols --example factory_replay
Get-Content -Raw "$fixtures/gh3036-mcu.json" | cargo run --locked -q -p janus-protocols --example factory_replay
cargo test --locked -p janus-protocols --example factory_replay
```

- [MPT 样本](../../crates/janus-protocols/examples/fixtures/mpt.json) 使用已分帧的十进制数组，tx/rx 依次为相对毫秒、操作码、载荷。environment 为本次环境确认的相对毫秒。按 items 顺序校验，输出六组小端原值、重试标志和预计稳定时间。将首个 128 应答改为空数组应报 invalid ACK。等待空闲时可在两次交换之间插入 {"cancel":400} 表示第 400 ms 取消，此后必须有 82 和退出的完整应答，输出 cancelled_item 标明中止测项。未模拟在途取消、并发、CRC、生产阈值或现场环境。
- [下载样本](../../crates/janus-protocols/examples/fixtures/download.json) 的 regs 为地址和值，replies 为键和已解帧的控制参数。回放从 invoke 1 起连续编号，调用生产编码和匹配器，输出 D0、逐批 L、D1 的请求字节。将第二个回复末字节改为 1 应在第二步失败。尚未覆盖真实配置文件解析与在途并发。
- [GH3036 MCU 样本](../../crates/janus-protocols/examples/fixtures/gh3036-mcu.json) 包含 13 笔合成事务。每笔提供相对毫秒 tx_ms、rx_ms，请求 key、params、安全 SEND 的 invoke，以及独立的 reply_key、reply。请求参数与生产编码结果逐字节比较，返回由生产匹配器核验。测试夹具假定每次仅有一个在途请求，普通 CALL 不能依据键识别同键旧回复。输入已经解帧，不能验证串口校验和。
- 回放从 M 2、等待 100 ms、S(0,1) 开始。全停只开放离线专用预览，普通 S 的零掩码仍被拒绝。初始化要求 FG 01 恰为一个字且值为 1，UID 要求 16 个字且前后各 8 个字均非全零。随后按 items 的 mode 递增执行 FS、D0、L、D1、TEST1 开停和 FG。sampling_ms 从开采确认算起，LPLCTR 需在前一项完成后、FS 前提供 environment_ms。当前 FG 仅 1–20 字，32 通道 CTR 拒绝整轮，不能截断。夹具只核对协议与时序，不执行阈值判定、取消清理或自动 App 回退。
- 三份样本均按原稿 §3、§8 与 Janus 源码合成，未采自设备，固件版本未知。程序输出 source=offline，无生产 PASS。真实验收需另存脱敏请求和应答、配置、原始 TEST1/0B、固件标识、参考判定及 CSV。

|计划项|已具备的证据|下一道验收条件|
|---|---|---|
|A1、A2 部分|GH3036 清单、0/1/50/51/300/301 对拆批、拒绝与旧 invoke 回放，M 和 S 零掩码工程时序、D1 拒绝后隔离|真机复核模式、实际停采、文件批次与恢复处置|
|J32-1、J32-4 部分|六项合成时序和服务层状态机，覆盖拒绝、全零 UID、错项、缺字、截止时间、环境门槛、取消和退出失联|补真实 MPT、A1、INI、0B、CSV 及停止和退出异常样本|
|J32-2|已修正生产匹配器、事务、Lua 和串口样本，回环验证拒绝、错项和无回复截止时间|复测无回显硬件，核对固件行为|
|A3、B1、B2 部分|共享原始 RPC 样本与读取游标、协议标签字段选择、拖动与模板往返，验证交错、无 ID、回绕、清空、双连接隔离和内存计费|重启自动恢复与显示延迟测量|
|F1、J32-3/6 部分|解析两份参考 YAML，按芯片选择寄存器表、按通道判定，离线 GH3220 MCU 报告列序测试|正式归档、A1 端序和下游对照|
|F2–F5、P1–P2、J32-5/7 部分|双芯片 MCU 独占与工程页、终态 JSON 和单轮 CSV、双芯片 App 单项离线计算、GH3036 MCU 回放和配置比对|双芯片 App 在线任务、算法基准、自动化授权及报告对照|
|V1、J32-8|未做真机放行|同一 DUT 分次比对，逐链路记录正反例，稳定性和工装容差见原稿 §6.3、§9.3|

### 首轮验证记录

- 修改前在生产编码器运行 mpt_receipts_and_results_follow_item_contract，初始化帧 AA 11 80 01 00 78 的等待应答断言失败。修复后同一用例通过。服务层使用本机 TCP 回环与生产事务，测试拒绝、错项、停止后失效和无回包。超时边界通过指定观察时间验证，未真实等待 10 秒。
- GH3036 的 ProtocolRecord.rpc 保存原始解码样本，包含可选功能 ID、u32 帧号、原始时间、槽配置、算法、标志和 AGC 字对。版本和代际随 StreamBinding 保留。历史按向量实际分配容量计费，共享样本不改旧波形列序或 CSV。此处没有接入在线收集器或仪表盘。
- Windows 本地协议库 117 项、服务库 297 项、离线回放 6 项通过。服务库另有 1 项忽略。串口测试 1 项通过，2 项需要显式选择端口，未执行。旧版串口记录不能替代本轮验收。未使用实体设备、未测试其他桌面平台。

## YAML 预检与离线通道判定

指定一份本地配置和期望芯片。以下命令中的 $config 指向存放配置的目录。仅传 YAML 时不扫描目录，额外传 `--register-dir DIR` 时输出文件摘要、数量和拆批结果。MCU 即使提供目录也跳过读取。所有预检命令均不写设备。

```powershell
cargo run --locked -q -p janus-tools --example factory_check -- gh3036 "$config/factory_config_GH3036.yaml"
cargo run --locked -q -p janus-tools --example factory_check -- gh3220 "$config/factory_config_GH3220.yaml"
Get-Content -Raw crates/janus-protocols/examples/fixtures/mpt.json |
  cargo run --locked -q -p janus-protocols --example factory_replay |
  cargo run --locked -q -p janus-tools --example factory_check -- gh3220 "$config/factory_config_GH3220.yaml" --replay
```

- 单文件上限 128 KiB。预检输出项目、版本、文件 SHA-256、路径选择、步骤、计算参数及每通道实际规则。拒绝重复键、未知字段、错误型号、越界通道、非法阈值和未覆盖的通道。GH3220 MCU 固件字数固定，App 要求显式禁用 UID。GH3036 走探测路径，fg_over_limit 列出超过当前 FG 返回能力的测项。
- --replay 只接收完整、未取消的 GH3220 MCU 离线结果。先校验全部项目及字数，再按首个匹配规则判定。stop 在首个失败处停止判定，continue 保留失败并继续。进程成功仅表示完成分析，需查看 thresholds_met、evaluated、planned 和 rows。UID 每个字按高字节在前输出。输入未做来源认证，禁止用作生产放行。
- 使用 ComBridge config/factory 中的两份 YAML 实测，各解析 6 项。GH3036 的 LPCTR、LPLCTR 各要求 32 通道，超过当前 FG 的 20 字上限。GH3220 的合成回放在第 3 项底噪触发 stop，输出 3/6 和 false，符合该文件阈值。此处只验证参考配置和合成数据，未确认配置适用于具体设备。

### GH3036 MCU 回放与实际配置比对

使用[合成 YAML](../../crates/janus-protocols/examples/fixtures/gh3036/project.yaml) 和[一对寄存器的配置](../../crates/janus-protocols/examples/fixtures/gh3036/base_noise.config)验证整个离线流程。两份文件仅用于回放，不得用于写入设备。

```powershell
$dir = 'crates/janus-protocols/examples/fixtures/gh3036'
$trace = Get-Content -Raw "$dir/../gh3036-mcu.json" | cargo run --locked -q -p janus-protocols --example factory_replay
if ($LASTEXITCODE) { throw 'RPC replay failed' }
$trace | cargo run --locked -q -p janus-tools --example factory_check -- gh3036 "$dir/project.yaml" --rpc-replay $dir
```

```mermaid
flowchart TD
  A[gh3036-mcu 事务记录] --> B{生产编码与回复匹配、计时均通过}
  B -->|否| X[拒绝输入，非零退出]
  B -->|是| C[输出 offline，保留测项、寄存器顺序和 FG 原值]
  C --> D{项目 YAML 启用项、通道数和 UID 双段检查一致}
  D -->|否| X
  D -->|是| E[仅读当前项目扩展名以 config 结尾的寄存器表]
  E --> F{逐对地址、值和先后次序一致}
  F -->|否| X
  F -->|是| G[按 YAML 判定各通道，记录项目与寄存器文件摘要]
  G --> H{所有通道达标}
  H -->|否| I[thresholds_met 为 false，检查失败通道]
  H -->|是| J[thresholds_met 为 true，仅代表离线数据符合规则]
```

本例预期 **thresholds_met 为 false**。底噪限制为小于 2，索引 0 的原值 1 通过，索引 1 的原值 2 失败。进程正常退出只表示分析完成。UID 行的两个 1 是两段有效标记，报告不回填原始 UID。回放中间 JSON 是未签名的离线输入，不能证明设备身份或写入生效。

### App 单项原始 RX 离线计算

每次只输入一个已分离测项的二进制 RX 文件，不能混入 TX、文本十六进制或其他测项。支持已启用的 `base_noise`、`ppg_noise`、`lpctr`、`lplctr`。GH3036 由调用者确认采样来自 App 分支。GH3220 要使用 App YAML，MCU 无需此步骤。

```sh
cargo run --locked -q -p janus-tools --example factory_check -- gh3036 project.yaml --samples base_noise noise.bin
cargo run --locked -q -p janus-tools --example factory_check -- gh3220 app.yaml --samples lpctr ctr.bin
```

```mermaid
flowchart TD
  A[单项 RX 最多 8 MiB] --> B{生产协议解码器}
  B -->|GH3036| C[仅 TEST1 ID 6，最近 16 帧按帧号和时间戳去重]
  B -->|GH3220 App| D[仅功能 0，按原通道索引取 raw 和 algo]
  B -->|诊断或残帧| X[拒绝分析]
  C --> E[按帧号回绕检查断点，保留缺测位置]
  D --> E
  E --> F{满足跳过量、最少帧数及连续性要求}
  F -->|否| X
  F -->|是| G{测项}
  G -->|噪声| H[完整 RAW 预热及高通滤波，取末段总体标准差]
  G -->|CTR| I[末段平均 IPD，缺失时按 RAW 和增益换算，再除以 LED 电流]
  H --> J[逐通道应用 YAML 规则，列出无效原因]
  I --> J
  J --> K[输出 offline JSON 和配置摘要]
```

- 窗口上限 10 万帧、100 万通道单元。默认取末 100 帧，噪声默认先积累 200 帧。要求连续时末段必须连续，断点计入 gaps。噪声按默认 100 Hz 或指定采样率做七阶 0.5 Hz 高通。
- CTR 优先使用完整 IPD 序列，pA 转 nA。回退 RAW 时 GH3220 扣除 8388608，GH3036 偏移为零。GH3036 优先用末帧 AGC 电流，缺失才使用 YAML。GH3220 需要已标定的 led_current_ma，不能用相对驱动码代替。缺增益、缺 RAW 或无有效电流时检查 invalid，不能补零。
- GH3220 F0 窗口中途改变通道掩码会拒绝计算，即使通道数不变。独立合成参考向量的噪声为 30.046941188502064 µV，离线输出 30.046941188417716 µV，绝对差小于 1e-7 µV。RAW 与 IPD 的 CTR 参考值分别为 0.7311912143931669 和 −0.5915588235294118 nA/mA。此误差检查仅适用于[计算回归](../../crates/janus-tools/src/factory/compute.rs)，不属于工位容差。
- 噪声按 uV、CTR 按 nA/mA 准备阈值。unit 仅为配置标签，不执行换算。该路径验证解码与运算，无法证明寄存器生效、光环境正确或整机合格。

### 离线 CSV 与正式归档的边界

将上述最后一条管道的 --replay 改成 --replay-csv，可从标准输出取得带表头的一行结果。只有离线回放使用此入口。不会自动创建或追加生产文件。

|列号（从 1 起）|内容|
|---|---|
|1–8|绝对时间两列留空，结果只用 OFFLINE_OK 或 OFFLINE_FAIL，随后为错误码、offline、初始化值、mcu 和 64 个十六进制字符组成的 UID|
|9–12|底噪 0–3|
|13–108|每个通道依次写 PPG、LPCTR、LPLCTR。固件通道 0–23 原样保留，24–31 留空，未判定项留空|
|109–111|mpt_counts、mpt_error、mpt_sampling_ms。统计已判定项，从发起 80 到收到空闲 83 计时，含 UID 重试，不含等待发布和环境确认。旧记录无时长留空。阈值失败写 error_code，不伪造 MPT 通信故障|

参考 YAML 与合成样本联跑时，首个底噪值 513 超过通道 0 门限，结果为 OFFLINE_FAIL，mpt_counts 为 chip_init=1;chip_uid=16;base_noise=4，累计 315 ms。该时间来自合成时间线。

### GH3036 MCU 状态机验收边界

[GH3036 状态机](../../crates/janus-services/src/factory_rpc.rs) 的 8 项测试使用合成应答和单调时钟推进，执行 `cargo test --locked -p janus-services --lib factory_rpc::tests`。完整六项用例按 51、1、50、300 对配置逐批核对，覆盖不同采样时限和 LPLCTR 环境确认。其余用例检查半段有效 UID、短包、空 FG、取消、D1 拒绝、旧请求和退出失联。它们不连接串口，也不证明 AFE 已采集。

[独立 GH3036 模拟器验收入口](../../crates/janus-services/tests/gh3036_mcu_sim.rs) 默认跳过。只允许在已核实的隔离虚拟串口对上运行，先通过版本查询确认软件对端，再观察命令和结果。使用默认占位 UID 时，六项可按 continue 跑完但本轮必须失败。完整 UID 夹具只能验证软件通过路径。独立模拟器的 reject 场景抑制 FS 应答，timeout 场景抑制 FG 应答，二者均应中止后续写入，不能当作有明确拒绝码或合法空 FIN。

### GH3220 MCU 任务状态机和共享读取的验收边界

```mermaid
flowchart TD
  A[绑定会话、连接代际、路由、任务号与配置] --> B[选择下一条类型化命令]
  B --> C[调用方提交并登记请求号]
  C --> D{完成事件与本次归属和请求一致?}
  D -->|否| E[忽略旧事件，保留原截止时间]
  E --> D
  D -->|是| F{请求结果}
  F -->|超时、失联或恢复应答不明| G[恢复未知，停止写入]
  F -->|有效拒绝或主动取消| H[保留首个原因，判断是否需停止测项]
  F -->|确认| I{下一状态}
  I -->|仍有步骤| B
  I -->|等待环境| J{本轮 120 秒内确认?}
  J -->|是| B
  J -->|否| H
  I -->|完成| K[退出并等待 200 ms]
  H -->|仍活动且应答可区分| L[停止并等待确认]
  H -->|已空闲| K
  L -->|确认| K
  L -->|不确定| G
  K -->|退出已确认| M[记录恢复结果和各项失败]
  K -->|失联| G
```

[服务状态机](../../crates/janus-services/src/factory_mpt.rs) 由[任务管理器](../../crates/janus-services/src/app_service/factory_jobs.rs)按会话、代际、路由和任务号调度。测试通过本机 TCP 回环连接 Janus 事务层，执行初始化、UID、底噪、环境确认、LPLCTR 和退出。另用指定观察时间覆盖超时、UID 重试、取消与迟到回复。双连接测试验证同设备写入和重绑受限，另一设备独立推进。两项最小任务逐帧核对 10、80、83、81、80、83、81、10，没有配置下载。

六项正常路径另用 `cargo test --locked -p janus-services --lib full_mcu_run_is_command_only` 逐帧比对 AppService 的实际 TCP 输出。对端每次立即返回空闲和已发布结果，共 20 笔，依次为 10 进入、六组 80/83/81、10 退出。确认第 5 项完成后只接受一次环境确认，六项结果字数依次为 1、16、4、24、24、24，退出后没有额外字节。出现忙、未发布、重试或取消时命令数会变化。全程不需要寄存器文件。

复核 ComBridge 的四份 GH3220 测试 INI 时使用了切换为 App 且关闭 UID 的临时 YAML。底噪、PPG Noise、LPCTR、LPLCTR 分别取到 48、107、96、90 对，拆批为 48、50+50+7、50+46、50+40。GH3036 仅使用合成 Register_List 验证。本轮未向硬件发送配置。

[仪表盘读取层](../../crates/janus-services/src/app_service/protocol/dashboard.rs) 按会话、绑定与路由共享有界记录。未识别功能 ID 单独分组。趋势使用记录序号，缺测和帧号跳变产生断点。暂停只冻结显示窗口，恢复时记录已被淘汰的行数。双连接测试使用本机 TCP，未测原生界面、硬件吞吐或显示延迟。
