# Janus 正式 UI 文案白名单

白名单依据用户确认的需求与原型。下表以功能角色覆盖中英文对应词和同一控件的状态变体；不是允许加入同义副标题或说明的模板。正文不得重复状态栏。占位节点应为空、显示图标或显示骨架。无法与下表及明确需求同时对应的文字不渲染。

| 页面/区域 | 可见文案（含等义英文） |
| --- | --- |
| 窗口外框 | Janus 产品名；主页、串口、BLE、TCP、RTT、MQTT、设备协议、绘图、工具箱、设置；已打开的设备、文件和功能的 Tab 名；搜索操作、当前语言和外观模式。图标可用非可见无障碍名称。 |
| 日志解析 | 分隔格式 / Delimited format、按列 / By column、按字段名 / By field name、字段映射 / Field mapping、前缀处理 / Log prefix、整行 / Whole line、标记之后 / After marker、正则捕获 / Regex capture、前缀标记 / Prefix marker、载荷正则 / Payload pattern |
| 主页 | 已要求的入口名称、设备与文件列表内容；不放介绍语、版本信息或空列表文案。 |
| 设备连接 | 连接串口、连接配置 / Connection configuration、已连接设备 / Connected devices、扫描与连接、新建连接、连接、断开、扫描、刷新；端口、波特率、数据位、停止位、校验、流控、设备名、地址、主机、端口、TLS、CA、Client ID、用户名、密码、Notify、Write 及 UUID 等实际参数名和选项；已发现的真实设备名称及地址。 连接记录 / Connection history、监听记录 / Listener history、连接记录不可用 / Connection history unavailable；记录选择器显示实际主机、端口、协议及客户端 ID。 |
| RFC 2217 服务端 | RFC 2217 服务端 / RFC 2217 Server、监听地址、端口、串口、波特率、数据位、校验位、停止位、刷新、开始/停止监听及对应英文；串口真实名称、厂商；复用 RFC 2217 信任网络提示。仅状态栏：实际监听地址和端口、选中串口、实际远端地址、监听中、协商中、已连接、已停止、桥接错误、扫描失败 / Scan failed、串口不可用 / Port unavailable、RFC 2217 参数无效、RFC 2217 服务端启动失败及对应英文。 |
| RFC 2217 客户端 | RFC 2217 客户端 / RFC 2217 Client、主机、端口、波特率、数据位、校验位、停止位、连接及对应英文；无加密或认证，仅用于可信网络或 VPN / No encryption or authentication. Use a trusted network or VPN.；仅状态栏显示 RFC 2217、已确认的串口参数、RFC 2217 参数无效 / Invalid RFC 2217 parameters、RFC 2217 连接失败 / RFC 2217 connection failed。 |
| J-Link RTT 桥接 | 侧栏 RTT、固定页签 新建连接 / New connection、连接 RTT / Connect RTT、J-Link 和本机端点、端口 / Port、端口范围校验、RTT 加本机端点的标签名称；复用设备收发控件与连接状态；连接失败显示 RTT 连接失败 / RTT connection failed。 |
| RTT USB 直连 | J-Link 桥接 / J-Link Bridge、USB 直连 / USB Direct、USB 探针 / USB probe、选择探针 / Select probe、扫描探针 / Scan probes、未找到可用探针 / No available probes、芯片型号 / Target chip、核编号 / Core index、控制块地址（0x…）或 ELF 路径 / Control block address (0x…) or ELF path、选择 ELF / Choose ELF、读取通道 / Read channels、额外 Up 通道（逗号分隔） / Additional Up channels (comma-separated)、Up 通道 / Up channel、Down 通道 / Down channel、禁用 / Disabled、请检查芯片、核、控制块和通道 / Check chip, core, control block and channels、defmt、defmt 需选择 Up 通道及匹配的 ELF / defmt requires an Up channel and a matching ELF；显示实际探针标识、通道号、名称和缓冲区大小。 |
| TCP 服务端 | 客户端 / Client、服务端 / Server、监听地址 / Bind address、端口 / Port、开始监听 / Start listening、此地址允许未验证的客户端连接 / This address permits unauthenticated clients、停止监听 / Stop listening、客户端列表（真实对端地址）；仅底部状态栏显示实际监听地址和端口、连接数、已停止、监听失败、监听地址或端口无效及对应英文。 |
| MQTT 订阅 | 订阅筛选器 / Subscription filter、取消订阅 / Unsubscribe、等待确认 / Awaiting confirmation、订阅筛选器无效 / Invalid subscription filter；新建订阅 / New Subscription、本地别名 / Local alias、订阅 / Subscribe、保存 / Save、自定义颜色（HEX） / Custom color (HEX)、选择自定义颜色 / Pick custom color、编辑颜色 / Edit color、清除主题筛选 / Clear topic filter；接收格式 / Receive format、Plaintext、JSON、Base64、Hex、CBOR、MsgPack；MQTT 5：订阅选项 / Subscription options、订阅标识符 / Subscription Identifier、不接收本地发布 / No Local、保留发布标记 / Retain as Published、保留消息处理 / Retain Handling、每次订阅 / Every subscription、仅新订阅 / New subscriptions only、不发送 / Never send、用户属性 / User Properties、名称 / Name、值 / Value、添加属性 / Add property、移除属性 / Remove property；保留实际消息主题，不用订阅筛选器替换。 |
| MQTT 连接 | 传输 / Transport、TCP、TLS、WS、WSS、路径 / Path；EMQX 测试配置 / EMQX Test Preset；“仅填入公共明文连接配置，请勿发送敏感数据。” / “Fills a public, unencrypted connection preset. Do not send sensitive data.”仅控件提示；协议版本 / Protocol version、3.1.1、5、会话过期时间（秒） / Session Expiry (s)、清除启动 / Clean Start；“关闭时，会话过期时间须大于 0。” / “When off, Session Expiry must be greater than zero.” 仅控件提示；会话过期 / Expiry 仅底部状态栏；连接记录选项可显示配置的非零过期秒数（如 30s）、保活（秒） / Keep Alive (s)、清除会话 / Clean Session、用户名 / Username、密码 / Password、允许明文发送凭据 / Allow sending credentials without encryption、遗嘱 / Will、遗嘱主题 / Will topic、遗嘱内容 / Will payload、QoS、保留 / Retain；进程内恢复 / Same-process recovery；“断线后使用同一客户端 ID 尝试恢复一次。重启应用不会恢复。” / “Tries once with the same Client ID after connection loss. Does not resume after app restart.” 仅控件提示；已恢复会话 / Session present、新会话 / New session、恢复中 / Recovering 仅底部状态栏。 |
| 设备会话 | 波形 / Waveform、协议弹窗保存 / Save、收发记录、保存/记录、保存路径、ASCII/文本与 HEX/原始文件格式、VT100 屏幕 / VT100 screen（UART 独立交互视图）、ANSI/VT100 转义序列支持（仅 SGR 颜色） / ANSI/VT100 Escape Sequence Support (SGR colors only)、暂停/继续、清屏、查找、导出、显示/收起选项、连接参数、接收设置、发送设置、本次参数及下次连接入口、发送、发送历史、循环发送、重发间隔（10–60000 ms）、结束符、字符编码、时间戳、自动跟随及其已要求的显示选项；RX UUID、全部 UUID、发送到、实际选中或收到的特征；MQTT 的消息、主题、订阅、发布、QoS、保留，以及筛选时的匹配数。真实收发内容原样显示。 |
| 设备日志查找 | 查找 / Find、规则 / Rule、普通 / Normal、扩展 / Extended、正则 / Regex、全部 / All、任一 / Any、区分大小写 / Match case、添加规则 / Add rule、删除规则 / Remove rule、应用 / Apply、清除筛选 / Clear filter、关闭 / Close；允许定位到相应规则的简短校验错误，不展示原始正则引擎诊断。 |
| 协议 | 设备绑定、实际设备和协议名称、RX/TX 选择、配置/试解、采样、芯片、寄存器等已定义命令分组及声明中的实际入参与输出；实际命令响应、当前录制的功能和实际文件路径、录制与文件操作。内部绑定代号和解析统计不放正文。 |
| 绘图 | CSV 导入、当前标签的完整文件名或功能与设备名、协议数据源、设备传输类型和实际名称、可用功能和字段、打开绘图、打开全部功能、列映射、跳过行数、预览、CSV 预览 / CSV preview、整图 CSV 预览 / Chart CSV preview、另存 CSV… / Save CSV as…、关闭 / Close、重载、播放/暂停、通道、坐标轴、图例、选区、X 偏移、画布、图表工具和导出；RAW、ACC、Algo、Frame ID、Min/Max/Avg/Diff 及实际数据、轴刻度和单位。帧序号、累计计数与源状态放底栏。 |
| 工具箱 | 已要求的工具名称、参数、动作和功能结果（如 HEX、CRC、测速、定时、收发回环）；不显示实现状态、测试用数据或开发路线。 |
| 设置与关于 | 已要求的设置分类、字段、可选值、语言、主题/材质、字体/字号、文件路径、保存/恢复/应用等必要控件；「关于与更新」（无应用内更新时为「关于」/ About）按单独需求保留品牌、简短产品简介、版本/平台、许可证、复制版本、开源库 / Open-source libraries（位于页面最后；数量、实际库名与版本、所采用的许可证、内嵌资源 / Bundled asset、上游许可声明 / Upstream license declaration、展开后的原始许可证与声明或明确标注的 SPDX 参考正文 / SPDX reference text）、更新通道、自动检查、检查结果与时间、GitHub 发布入口、隐私说明 / Privacy policy、欢迎页、设置文件、记录目录和卸载说明；反馈展开区保留脱敏预览、日志与文件名称选项、刷新、GitHub 问题/建议、复制、保存文本、日志定位及用户指定的公开邮箱。诊断内容不自动复制、上传或发送。其他页面仍遵守原白名单。 |
| 底部状态栏 | 仅当前页面或 Tab 所需的身份与状态：选定设备/协议/数据源、配置、连接/扫描/记录/暂停、RX 缓存量及累计量（按实际数据使用字节、帧、消息或实时采样点）、TX 字节、非零通讯及录制错误、离线图表采样点与帧状态和已要求的时钟。无关的全局开发模式或计数不显示。默认不为零值诊断另加文字。 |
| 操作结果与确认 | 仅要求中的真实操作结果、会改变下一步的具体失败、用户明确要求的确认或按需提示。协议 CSV 允许显示分类后的写入失败和对应操作，例如更换不可写目录、释放磁盘空间或检查连接；不展示原始系统错误。禁止把原始内部错误栈、对象或诊断日志传给正文；空态不是错误，不写额外文案。 |

动态内容仅来自用户输入、明确打开的文件、所选实体、实际设备/协议返回值或已要求展示的状态。示例与调试专用入口应与正式版本隔离，不能将其文本或数据当作正式界面默认内容。代码注释、测试断言、日志与文档均不属于可见白名单。

## 本轮确认的操作名

- 硬件串口线路指示：CTS、DSR、DCD、RI、DTR、RTS；悬停及无障碍状态：输入 / Input、输出 / Output、有效 / Asserted、无效 / Deasserted、未知 / Unavailable。侧栏收起时，收发栏提供参数 / Parameters 图标。侧栏和参数弹窗的线路按钮仅显示 DTR、RTS、Break 和读取图标，切换状态以主题样式表示；悬停或辅助技术使用完整操作名称，包括读取线路状态 / Read line status。

- Settings: 保存并应用 / Save and apply; 仅本次应用 / Apply for this run; 可读性与动效 / Readability and motion。侧栏默认值 / Sidebar defaults、启动时主侧栏 / Main sidebar on startup、新设备会话侧栏 / Sidebar in new device sessions、收起 / Collapsed、展开 / Expanded；收发默认值可用按设备 / Transport default、发送格式 / Send format、字符编码 / Character encoding、对应的五种编码、ANSI/VT100 颜色 / ANSI/VT100 colors。
- Plot: 选择本地CSV文件 / Select a local CSV file; 打开 CSV / Open CSV; 查看当前图 / Show current plot.
- Toolbox: 选择记录会话 / Choose a recording session; 返回工具箱 / Back to tools.
- BLE 扫描：扫描时长 / Scan duration；停止扫描 / Stop scan；当前时长及发现设备的实际数量。
- 存储：存储根目录 / Storage root；选择 / Choose；选择存储根目录 / Choose storage root；无法选择目录 / Could not choose the folder；数据目录 / Data folder；日志目录 / Log folder；应用日志目录 / Application log folder；应用日志级别 / Application log level；等级 Off / Error / Warn / Info / Debug / Trace；打开 / Open；应用日志无法写入 / Cannot write application logs；无法打开目录 / Could not open the folder。
- OTA：SMP / MCUmgr 升级、Goodix 升级、固件、选择固件、读取中、BLE 设备、协议、升级、设备、扫描与连接、读取版本、设备预检、升级选项、Flash 模式、双区（后台拷贝）、单区（原地升级）、协议路由、自动、基础服务、快速服务、传输模式、普通分段传输、快速流传输、写入地址、完成后立即复位运行、升级后直接确认（失败不回滚）、禁止降级、校验通过、应用名、目标 SoC、MCUboot 版本、格式版本、加载地址、运行地址、校验和、签名、加密、备注、升级进度、开始升级、取消、准备、传输、激活、重启、校验、擦除、扇区、完成、升级流程完成、已取消、升级任务中断、升级记录、清空、实际版本与服务信息、升级阶段及字节进度、时间与实际升级结果/操作错误（不含调试堆栈）、镜像大小、目标板、固件版本、SHA-256；实际包格式、文件名、元数据、协议模式和已发现的会话；固件读取失败、固件过大、固件包格式错误、存在多个可用镜像、镜像无效、校验失败、协议错误。显式 Mock 专用：模拟升级、模拟完成、模拟已取消、取消、实际传输字节计数。支持对应英文。

- 自动化（工具箱和设备快捷入口）：当前库、文件、刷新文件、脚本文件、原草稿、PING/PONG、Parameters、Binary、绑定当前设备、解绑、AT、AT 命令、发送一次、AT+GMR、*IDN?、PING/PONG、自动化、设备、TX、RX、定时发送、保存定时任务、命令与序列、自动回复、回复、Lua、命令库、规则、搜索、分组、名称、格式、编码、行尾、校验、发送内容、预览、间隔 (ms)、次数（0 不限）、立即发送、按行生成序列、新建、保存命令、序列、等待 / 超时 (ms)、次数、匹配、模式 / 标签、添加命令、等待、等待接收、标签、循环、更新步骤、上移、下移、删除、清空、保存序列、模式、测试文本、延时 (ms)、冷却 (ms)、上限（0 不限）、测试、保存规则、运行、暂停、继续、停止、发送、脚本版本、脚本名称、参数、命令、无、保存版本、导入、导出、复制、替换、冲突、取消、读取、写入、检查、预览输入、联动设备、可主动连接、MQTT 发布主题、MQTT 订阅主题。工作台设备概览仅展示各设备的自动化运行状态与计数；选中设备的详细状态放在状态栏。仅状态栏：请先保存草稿、运行中、已暂停、停止中、已停止、已完成、步骤、失败、参数无效、无法启动、未命中、已保存、导入失败、导出失败、已导出、命令库读取失败、命令库保存失败、请填写名称和脚本、会话不可用、检查通过、超时、脚本执行失败、Lua 组件版本不匹配。含对应英文、实际参数枚举、用户命名与脚本输出、真实会话和路由、命中位置、字节预览、步骤序号、计数及用时；不展示调试对象。


- TCP / RFC 2217 启动监听失败：底部状态栏保留具体原因，右下角应用内 Toast 显示「TCP 监听失败」或「RFC 2217 监听失败」及同一原因（含对应英文）。仅允许监听地址无效、端口必须为 0–65535、地址和端口已被占用、本机没有此地址、系统拒绝监听、达到监听器上限、串口参数无效、串口被 Janus 另一连接或桥接使用、串口不可用、串口扫描失败或无法启动监听器。不显示系统原始错误、堆栈或路径。通知五秒后关闭，不改变输入焦点；不是系统通知。


## 协议页产测预检与工程模式

- 导入产测配置 / Load factory configuration；自动探测 / Auto detect；MCU、App；通道 / channel、channels；对寄存器 / register pair、register pairs；超出 FG 返回上限 / Exceeds FG response limit。
- 寄存器配置缺失、重复或无效 / Missing, duplicate or invalid register configuration；无法启动产测 / Cannot start factory test；确认在无回显连接上启动 GH3220 MCU 产测？ / Start GH3220 MCU test on an echo-free connection?；设备恢复未确认 / Device recovery unconfirmed；请先取消产测并等待清理完成 / Cancel the factory test and wait for cleanup before closing。
- 复用下方已有测项、操作和判定用语。项目名、项目版本、设备名、通道数据和单位按实际输入显示。
- 运行 MCU / Run MCU；App 单项 / App measurement；确认在已排空且无回显的 GH3036 上写入本项寄存器表并采集 TEST1？ / Write this register table and capture TEST1 on a drained, echo-free GH3036 connection?

### 阈值编辑

- 编辑阈值 / Edit thresholds；阈值草稿 / Threshold draft；规则 / Rule；选择规则 / Choose rule；全局兜底 / Global fallback；追加通道规则 / Append channel rule；替换 / Replace；移除 / Remove；通道 / Channels；通道，逗号分隔 / Channels, comma separated；运算符 / Operator；选择运算符 / Choose operator；数值 / Value；下限 / Lower；上限 / Upper；区间（含端点） / Range (inclusive)；有有效值 / Present；另存 YAML / Save As YAML；正在另存… / Saving…；取消 / Cancel。允许实际通道编号、范围、单位、阈值和比较符号。
- 单次编辑全局阈值或一条通道规则。按原顺序首个匹配优先。当前计划不变，另存可能丢失注释，需重新导入并保留配套寄存器文件。 / Edit the global fallback or a single ordered channel rule. Earlier matching rules take precedence. The loaded plan stays unchanged. Save As normalizes YAML and may omit comments. Reimport to apply; keep required register files beside the new YAML.
- 移除后使用余下规则或全局阈值，重叠或缺失覆盖时禁止保存。 / Removal uses remaining rules or global fallback; overlap or uncovered channels reject the draft.
- 请选择操作符并输入有效有限数值，下限不得大于上限；新规则通道编号须唯一且在范围内。 / Select an operator and enter finite values with lower <= upper; new rules require unique, in-range channel indices.
- 无法验证草稿：请检查通道重叠、选择器及兜底阈值覆盖。 / Cannot validate the draft: check channel overlap, valid selectors and fallback coverage.
- 无法另存 YAML 草稿，请选择新的本地 .yaml 或 .yml 文件。 / Cannot save the YAML draft. Choose a new local .yaml or .yml file.
- 已另存新配置。当前配置保持不变，请重新导入新 YAML 后使用。 / Saved a new configuration. The loaded plan is unchanged; reimport the new YAML to use it.

### 工具箱工程产测历史

- 工程产测历史 / Engineering factory history；产测历史 / Factory history；工程归档 / Engineering archive；打开工程归档 / Open engineering archive；归档（仿真） / Archive (simulator)；归档（未核实） / Archive (unverified)；仿真 / Simulator；未核实 / Unverified。
- GH3220 MCU、GH3036 MCU、GH3036 App、GH3036 试采 / GH3036 trial capture；环境确认超时 / Environment confirmation timed out。
- 仅本次应用运行，保留最近 32 轮工程记录，不代表产品放行。导出包含原始 UID，请妥善保管。 / Current application process only; latest 32 engineering records. Not a release verdict. Exports include raw UID.
- 仅选择本机私有目录。记录含原始 UID。 / Choose a private local folder. Records include raw UID.
- 没有已结束的产测记录 / No completed factory records；已取消 / Cancelled；异常结束 / Ended with fault；已结束 / Finished；恢复 / Recovery；未进入 / Not entered；需要恢复 / Recovery required；恢复未确认 / Unconfirmed；已确认 / Confirmed；测项 / Items；清理 / Cleanup。允许实际运行编号、芯片与来源、时间、目录、完成项数和总数，以及本地化的故障与清理结果。
- 导出 JSON / Export JSON；导出 CSV / Export CSV；导出每日 CSV / Export daily CSV；同步每日 CSV / Sync daily CSV；每日 CSV 已同步 / Daily CSV synchronized；无法导出产测记录 / Could not export factory record；无法处理工程归档 / Could not process engineering archive。

## GH3220 离线产测

- GH3220 离线产测 / GH3220 Offline Factory Test；合成演练 / Synthetic Rehearsal；导入计划 / Plan JSON；导入夹具 / Fixture JSON；内置合成夹具 / Built-in Synthetic Fixture；运行 / Run；取消 / Cancel；确认环境切换 / Confirm Environment Change。
- 准备 / Prepare；芯片初始化 / Chip Init；芯片标识 / Chip UID；底噪 / Base Noise；PPG Noise；LPCTR；LPLCTR；环境切换 / Environment Change；结束 / Cleanup。
- PASS、FAIL、ERROR、CANCEL；完成 / Done；运行中 / Running；等待环境确认 / Awaiting environment confirmation；超时 / Timeout；缺少读数 / Missing Reading；通道数不匹配 / Channel Count Mismatch；夹具断线 / Fixture Disconnected。
- 请选择 JSON 文件 / Choose a JSON file；无效的产测输入 / Invalid factory input；文件超过 128 KiB / File exceeds 128 KiB；无法读取文件 / Unable to read file；计划与夹具不匹配 / Plan and fixture do not match。
- 动态数据仅限输入的文件名、步骤判定及合成通道数值（`通道序号: 原始值`）。



- Windows MCP 托盘：关闭 Janus？ / Close Janus?；收起到系统托盘后，本机 MCP 仍保持运行。 / Keep Janus in the system tray to leave local MCP running.；取消 / Cancel、退出 Janus / Exit Janus、打开 Janus / Open Janus、收起到系统托盘 / Keep in system tray、Janus 本机 MCP / Janus Local MCP。注册失败：系统托盘不可用 / System tray unavailable；Janus 窗口仍打开，本机 MCP 未停止。 / Janus is still open; local MCP has not been stopped.

- MCP 设置：允许 AI 客户端访问 / Allow AI client access、使用说明 / User guide、访问状态 / Access status、已开启 / Enabled、正在启动 / Starting、已信任客户端 / Trusted clients（含计数）、交给 AI 配置 / Configure with AI、复制指令 / Copy instructions、客户端配置 / Client configuration、复制地址 / Copy endpoint、访问等级 / Access level、仅信任 / Trusted only、只读 / Read only、联调 / Device debugging、高级 / Advanced、自定义 / Custom。

## 本地 MCP 开发预览（Windows，默认关闭）

- 本地 MCP（开发预览） / Local MCP (Development Preview)；波形 / Waveform；开始配对 / Start Pairing；配对中 / Pairing；不共享统计 / No Statistics；冻结视口统计 / Frozen Viewport Statistics。
- 本地 MCP 串口关闭：断开串口 / UART Disconnect；已连接串口 / Connected UART；断开所选串口设备？ / Disconnect the selected UART device?。
- 本地 MCP 离线产测：共享范围 / Sharing Scope；离线产测演练 / Offline Factory Rehearsal；离线产测演练 · 允许取消本次演练 / Offline Factory Rehearsal · Allow Cancelling This Rehearsal；允许运行合成演练 / Approve Synthetic Rehearsal；确认环境切换 / Confirm Environment Change；未打开 / Not Open；就绪 / Ready；运行中 / Running；等待环境确认 / Awaiting Environment Confirmation；通过 / Pass；不通过 / Fail；错误 / Error；已取消 / Cancelled；已完成/总数。
- 本地 MCP 不可用 / Local MCP unavailable；显示邀请码 / Show Invitation；隐藏邀请码 / Hide Invitation；Janus MCP 配对请求 / Janus MCP pairing request；确认配对 / Confirm Pairing；取消配对 / Cancel Pairing。
- 已连接 / Connected；拒绝 / Deny；允许暂停波形 / Approve Waveform Pause；撤销授权 / Revoke Access。
- 仅本机故意揭示时绘制邀请码，不做可选文本、可访问性值、通知或工具提示；动态明文为已选择波形名称，不发往配对进程。


### 本地 MCP：串口录制预览

- 串口本地录制 / Local UART Recording；已打开的串口波形 / Open UART Waveform
- 关闭所选波形会撤销录制授权 / Closing the selected waveform revokes recording access
- 未录制 / Not Recording；正在开始录制 / Starting Recording；录制中 / Recording；正在结束录制 / Finishing Recording；录制已结束 / Recording Finished；录制失败 / Recording Failed
- 原始收发数据保存在本地，最多 5 分钟或 32 MiB / Raw RX and TX are stored locally, up to 5 minutes or 32 MiB
- 批准开始录制 / Approve Recording Start；批准停止录制 / Approve Recording Stop

### 本地 MCP：串口等待演练预览

- 串口等待演练 / UART Wait-Only Rehearsal；已打开的串口波形 / Open UART Waveform。
- 固定等待两次，每次 10 秒；不收发数据，不运行脚本 / Two fixed 10-second waits; no data exchange or scripts。
- 批准开始演练 / Approve Rehearsal Start；批准停止演练 / Approve Rehearsal Stop；拒绝 / Deny。
- 未开始 / Not Started；运行中 / Running；已暂停 / Paused；正在停止 / Stopping；已完成 / Completed；已停止 / Stopped；错误 / Error。

### 本地 MCP：GH-RPC 查询预览

- GH-RPC LinkStatus 查询 / GH-RPC LinkStatus Query
- 已打开的 GH-RPC 串口波形 / Open GH-RPC UART Waveform
- 只读查询；仅报告是否已入队 / Read-only query; reports queue admission only
- 批准发送 LinkStatus 查询 / Approve LinkStatus Query


### Local MCP preview: same-app-session UART open

- 打开串口 / Open UART
- 本次运行已用的串口配置 / Prior UART Configuration (This Run)
- Selected local configuration: port, baud and data bits/parity/stop bits; no transport identifiers, paths or data.
- 打开串口可能改变设备状态。是否打开所选串口？ / Opening a UART may change device state. Open the selected UART?
- 正在打开串口 / Opening UART
- 串口已打开 / UART Opened
- 串口打开失败 / UART Open Failed
- 已取消 / Cancelled
- 超时 / Timed Out

## Janus 独立帮助窗口

- 主窗口顶栏：打开帮助 / Open help（图标提示和无障碍标签）。

- 关于与更新：帮助 / Help、打开帮助 / Open help。
- 自动化入口：Lua API 文档 / Lua API reference（无 Worker 时仍可打开说明）。
- 帮助窗口：Janus 帮助 / Janus Help、搜索帮助 / Search help、返回 / Back、前进 / Forward、复制代码 / Copy code、导航 / Navigation、目录 / On this page（仅帮助窗口的页内目录）。
- 模块、页面标题、锚点和正文仅载入 `docs/help/index.json` 注册的双语帮助内容；文档正文属于用户明确要求打开的帮助资料，不转入工作区或状态栏。


### 绘图工作区

- 绘图紧凑分析表使用「读 / Read」「曲线 / Trace」「Y」「X」「最大 / Max」「最小 / Min」「均值 / Avg」「Diff」，独立分组简写为「独立 / Own」。鼠标悬停或无障碍名称可列出对应按钮动作或实际曲线名。

- 「分析 / Analysis」「全开分析 / Analyze all」「全关分析 / Close all」「读数轴 / Reading axis」「Y 轴组 / Y axis group」「独立轴 / Own axis」「Y1」至「Y5」。
- 「导入设置 / CSV settings」「频率 / Sample rate」「数值 X / Numeric X」「高度 / Height」「区间放大 / Box zoom」「撤销缩放 / Undo zoom」「全范围 / Full range」「缩略轴 / Overview」。
- X 列及跳行错误属于动作所需的结构化反馈；无效值不清空既有绘图，不把 CSV 内容单独复制到调试文字。
- 窄工具栏短标签：「加图」「数据源」「导入 / Import」「框选」；用途与完整名称一致。

- MCP 客户端主动连接：主动发现与连接 / Direct discovery and connections、发现串口 / Discover serial ports、打开串口 / Open serial ports、扫描 BLE / Scan BLE、连接 BLE / Connect BLE、连接 TCP / Connect TCP、连接 MQTT / Connect MQTT、连接公网 / Connect to public networks、读取主动连接 / Read direct connections、向主动连接发送 / Send on direct connections、控制主动连接的串口线路 / Control direct serial lines、授权当前 MQTT 凭据 / Grant current MQTT credentials、撤销 MQTT 凭据 / Revoke MQTT credentials。

- MCP 协议能力：绑定与读取协议 / Bind and read protocols、发送只读协议查询 / Send read-only protocol queries、运行设备自动化 / Run device automation、访问已连接的 RTT / Access connected RTT sessions。
- MCP 信任与续期：续期此 MCP 客户端的信任？ / Renew trust for this MCP client?；信任有效期为 15 天，客户端只能使用已启用的能力。 / Trust is valid for 15 days. The client can use only the enabled capabilities.；撤销此客户端令牌 / Revoke this client token；无法读取或保存 MCP 授权 / Could not read or save MCP authorization。

### 首次启动隐私确认 / First-launch privacy notice

| 用途 | 中文 | English |
| --- | --- | --- |
| 标题 | 隐私说明（全文标题见政策） | Privacy policy (full heading in policy) |
| 语言切换 | English | 简体中文 |
| 正文 | [中文隐私政策](../store/privacy.md) | [English privacy policy](../store/privacy.en.md) |
| 确认 | 同意并继续 | Agree and continue |
| 拒绝 | 不同意并退出 | Decline and exit |
| 保存失败 | 无法保存同意记录。请检查配置目录的写入权限后重试。 | Could not save your choice. Check that the configuration folder is writable, then try again. |

- Windows About update: 下载更新 / Download update; 重启更新 / Restart to update; 正在下载 / Downloading (actual percentage); 更新已验证 / Update verified; 正在准备更新 / Preparing update; 更新处理失败 / Could not prepare update; 重启前请断开设备、停止任务和 MCP，并保存草稿。 / Disconnect devices, stop tasks and MCP, and save drafts before restarting. The helper reports native installation failure or system restart requirement without exposing raw internal errors.

- Update package variants: ZIP / EXE / MSI; 取消更新 / Discard update.

- 下载线路 / Download route; 直连 GitHub / Direct GitHub; 请输入 HTTPS 下载前缀或留空。 / Enter an HTTPS download prefix or leave it empty.; www.gh-proxy.org 使用官方 gh-proxy.org 下载端点。 / www.gh-proxy.org uses the official gh-proxy.org download endpoint.

- 自动下载 / Automatically download; 自动选择 / Automatic; 取消下载 / Cancel download; 正在取消 / Cancelling; 更新已就绪 / Update ready (accessible settings label).

- 复制路径 / Copy path.

- 导出产测记录 / Export factory record，导出产测 CSV / Export factory CSV，导出失败，请选择新的 CSV 文件 / Export failed. Choose a new CSV file，导出失败，请选择新的 JSON 文件 / Export failed. Choose a new JSON file。
- 确认启动 GH3036 MCU 产测并写入所选寄存器表？ / Start GH3036 MCU test and write the selected register tables?；状态 / Status，已停止 / Stopped，设备拒绝 / Device rejected，未完成 / Not ready，切换工作模式 / Switch work mode，取消 / Cancel，切换 / Switch，请求超时，请重新连接 / Request timed out. Reconnect the device，请检查参数范围或功能选择 / Check the value range and function selection。

- 仪表盘 / Dashboard。编辑 / Edit，完成 / Done，暂停 / Pause，继续 / Resume，撤销 / Undo，最新值 / Latest，趋势 / Trend，表格 / Table，位图 / Bits，宽度 / Width，复制 / Duplicate，删除 / Delete。字段名来自绑定协议，+ 添加，‹ › 翻页，← → 排序，— 表示缺测。
- 导入模板 / Import template，导出模板 / Export template，模板读写失败或字段不匹配 / Template file error or incompatible fields。
- 布局保存失败或已被其他标签修改 / Layout could not be saved or was edited in another tab；等待匹配已保存布局的字段 / Waiting for saved layout fields。
- 统计 / Statistics；观测范围 / Observed range；热力图 / Heatmap；最近 / Last；最多 / Last；有效 / Valid；最小值 / Min；最大值 / Max；均值 / Mean；标准差 / Std dev；观测值恒定 / Constant observed value；当前缺测 / Current sample missing。允许实际观测窗口、有效样本数、通道及范围。
- 参考对比 / Reference comparison；设备字段 / Device field；参考字段 / Reference field；设备单位 / Device unit；参考单位 / Reference unit；主机单调时间 / Monotonic host time；最大配对间隔 / Maximum pairing interval；有效期 / Maximum age；绑定 / Bind；取消绑定 / Unbind；清空 / Clear；设备值 / Device value；参考值 / Reference value；差值 / Difference；未匹配 / Unmatched；配对参数无效 / Invalid pairing settings；来源失效 / Source unavailable。允许实际设备标识、字段、单位、读数、时间及毫秒间隔。
- 只读产测组件可显示产测步骤 / Factory steps；事件 / Events；结果矩阵 / Result matrix；阈值 / Threshold；已断开 / Disconnected；设备拒绝 / Device rejected；通信异常 / Communication error；响应无效 / Invalid response；等待超时 / Timeout；结果未发布 / Result unavailable；初始化失败 / Initialization failed；标识为空 / Empty UID。复用产测状态和项目名称，显示实际进度、用时、通道值、阈值与判定。

### 独立仪表盘

- 数值卡属性可使用无效值过滤 / Invalid values、本行过滤 / Row filter、开启 / On、关闭 / Off。规则输入和确认按钮的悬浮提示可使用「用 ; 分隔无效值或区间。方括号包含端点，圆括号不含。」「Separate invalid values or ranges with ;. Brackets include endpoints, parentheses exclude them.」、格式 `0;[-10,-1);(100,200]`、「确认即启用，清空后确认即关闭。」「Apply to enable. Clear and apply to disable.」。
- 过滤后的读数可显示保持 / Held、暂无有效值 / No valid value、已过滤 / Filtered，以及实际记录序号（`#` 加序号）和相对时间（`ms`）。

- 关闭确认使用「仪表盘有未保存的更改 / Unsaved dashboard changes」「取消 / Cancel」「保存 / Save」「放弃更改 / Discard changes」。板名旁可用序号区分同名板，星号标记未保存的更改。

- 主导航、首页、固定标签和搜索使用「仪表盘 / Dashboard」。设备和协议入口使用「打开仪表盘 / Open dashboard」「添加到仪表盘 / Add to dashboard」。
- 顶栏使用实际板名、新建 / New、保存 / Save、另存为 / Save as、重做 / Redo、全屏 / Full screen、退出全屏 / Exit full screen，其他动作复用已有仪表盘文案。
- 模板 / Templates，内置 / Built-in，我的模板 / My templates，GH3036/GH3220 健康数据模板 / Health dashboard；模板卡片使用心率 / Heart rate、血氧 / SpO₂、R、HRV、RRI0–3、佩戴状态（ADT 或绿光 SADT） / Wear (ADT or SADT-G)、状态码 / State code、重力姿态 / Gravity pose、原始波形 / Raw waveform。仅显示真实协议映射、数值及单位。
- 组件外观可使用背景色 / Background color、不透明度 / Opacity、跟随主题 / Theme、恢复默认 / Reset、应用 / Apply；仪表样式 / Gauge style、目标值 / Target、目标起点 / Goal baseline、读数标签 / Reading label、最小/最大值、低/高告警、分段、区间边界、推荐色带、自定义配色、HEX 高级输入及对应实际仪表样式名。姿态模型 / Pose model、立方体 / Cube、内置腕表 / Built-in watch、自定义 OBJ / Custom OBJ、选择文件及必要的本地 OBJ 格式和容量错误。
- 编辑时可使用数据源 / Sources、属性 / Properties、分区 / Section、筛选 / Filter、标题 / Title、高度 / Height、位置 / Position、宽度 / Width、绑定 / Bind、曲线 / Trace、添加曲线 / Add trace、数据表 / Data Grid、添加列 / Add column、XY 散点 / XY scatter、添加 Y 字段 / Add Y field、需要两个数值字段 / Two numeric fields required、频谱 / Spectrum、采样率 Hz / Sample rate Hz、样本数 / Samples、窗函数 / Window、Hann、矩形窗 / Rectangular、幅值 / Amplitude、功率谱密度 / PSD、频谱快照 / Spectrum snapshot、频谱计算中 / Computing spectrum、更新中 / Updating、请设置有效采样率/窗口 / Set sample rate/window、等待足够样本 / Waiting for samples、窗口内有缺测 / Missing in window、窗口内有断点 / Gap in window、频谱超出数值范围 / Spectrum overflow、频点 / Bin、峰值 / Peak、数值²/Hz / value²/Hz、多行数字 / Numeric rows、指南针 / Compass、3D 姿态 / 3D orientation、六轴运动 / 6-axis motion、校准六轴；相对航向会漂移 / Calibrated axes; relative yaw drifts、三轴角度或加速度 / Three angle or acceleration axes、单位例：512LSB/G / Unit example: 512LSB/G、角度单位须为度 / Use degree angle unit、北为 0° · 顺时针 / 0° north · clockwise、R/P/Y 须使用度 / Use degree R/P/Y、右手角 · Rz·Ry·Rx / Right-hand · Rz·Ry·Rx、六轴原值 · 未融合 / Six raw axes · no fusion、重力校正 · 航向相对 / Gravity corrected · relative yaw、角速度积分 · 航向相对 / Gyro integration · relative yaw、相对航向可能漂移 / Relative yaw may drift、重力倾角 · 航向未知 / Gravity tilt · yaw unknown、加速度偏离重力 / Acceleration outside gravity、需统一角度或加速度单位 / Use all angles or acceleration、N/E/S/W/NE/SE/SW/NW、ACC/GYRO、添加字段 / Add field、标签 / Label、Roll、Pitch、Yaw、AX、AY、AZ、GX、GY、GZ、独立 / Own、共享 / Shared、透明图例 / Transparent legend、在绘图中打开 / Open in Plot，以及布局数字、已选来源与实际协议字段。无绑定不展示示例值。
- 文件与编辑操作可使用导入 / Import、导出 / Export、恢复 / Resume、添加 / Add、复制 / Duplicate、删除 / Delete。允许板名旁的未保存标记 `*`，以及添加、移除、确认、展开、折叠、调整大小和打开绘图的操作图标。
- 数据源与组件可使用全部 / All、字段 / Field、组件 / Widget、状态灯 / Indicator、位 / Bit、反相 / Invert、单位 / Unit、差值 / Difference。允许 X、Y、分区和来源序号、共享轴组号、已选连接的显示名、协议名、接收通道、组名、字段名、单位、用户标题及实际读数。统计、观测范围、热力图、参考对比与工程只读任务沿用上文对应文案及可见范围。
- 图表操作和绘图标签可使用仪表盘快照 / Dashboard snapshot、框选 / Box zoom、重置 / Reset、历史范围已失效 / History expired。图例、刻度、十字线和选区可显示实际曲线名、时间、数值及科学计数法。缺测使用 `—`。
- 合轴复核用共享 Y 轴 / Share Y axis，列出要合并的字段及其原始单位。来源有效期 / Maximum age 用毫秒。模板导出复核复用板名、分区、来源、组件、字段、单位、筛选和导出操作。
- 原始读数可用完整数值 / Full value、点击复制 / Click to copy。表格列用序号 / Seq、时间 ms / Time ms、数值 / Value。统计与状态可用当前 / Current、差值 / Delta、有效 / Valid、最近 / Last、当前缺测 / Current missing、非有限值 / Non-finite、开启 / On、关闭 / Off、未知 / Unknown、反相 / Inverted。热力图按通道 × 记录 / Channel × record 显示，缺测 / Missing 单独标识。
- 来源反馈可使用来源失效 / Source unavailable、来源已过期 / Source stale、丢帧 / Frames lost、解析错误 / Decode error、已断开 / Disconnected，以及对应的实际数量。
- 布局读写反馈可使用布局无效 / Invalid layout、保存冲突 / Save conflict、布局保存失败或已被其他标签修改 / Layout could not be saved or was edited in another tab。

### GH3220 本地统计与录制偏好

- 通信统计 / Statistics、统计值 / Counters、本机会话 / Host session、清除统计 / Clear statistics、清零 / Reset。本标签显示的 RX/TX 字节数。 / RX/TX bytes displayed in this tab. 仅清零本标签显示的 RX/TX 字节数。 / Reset the displayed RX/TX byte counts in this tab only.
- 读取偏好 / Read preferences、自动录制 CSV / Auto-record CSV、开启 / Enable、关闭 / Disable、切换 / Toggle、已开启 / Enabled、已关闭 / Disabled、保存失败 / Save failed、无法读取偏好设置 / Cannot read preferences。目录显示已应用的录制路径。
- 新绑定 GH3220 时自动录制 CSV。 / Record CSV automatically on new GH3220 bindings. 仅影响后续 GH3220 绑定，不改变当前录制。 / Applies to future GH3220 bindings only. Current recording is unchanged.
