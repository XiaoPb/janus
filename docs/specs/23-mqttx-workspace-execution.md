# Janus MQTT 工作区实施计划 · MQTTX 布局

状态：设计待执行，**BLE 阶段通过后再开始 MQTT 实现**。基线：Janus master a525920。以下尺寸、接口增量与预算为验收目标，不代表现有实现或测试结果。

## 1. 参考范围与取舍

已核对三张用户原图、本地 E:\Code\Rust\mqttx 及其 [LiJoeAllen/mqttx 快照 5cea9be](https://github.com/LiJoeAllen/mqttx/tree/5cea9be)。这是 Rust 桌面项目。以截图的布局为准，源代码用来定位行为，不引入另一套应用壳、存储或运行时。以下路径相对参考仓库。

| 依据 | 源码入口 | Janus 取舍 |
|---|---|---|
| 连接管理 | app/src/ui/app/{sidebar,main_area,titlebar}.rs | 配置列表只出现在固定“连接代理”页；会话只用 Janus 第二行 Tab，不增加第三行标题或另一套应用侧栏 |
| 图一 1002×900 | app/src/ui/connection_form.rs 的 render、build_inner | 分组表单，顶部主机/端口，名称/协议/传输，分组，Client ID；下部认证与心跳，显式保存、连接分开 |
| 图二 997×288 | 同表单及 crates/mqttx-core/src/model/connection.rs | MQTT 5 属性和遗嘱是条件段落，不是独立页。截图展示的配置值不是 Janus 实际能力 |
| 图三 1733×1284 | app/src/ui/connection_view/mod.rs、subscribe.rs 的 render_subscribe_bar、render_subscriptions | 横向订阅工具条，下方左侧约 20% 可折叠订阅列表；切换列表行仅过滤右侧消息 |
| 图三中部 | 同目录 messages.rs、messages/{snapshot,list,detail}.rs | 消息流/日志用就地分段切换，不增加导航 Tab；方向筛选、搜索、暂停、清屏、明细 |
| 图三底部 | publish.rs 的 render_publish_bar、presets.rs、vars.rs | 编辑器横跨整个工作区；先支持主题、格式、负载、发送；预设、变量按独立里程碑交付 |
| 数据建模 | crates/mqttx-core/src/model/{message,subscription,publish}.rs、mqtt/ 和 store.rs | 借鉴实体拆分；Janus L2 持有会话真值，L3 不直接操作 MQTT 客户端 |

协议验收依据：[MQTT 3.1.1](https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html) §3.1–3.3、3.8–3.11、4.3、4.7；[MQTT 5.0](https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html) §3.1–3.3、3.8–3.11。不能以其他客户端的 UI 选项推断当前后端能力。

## 2. 先锁定真实边界

- 当前入口 crates/janus-ui/src/live_network.rs：target 构造 NetworkTarget::MqttTls；same_mqtt_identity 以主机去尾点、忽略 DNS 大小写、数值端口和大小写敏感的 Client ID 判重。Client ID 限 1–23 个 ASCII 字母数字；不要照搬截图带下划线的示例。CA 是 PEM 证书路径，不能为空。保持原生证书链和域名校验；禁止失败时悄悄切明文。
- crates/janus-transports/src/mqtt.rs 及 mqtt/live.rs 的 exchange：3.1.1，Clean Session=true，Keep Alive=0，无用户名密码。精确单主题订阅、QoS 0、非保留发布；收到的 retain 单独呈现。L0 Remaining Length 上限 1 MiB，并非可发净载荷；计算主题长度、两字节前缀及其他协议开销。不要把本机测试用明文入口暴露为公网 TCP。
- 真实路径 crates/janus-services/src/app_service/network.rs、mqtt_service.rs、app_service.rs；使用 attach_network、live_session、execute、send_request。现有 UI observe_network 将主题、QoS、retain 拼成显示字符串；改为保留结构化元数据，禁止从字符串反解析。现有 Link.pending / subscribed 必须迁移为 L2 可恢复快照，不再由页面单独维护第二份已订阅事实。
- 已知差距：缺配置库、结构化消息表、取消订阅、真正通配符与批量管理、持久会话、可调心跳、自动恢复、账户认证、QoS 1/2、保留发布、MQTT 5 及遗嘱。首批不以 Mock 解锁。所有不可用项说明原因且不能产生网络副作用。

## 3. 页面规格

### A. 固定连接页

主侧栏仍为 MQTT。固定 Tab 始终保留；打开后左侧可搜索、按组收起的已保存配置列表，右侧是当前表单。首次使用直接显示新建草稿，不放示例连接或无意义“0 项”。已打开的配置点击“切到会话”，不隐式二次拨号。新建、复制配置（新 ID）、编辑、删除仅修改本地配置；使用中的配置不能直接删除。连接成功后打开同名会话 Tab，失败留在表单并定位错误；断开后保留历史和草稿，关页显式清理。修改配置不热切换正在使用的会话。

| 分区 | 布局与校验 | 首批状态 |
|---|---|---|
| 基本信息 | 主机:端口约 4:1；名称/协议/传输三列；组选择/新建组两列（新建非空优先）；Client ID 独占一行，右侧刷新按钮 | 必填标识，端口 1–65535，默认 TLS 8883；协议 3.1.1、TLS 只读；刷新不覆盖在线会话或触发连接 |
| TLS | “CA 证书路径”+本地文件选择；空值、不可读、非法 PEM、证书链/域名错误区分 | 可用；无私钥配置，不保存证书内容 |
| 认证与心跳 | 用户名/遮罩密码/Keep Alive；连接超时/重连次数；Clean Session、自动重连、恢复订阅、启动连接各行开关 | 显示实际固定值或禁用解释；不可显示假 60 秒心跳。自动行为默认关闭，不能仅加载文件即发起连接 |
| MQTT 5 属性 | Session Expiry、Receive Maximum、Maximum Packet Size、Topic Alias Maximum | 仅 5.0 后端可用且已选中时展示；明确方向，客户端 CONNECT 广告的是接收侧限制，不能当成服务端颁发额度 |
| 遗嘱 | 启用后展开 Topic、Payload、QoS、Retain；遗嘱并非即时发送 | 等独立 CONNECT 编码、异常断线测试后开放；3.1.1 也有遗嘱，不与 5.0 绑定 |

所有字段直接可编辑，沿用 gpui-kit 的 Select、输入、Switch、折叠控件及 Janus 样式令牌。分区间隔 16、卡片内边距 16、行列距 12、基础控件高 34 逻辑像素；字体放大时取实际行高加内边距。动作区固定，表单内部滚动；未保存切换配置需保留草稿或确认放弃。名称、组名和客户端 ID 是不同实体。

### B. 会话工作区

~~~text
标题栏第二行     [连接代理] [● 装置 A ×] [○ 装置 B ×]
╭───────────────── 工作区 ─────────────────────╮
│ 订阅主题       [QoS] [别名] [高级] [+订阅] [断开] │
│ 订阅 ‹ │ 消息流 / 日志    全部 接收 发布   搜索 计数 操作 │
│ 主题 A │ 时间↕       主题       QoS    大小    负载       │
│ 主题 B │ 消息虚拟列表 / 空态 / 选中详情                  │
│ 发布主题       QoS    格式   预设  保留   [发送]         │
│ 多行负载编辑器                                          │
│ 已连接 · 主机:端口 · 3.1.1/TLS      RX / TX / 溢出      │
╰─────────────────────────────────────────────╯
~~~

1. 订阅区位于消息区上方，别名只在本地显示，非协议 Topic Alias。订阅 QoS 和发布 QoS 独立。首批占位明确“精确主题”，不宣传 +/# 或批量；保留大小写、前导斜杠、空格和逗号，不偷偷 trim/split。拒绝空、NUL、超长和非法编码。将来批量用逐行或 chip 显式确认，避免误拆合法主题。
2. 左栏含全部、待确认、已订阅、拒绝/失败及重试入口，条目显示别名、完整 Topic 提示、授予 QoS。列表行点击只筛选，不补发。无 UNSUBACK 能力时“取消订阅”禁用，不能用删除列表行冒充取消。无订阅、无消息、过滤无结果、离线四种空态分别提示。
3. 消息表按接收序号稳定排序，可按时间反向。大小使用原始字节；负载预览按字符边界截断，二进制显示 HEX；详情可选中复制明文/HEX、格式化 JSON，不改原字节。RX/TX 使用方向文字与图标，不只依赖色彩。暂停冻结视口而非网络；恢复显示新增/淘汰数。清屏只清当前视图历史，不退订、不重置累计收发；导出仅显式操作，默认关闭未实现入口。日志只显示脱敏生命周期和命令结果。
4. 发布区主题独立且可从选中行显式填入；文本/HEX/JSON 编码校验失败不发送。空负载与无主题分别处理，允许显式确认发送合法零字节消息。保留仅展示关闭、禁用原因。编辑器默认一行，最多六行，预留消息区至少 96 px，不足则提早内部滚动；按钮与单行等高。预设或变量将来只填草稿、预览求值结果，不执行脚本，不自动发送。
5. 以工作区实际宽度布局：≥960 显示内栏（20%，限制 180–280）；720–959 可手动折叠，次要动作收进更多；<720 默认收为抽屉，订阅、发布工具条各可两行，表格优先主题/负载，时间和大小进详情；连接列表改为下拉或抽屉，表单三/二/一列渐进。覆盖中英文、125/150% 与小窗，按钮不可被裁，状态栏始终在圆角区内。顶栏不重复连接名和状态大标题，强调色仅用于活动操作。
6. Tab/Shift+Tab 依视觉顺序，方向键+Enter 操作选择器，Esc/点击空白关浮层并恢复焦点。Enter 在编辑器换行，Ctrl+Enter 仅焦点在发布区且没有输入法组合/浮层时发送一次，禁止按键重复；订阅须点按钮或聚焦按钮按回车。Ctrl+F 定位消息搜索，Ctrl+K 仍属全局。切换会话保留各自草稿、过滤、选中、滚动位置和暂停状态。

## 4. 分层契约与可靠性（新类型为设计名）

| 层 | 职责及修改位置 | 禁止 |
|---|---|---|
| L0 | mqtt/live.rs 管帧、包标识符、TLS、超时、关闭；控制完成关联 request_id，Data 保留 Topic、方向、时间、原始负载、retain，扩展按需携带 QoS、dup | 绑定 UI、把一次 socket read 当一条消息 |
| L1 | 消息边界以一次 PUBLISH 为准，按 SessionKey + Topic + 绑定版本选择负载解码器；JSON/文本/二进制可独立预览 | 跨 Topic 拼帧，解码失败丢掉原始数据，绕过协议层喂图 |
| L2 | AppService 增量提供 mqtt_snapshot(key) 与能力集，保存实际连接状态、订阅结果、待处理命令、有限历史和序号；持久化配置独立于网络任务 | 根据 UI 点击伪造在线、已订阅、已送达 |
| L3 | 在 pages/connect/workspace.rs 现有会话分派下增加 MQTT 专用工作区内容，复用 live_network.rs 会话和 shell.rs 路由、表单与状态栏 | 再做独立窗口/运行时、直接访问网络、改动 UART/BLE/TCP 终端逻辑 |

- 配置 ID 稳定，连接尝试持有 attempt_id；异步返回时若已取消/草稿变更，释放旧连接而不抢焦点。在线身份按规范化 host、port 与原样 client_id 判重，含连接中。运行会话以 SessionKey(session_id, epoch) 隔离，入站事件校验 epoch 和 sequence；换代后清空已确认订阅，旧回调仅可清理旧资源。
- 订阅：execute(key, Control::Subscribe(...)) 返回 request_id 只生成 pending；L0 按包标识符匹配 SUBACK，当前 0 为成功、0x80 拒绝；CommandCompleted 再更新 L2。拒绝不结束会话；超时、无效包、断线撤销 pending，给出可重试原因。允许 retained PUBLISH 比 SUBACK 更早到达，消息入表不推断已订阅。扩展 UNSUBSCRIBE 时等 UNSUBACK 后再删实际订阅；失败仍保留。未来请求 QoS 与授予 QoS 分列。
- 发布：send_request(key, SendRequest::topic(...)) 只表示已提交，写完成走真实 TX 事件且仅入表一次。QoS 0 没有 PUBACK，不显示“对端已收到”；同主题回送算独立 RX，不按正文去重。将来 QoS 1 等 PUBACK，QoS 2 走 PUBREC/PUBREL/PUBCOMP，重发和重复包单测先行。断开、超时不自动重发。
- 资源目标：单会话消息正文及元数据合计不超过 8 MiB 或 5000 条（先到为准），全局 32 MiB，队列同时限制条数与字节；共享不可变负载，不在每次渲染复制全文。每帧最多消费 32 条再调度，虚拟列表、搜索和详情按需生成。Lagged 重新取快照并按水位补差，丢失和本地淘汰分计，不宣称无损。录制独立有界写线程，失败显式停录，不阻塞收发。
- 配置采用版本化 JSON 与原子替换，持久化名称、组、主机、端口、协议、Client ID、证书路径、本地布局；订阅意向与确认表分离，不恢复为在线。文件损坏保留原件，不静默清空。密码后续只用系统密钥库引用，不进 JSON、日志、截图、导出；默认不保存消息正文、主题草稿、证书内容或明文凭据。切换应用语言、主题和重启都不触网。

## 5. 实施顺序与验收

以下是可独立回退的分类提交。每步先写对应失败用例，改动后运行目标包测试和检查；首轮交付 M1–M4，不把 M5 以上作为既有能力。

| 顺序 | 提交范围 | 必过条件 |
|---|---|---|
| M0 门槛 | BLE 验收结论、最新 master、AGENTS.md、git status；检查 live_network.rs 和 workspace.rs 的 BLE 新逻辑 | 不覆盖并行改动；记录 UART/BLE/TCP、MQTT 窗口基线；无新工作树 |
| M1 UI | 连接列表、分区表单和会话布局；复用现有 GPUI Kit 与 Tabler，先用显式 Mock/测试 fixture | 图一至三分区对应，窄窗无裁切，运行中背景不重复；硬件模式无虚构条目 |
| M2 服务 | 增量快照、关联命令、结构化消息、限制容量、配置读写 | 认证失败不降级；断线与切代旧事件隔离；重启只恢复配置；敏感字段不落盘 |
| M3 联调 | 真实 TLS 连接、精确订阅、发布、筛选详情、断开、错误重试 | 本机临时 TLS Broker + 测试 CA，两个客户端一收一发，SUBACK 与全文逐字节核对；无公网依赖 |
| M4 验收 | Windows 截图、文档、回归，提交可追溯结果 | 新独立审查者对照三张原图；差异修复后重拍，未实现功能保持明确禁用 |
| M5 增量 | 先取消订阅、批量和通配匹配，再账号、心跳、重连策略；预设、变量、导出分开提交 | 每项先协议测试后放开 UI；主动断开不重连，自动恢复需显式授权，通配测试含 $ 系统主题 |
| M6 扩展 | 独立评估维护中的 MQTT 引擎适配器与现有实现，隔离 QoS 1/2、retain、持久会话、遗嘱、MQTT 5 和其他传输 | 每项具备完整握手、错误、重连一致性证据才声明支持；不以更换引擎为首批前置条件 |

### 回归矩阵

- **表单**：端口 0/65536/08883、非法 Client ID、主机大小写与尾点判重、无 CA/错误域名、关闭后迟到连接、配置损坏恢复。验证仅编辑、切页、保存均无连接副作用。
- **协议**：拒绝/迟到/乱序 SUBACK、提前 retained 消息、半包粘包、空负载、非 UTF-8、超长、回送、两个同主题异会话、订阅中断线、旧 epoch 回调，计数与实际包逐项比对。
- **负载**：本机合成 10 万条混合长度消息；记录峰值内存与队列、被淘汰条数、交互响应、暂停恢复和关页释放；达到预算必须显式淘汰或告警，禁止静默遗漏。历史窗口用上限/上限+1 测试。
- **截图**：1440×900 和 880×560，浅/深、中/英、100/125/150% 交叉覆盖；连接页上下两段、空态、混合方向、失败、暂停、折叠、详情、多行发布，另复验 BLE 真机入口没有退回模拟。窗口隔离配置，不关闭用户现有串口窗口，不拍密码、设备地址或真实数据。
- **命令**：pwsh -NoProfile -File scripts/check-format.ps1；cargo test --locked --offline --workspace --all-features；cargo clippy --locked --offline --workspace --all-features --all-targets -- -D warnings。另跑 janus-ui --smoke-hardware 与显式 JANUS_BACKEND=mock 的 --smoke-mock，新增本机 Broker 路径单测，既有 TCP 回显不代表 MQTT 通过。真实公网、硬件专测默认忽略，不使用 --ignored 批跑。验收记录按本机/模拟/外网区分，列出提交、限制与下一步。


## 6. 首轮交付与复验记录 · 2026-12-14

本节优先于文首的计划状态。BLE 先决条件已通过，按 M1–M4 执行了首轮核心路径，**未覆盖整份回归矩阵**。

- 代码：bd1d9f1 本机临时 TLS Broker；66391e2、c601399 提供 L2 配置、订阅快照、消息预算；02d9fbb 为 R6 界面、接收/发布列表与调试入口。配置路径为 %LOCALAPPDATA%/Janus/mqtt-profiles-v1.json，用户配置文件未用于测试。
- Windows 调试构建通过，janus-ui 332 项库测试通过，严格 Clippy 通过。运行 python scripts/tests/mqtt_tls_loopback.py --port 0 --seconds 600；仅取其第一行提供的端口与临时 CA 路径，分别赋给 JANUS_LOCAL_MQTT_PORT 和 JANUS_LOCAL_MQTT_CA。在独立 LOCALAPPDATA 运行 janus-ui.exe --smoke-mqtt-local（仅 debug、hardware 模式）；入口固定 127.0.0.1。JanusRx 先订阅 janus/test，确认 SUBACK 后 JanusTx 发送 37 字节合成 JSON；双客户端正式服务 TX、RX 事件逐项核对主题及原字节相同，输出 JANUS_MQTT_LOCAL_OK。此调试入口保留窗口供检查，结束后仅关闭测试窗口，在临时 CA 同目录建 STOP 终止 Broker。
- 实窗首轮发现消息行未铺满导致列错位，修复后复拍；独立截图复核覆盖中文浅色约 1027×721，连接列表和表单、收发 Tab、订阅栏、QoS/大小/负载列与状态栏。隔离配置经显式保存、重新启动后显示。最终去掉旧重复订阅列表、将空消息确认绑定到主题后再跑上述 37 B 链路通过。截图不证明全部控件和协议能力。
- **尚缺验证**：880×560、125/150% 缩放、中英及深色交叉组合、外部 Broker、真实凭据、长时间压力和全量故障注入均未验收。M1–M4 后续细节包括分组折叠、完整日志及详情展开、导出、多尺寸输入区预算与快捷键覆盖。当前日志为会话和订阅摘要，配置分组为直接文本，发布沿用终端 4096 字节输入限制。M5/M6 的取消订阅、通配/批量、账号或 OAuth、高 QoS、保留发布、自动重连、遗嘱、MQTT 5、变量与预设等均不是本次交付能力。公网历史记录不能替代此版实测。
- 整合回归：cargo fmt 通过，workspace --all-features 共 480 项通过，10 项专项默认跳过，工作区全目标严格 Clippy 通过。
