# Janus 仪表盘、解析器与性能扩展路线图（Serial Studio 对照）

日期：2026-12-30。用户在真实三源仪表盘验证后要求参考 Serial Studio 的免费与高级可视化、内置协议模板、Lua/JS 数据解析和性能方法，按 Janus 实际架构形成项目计划。视觉增强先看 [dashboard-visual-polish.md](dashboard-visual-polish.md)，原 [独立仪表盘计划](dashboard-workspace-plan.md) 的软件功能和长测验收仍生效。本路线图列的是拟实现能力，不是已发布功能；不直接使用任何第三方 GPL/商业源码或资源。

## 1. 当前 Janus 资产与边界

- 现有 L1 `crates/janus-protocols`：`SessionRegistry::DESCRIPTORS` 的 11 个明确协议描述符（Plain Text、JSON Lines、RPC、GH µProtocol、GH RPC、分隔符、正则、Wave Text、JustFloat、Wave Regex、Wave Binary）。`LineRule` 支持已有前缀处理、字段映射与结构化输入；无需另起一套协议。
- L2 `janus-services` 已按会话/Binding revision 的协议生命周期转发结构化事件、数据录制、dashboard Feed。现有 UART/BLE/TCP/UDP/MQTT/RTT 等 transport 不因增加协议模板而新增驱动。
- 在线仪表盘仍在开发：V2 本地布局（24-track、源槽、分区、图卡）及已实测最新值、趋势、表格、统计、观测范围、位域/指示灯、热力概要；Plot 复用多 Y 轴和分析工具。17 卡/3 实时外部 TCP 源实际 GUI 基础验证通过，30min 性能 p95 未达既定 50ms。
- Lua Worker 已是独立进程，依赖 mlua（现锁 0.11.6），现有自动化沙箱使用受限 Lua 标准库、16MiB 内存上限和计算 watchdog，且有经授权的设备操作接口。**自动化与被动帧解析的权限必须分开**；绝不能让从设备或模板提供的解析脚本继承 Lua/MCP 设备写权限。
- Janus 仓库 Apache-2.0；Serial Studio 公布 GPLv3 与商业授权模块。仅借鉴公开文档的通用设计和思路，独立实现，先检查新依赖 SPDX、跨平台支持、CI 体积和第三方声明自动生成。

## 2. 可视化功能对照及优先级

| Serial Studio 能力 | Janus 当前状态 | 计划 | 优先级/技术依赖 |
|---|---|---|---|
| 普通线图、多通道图 | 已有 Plot；独立仪表盘复用 | 紧凑工具栏、四线默认独立Y轴、共用分组、图例格式、时间/样本轴、逐图放大 | P0；现有 GPUI Plot |
| 数字表、数据网格 | Latest 和单字段明细已有 | 多字段同组 Data Grid，表头、单位、时间/样本列、等宽数值、跨源字段归属、复制/CSV | P0/P1；GPUI Kit Table |
| Gauge / Bar / Meter | 观测范围卡条形基础 | 统一数字/刻度条/弧形指针，用户固定范围/自动观测范围可选，显示越界与缺测；组合横/竖条面板 | P0/P1；GPUI canvas，复用统计 |
| LED 面板、位域 | 已有单字段位图/单灯 | 配置多灯组、bit/invert、8/16/32 格位编号、0/1/未知，标签和颜色同步 | P0/P1；纯 GPUI，不依赖设备控制 |
| 终端 | 已有 VT100、每连接收发区 | 仪表盘新增只读终端/最近日志卡，限量文字环形缓冲、按源选择、无发送按钮；跳转现有终端 | P1；复用日志/VT100 显示，不复制状态机 |
| 加速度计/陀螺仪/指南针 | GH ACC 3轴已有波形；无专用仪表 | XYZ 数值+向量/幅值；若数据语义匹配才支持角速度/角度，指南针明确北向/度/角度范围 | P1；GPUI canvas；显式单位和轴映射 |
| FFT 频谱 | 未发现现成 FFT 工作区 | 频率谱卡、Hz、窗口长度/采样率、幅值或 PSD 模式、正确归一化、悬停峰值；支持多个显式配置通道 | P1；评估 rustfft/realfft 的许可证、CPU、内存；FFT 持久计划复用 |
| XY/散点 | 现有 Plot 支持数值 X 指定；在线双字段同期映射未完成 | 原样本键/时间戳对齐的 XY 散点，显式 X/Y 来源；跨源配对须有明确时钟/skew，不默认按最近点插值 | P1；共享 Plot |
| 真实热力图 | 当前仅色块概要 | 通道×时间矩阵/物理网格、色阶、颜色映射、hover 原值/缺测 | P0/P1；批绘、固定采样窗口 |
| 频谱瀑布 | 未实现 | 有了 FFT 再加环形谱帧缓存，频率/时间/颜色轴；独立降采样呈现 | P2；FFTs 复用、GPU/Canvas 批绘 |
| GPS 地图 | 未实现专用地图；可经协议字段提供经纬度 | 先经纬度数值/航迹离线 XY 地图，后评估可选本地瓦片/离线地图数据；联网地图默认关闭、明确服务/数据许可。无后台上传轨迹 | P2；不预设 WebView/地图云 SDK |
| 3D 轨迹 | 无 3D | 先离线/实时三轴轨迹散点、简单旋转缩放；GPU 渲染、限定点数、掉帧不影响采集；不做复杂场景编辑器 | P2；评估 GPUI 当前渲染能力或最轻量兼容渲染，无强制新运行时 |
| 图像视图 | 没有独立动态图像流 | 明确字节流的 JPEG/PNG 封包、按单帧解析和丢坏帧策略、宽高/字节/像素数严格限制、后台解码；先静态帧，不接通用摄像设备 | P2；现 lock 中 image 0.25.10，仅候选，验证直接依赖和安全更新 |
| Canvas 自定义组件 | 无脚本绘制 | 后续以只读数据快照+受限绘制命令模型设计，先提供原生小模板（数字、条形、仪表、状态灯、雷达/热力示例等），不执行任意网页/本机指令；有明确可靠资源限制后才开放用户脚本 | P3；复用安全 Lua Worker 思路，独立绘图权限/命令预算。不复制商用 18 模板 |
| 工作区、布局预设、单卡放大 | V2 布局/分区/侧栏基本能力已有 | 紧凑/主图侧栏/双列/单列预设，拖拉尺寸，卡片放大还原、定位；本地保存/导入/导出默认不恢复连接权限 | P0/P1；现有 Layout 与 GPUI Kit |

**推荐路径：** 不把所有专用图一次堆到页面。P0 把现有卡片与三源实测做到仪器级体验；P1 优先补 Data Grid / LED / 条形 / ACC / FFT / XY / 终端（覆盖大多数嵌入式调试场景）。P2/P3 按实际用户场景逐步实现。GPS、图像、3D、自定义画布不是当前 17 卡验收的强制阻塞项。

## 3. 解析和转换：内置模板在前，脚本在后

### 3.1 分层与接口

```text
 transport / SessionKey+RX route
       → streaming framing（长度/分隔/同步/转义；有界缓冲）
       → native decoder / explicitly enabled Lua parser
       → typed record（stable field key, numeric/int/text/bytes + unit + timestamp/gap）
       → optional pure transform（schema version / output fields）
       → AppService protocol events → bounded Feed → dashboards / Plot
                                  └→ independent raw/parsed CSV recording
```

- 加到原 L1 registry 的每类 decoder 使用稳定 id、version、明确输入语义、可用类型、最大帧、CRC/校验、错误计数和重同步。源码不读串口/网络，也不跨越 L2。
- Framing 与 payload encoding 分层：COBS、SLIP 是编码/封包，不等于 MessagePack 数据格式；NMEA、UBX、MAVLink 有自己的帧校验。配置界面给可搜索模板、在线试解（hex/text）、字段预览、错误位置和示例，不强制先学习代码；保存模板不意味着自动启用。
- Preserve existing structured data types: missing != 0，非有限不进入数值图，整数/标志位精确，不把文本自动猜成时间戳。原始 RX/TX 保留；结构化输出新增字段时保持原协议/模板兼容。RPC/GH/Modbus 现有事务/安全检查绝不被自定义解析器接管。

### 3.2 模板明细

| 模板 / 格式 | 怎么接入当前项目 | 优先级及依赖 |
|---|---|---|
| 文本/CSV/分隔/JSON/正则/JustFloat/二进制映射 | 当前 L1 已覆盖，完善模板化配置、空字段/前缀已有规则，默认不用正则；JSON 现有 pointer→field 支持扩展多字段映射并保持旧配置 | P0，零新增 runtime |
| COBS + SLIP | 通用 framer：增量包边界、escaped bytes、空包策略、最大长度/溢出重同步；输出解包 bytes，才选后续 payload decoder | P1，lock 中 cobs 0.5.1 可能可用，直接依赖、许可证与 RFC 边界需确认；SLIP 可依据 RFC 1055 独立实现 |
| MessagePack | payload decoder，明确帧边界后 map/array→字段；字符串/整数/float/null/binary 类型保留；深度/项数/字节预算、有界 map key/数组路径 | P1，评估 lock 中 rmp-serde 1.3.1（只证明已入锁，不代表当前直接依赖）、配合 serde；测试 canonical vectors |
| NMEA 0183 | 通用 GNSS ASCII 句子解析，先常见只读 RMC/GGA/GSA/GSV；校验和、有效 fix、坐标转换、经纬/海拔/速度单位、UTC 与时间缺失区分 | P1/P2，查官方/可信公开规范及授权，评估 nmea 生态或独立小型 decoder |
| UBX | UBX 同步、长度、校验（按 u-blox 公布协议）；初期只读 NAV-PVT 等明确版本消息，未知消息保留原 bytes；支持在同一源明确混合 ASCII 和二进制的配置，不能误判 | P2，评估 ublox crate 和官方公开资料；不得发送设备配置命令 |
| MAVLink | 只做被动通用遥测数据解码（合法帧长度、v1/v2、dialect/CRC_EXTRA/签名字段的准确状态），不实现对飞行器发送控制、攻击/瞄准或自动驾驶能力 | P2，评估 mavlink crate 和官方协议规范；未知 dialect/消息不猜字段，原始数据可见 |
| TLV/自定义长度校验包 | 在现有 Wave Binary/simple_schema 之上，新增类型、长度、端序、同步和校验的声明式表单；CRC 参数/测试向量必须明确，不能自动暴力猜值 | P1/P2，复用 L1；有界长度字段与嵌套预算 |
| Lua parse(frame) | 被动 parser 专用协议模式，固定输入字节、只读上下文、返回有限的 typed field record；脚本与会话 binding/revision 独立，明确授权启用/撤销，导入不执行 | P1/P2，复用 mlua 及独立 Worker 的进程/IPC、安全标准库经验；新 parser role 无 connect/read/write/send/fs/network/OS API |
| JS parse(frame) | 只有确有 JS 用户模板兼容需求时接入，在同一纯 parser 契约下可选；不将浏览器/WebView 当作脚本引擎 | P3，先评估 QuickJS/rquickjs 或 Boa 的许可、内存、watchdog、构建体积；默认不引入双引擎 |

Lua 安全验收：用户保存并确认启用；脚本哈希和权限范围变化重新确认；执行超时或 panic 只影响该数据源，保留诊断/gap，其他源和录制继续；每 binding 独立环境；禁止 OS、文件、网络、设备/MCP 调用或读取用户凭据；限制输入/输出、字段总数、命名长度、嵌套、内存和单次计算；外部模板中的执行逻辑不可信；取消/解绑/断开/重启时回收 worker；不得把脚本结果直接作为产测 PASS、写入参数或真实测量校准证据。先做 in-process 纯 native parser baseline，再建立独立 Lua batch IPC；每帧单独一次 JSON IPC 的设计先压测，不能承诺目标帧率。

### 3.3 数据变换、变量与记录

- P1 最有价值的无脚本变换：gain/offset、单位标注与明确换算、限幅仅用于展示且标注、简单差分、移动平均（可配置窗口、缺值策略）、显式位域和向量模。处理后输出独立字段 id，不篡改原字段；区分有效/缺测/溢出。由槽位/字段 ID 管理，变量作用域按工作区/绑定精确界定；定义有类型和依赖，检测循环和跨会话污染。
- P2 可选纯 Lua transform：输入只读记录、输出有限派生字段，禁止递归跨设备操作、禁止隐式单位转换；精确字段路由、版本/变换链、日志诊断和原始记录可回放。配置不自动执行；安全模型同行上面的 parser role。
- 录制回放：Janus 已有 CSV 导出/离线 Plot，计划统一“保存会话+源/模板快照”支持 CSV 回放时同一仪表盘（按实际时间轴、回放倍率、暂停/跳转），避免把离线记录伪装真实在线硬件。暂不承诺 MDF4/Historian 数据库、云上报。

## 4. 原始性能与显示性能分开建立门槛

[Serial Studio 官方 README](https://github.com/Serial-Studio/Serial-Studio) 与 [二进制解析文章](https://serial-studio.com/blog/binary-serial-protocols-cobs-messagepack) 对 256,000 frames/s 的说明区分 Lua 数值解析 hotpath（256k）与更轻的原始抽取/内置 C++ 解析（4倍门槛）。[官方产品介绍](https://serial-studio.com/brochure) 声明三平台构建机测门槛；这不是 GPU 绘图帧率、真实串口吞吐或所有复杂协议通用速率。参考其方法，不冒称 Janus 已达到同指标。

| 基准层 | 测试定义 | 验收及测量 |
|---|---|---|
| L1 framing | 固定长度/按行 / JustFloat / COBS / SLIP，生成可重现数据，1/4/32数值字段与不同帧长，随机分片 | frames/s、bytes/s、p95/99、分配次数、零错帧/错误重同步 |
| L1 decode | CSV数值、JSON name/value、JustFloat、GH、MessagePack、Lua 策略分别比较（单独指定脚本与批量大小） | 从相同 payload 到完整 typed field record；不得将点数计作帧数；完全一致输出/校验正确；不混入 UI |
| L2 pipeline | 单源/双源，正常/故障交错，同名字段、断开、重连、绑定代际、录制开/关 | 帧完整性+乱序/损坏计数、跨源隔离、端到端排队、内存上界；合理背压/显式丢弃策略 |
| L3 presentation | 现有比较双100Hz×32字段×12卡每路 30min，三源17卡（实际已可运行）及多卡呈现 | p95≤50ms 原目标不变，观察 p99/max、RSS/private、CPU、长测稳定性；显示60Hz等目标应与实测 GPU FPS 明确区分 |
| Lua parser | 有界每 binding 独立 worker、全批按序、脚本异常/超时/取消 | 先 baseline，不把 native 解析数字混成脚本数字；根据测量决定 batch、低拷贝 serialization 或小块 fast lane；保留隔离 |
| CI | 独立 Release bench harness，锁定 fixture、字节数、字段数、窗口、采样次数；运行 warmup+多轮中位及尾延迟 | PR 先加 correctness + 快速 CPU benchmark；基线稳定后再在固定适配 runner 做明确 regression gate（合适阈值与误差分析），完全长测/跨平台单列；不能用降采样、丢帧、调阈值掩盖性能问题 |

短期关键：分析当前仪表盘长测 p95 62.848/62.653ms vs 50ms；避免 GridLayoutState 每 draw 重建、相同字段轨迹 Vec 重复 clone、全盘刷新。保持统一 Feed 只读快照和有界数据窗，按 binding watermark / dirty 状态合并刷新，非可见卡片不做展示计算，保留采集和录制全帧数据。FFT/heatmap/图像等较重组件后台计算、独立更新频率/预算，不把 GPU 绘制每帧同步到接收线程。

## 5. 阶段执行和验收顺序

- **P0 当前版本验收+风格**：按视觉补充文档先完成 7 已有组件、紧凑模板、数字/单位、原生 UI 交互、透明材质、多尺寸；修现有 30min p95；复审原计划所有功能、格式兼容和安全权限。
- **P1 价值最高扩展**：多字段表格/灯组/计量器、ACC/指南针与 XY/FFT/只读终端；已有文本/JSON模板化；COBS/SLIP + MessagePack + TLV；原始 benchmark + 变换基础。优先复用现有 crate，明确测试。
- **P2 通用扩展**：普通 GPS NMEA/UBX/MAVLink 被动遥测、离线航迹/3D轨迹/瀑布/有界图像；Lua parser role 与纯脚本变换，按安全评审逐步纳入；布局/会话 CSV 回放。
- **P3 专业插件**：只读自定义 Canvas 与原生模板，有需求再双脚本语言，地图瓦片/3D高级图等独立评估。不得为功能齐全盲目引入依赖、自动网络操作或外部许可证限制。
- 每一阶段按现有仓库流程列出改动文件、可重复测试、实际 UI 截图/Release 回归、最后复审。新增模块 Wiki/中英文帮助、协议测试附录、README 功能矩阵、第三方 License 清单同步。独立子模块、分类提交；现有主线未提交工作的原作者/6.3 负责最终整合与复审。不发版，直到用户现有发布指示及所有 CI 门槛满足。

## 6. 公开参考

- [Serial Studio Gallery](https://serial-studio.com/gallery) / [Widget Reference](https://serial-studio.com/help/widget-reference)
- [Frame Parsers](https://serial-studio.com/blog/frame-parsers-and-the-empty-parser)
- [COBS and MessagePack](https://serial-studio.com/blog/binary-serial-protocols-cobs-messagepack)
- [Data Flow](https://serial-studio.com/help/data-flow)
- [Serial Studio README](https://github.com/Serial-Studio/Serial-Studio) / [性能产品介绍](https://serial-studio.com/brochure)
