# 24 · Janus 设备协议实施与验收计划

基线 master de8ceb6。本文规定目标，不代表功能已经通过。按 P0 → P1 并行 → P2 → P3 → P4 执行；每批独立提交，先失败用例再实现。只在现有仓库工作；旧库 E:\Code\CPP\combridge-rust\libs 只读，不引入绝对路径、外部进程或另一个运行时。保留运行中的 Janus 和用户设置。

## P0 · 现状与决定

- L0 仅输出有序字节与路由元数据；串口读取、TCP read、BLE Notify 都不是帧。BLE 按外设和特征，TCP 按连接和 peer 隔离。MQTT 按会话与实际 topic 隔离，一条消息即一个输入边界，不跨消息拼接；若该传输尚无适配，禁止在 UI 假报可绑定。
- L1 crates/janus-protocols/src/session.rs 的 SessionRegistry::open(id, version, mapping) 返回 Session::Lines 或 Rpc；已有 plain-text、json-lines（NumericMapping.pointer/channel）、rpc v1。gh3220.rs 的 Decoder::push 只给 FrameKind，不能当成样本解析成功。保留 version_query 和现有统计兼容性。
- L2 crates/janus-services/src/app_service/binding.rs 已有 stream_binding、bind_protocol、drain_rpc、RpcBatch（256 帧，另计 dropped）；ble_scan.rs 的 GhStats 只统计。L3 crates/janus-ui/src/live_network.rs 有专用真机通路，pages/plot/workspace/protocol_source.rs 仍引用 protocol_mock::TARGETS，不能据此认定真实曲线可用。
- 两种二进制头同为 AA 11，但第三字节一个为命令，一个为长度。必须显式绑定，不自动探测，不把 GH3220 当作 RPC，不改变 rpc v1 现有行为。注册版本是 Janus 适配器版本而非固件版本。新增 gh-uprotocol、gh-rpc、line-delimited、line-regex 各 v1；未知 id、版本、配置组合拒绝且保留旧绑定。新增解析器靠注册工厂扩展，用户规则不执行脚本。

## P1 · 并行模块与接口（相对 janus-protocols/src）

集成人单独持有 lib.rs、session.rs、codec.rs、Cargo.toml 和 Cargo.lock，先加模块入口与 regex 依赖，按模块到位顺序启用；其他人只改本节各自路径和模块内测试。建议合同：各解码器独立持有状态，feed(&mut self, bytes: &[u8]) 输出按顺序的事件或错误列表，finish 报残帧并复位；共用层适配具体类型，不强迫二进制实现文本 Codec。SessionRegistry::open_config 接收类型化配置，旧 open 保留代理。事件区分记录、命令回复、未知帧、错误，原始字节只走原有记录路径。每次输入按块驱动，避免为无限流构造无界 Vec。

### A · gh3220.rs 与 gh3220/：µProtocol

1. 对照 gh-uprotocol/src/{frame,crc8,cmd,event}.rs。AA 11 | cmd:u8 | len:u8 | payload ≤233 | CRC8，整帧 ≤238，CRC 覆盖头至载荷，初值 FF、多项式 07、MSB 优先。复用一个流式找头器，错长/错 CRC 逐字节重同步，保留末尾 AA；避免统计与解码两次消费。命令编码检查长度。GET_VER(19, FW=01) 黄金字节 AA 11 19 01 01 EC；按子类型关联回复。16 事件解为事件码与 id，禁止自动 ACK；未知 cmd 只分类。
2. 0B NEW_STRUCT_RAWDATA 去外帧后送 DataDecoder::feed。优先在许可允许下移植旧 data/、agc、压缩依赖的纯算法并标注出处；无法搬移时依据独立 fixture 重写。保留 PacketHeader.function_id/data_type/channel_mask/package_type/data_len，检查 splice 顺序、结束、FIFO、zip 基线、丢帧与回绕；拼接最高 64 KiB，异常丢弃未完成包并重置依赖状态，禁止拿上次有效值冒充当前值。
3. Record → 元数据 function_id、frame_id、slot_cfg、flags；字段 raw[n]、agc[n]、gs/gyro[x,y,z]、cap/temp[n]、algo[id]，路径按功能号分组。核对掩码与实际槽位，无法确定只用记录序号。单位未知保持原整数，不将计数标为温度或生理量。缺失字段不补零。对齐旧库逐字段比较非压缩、压缩、拼接、截断和坏包后恢复。

### B · gh_rpc.rs 与 gh_rpc/：protocol_rust

1. 不复制旧 rpc/core 全局调度器。复用本仓 rpc.rs 的 RpcDecoder::feed/finish、RpcFrame::command/encode。与旧 rpc/src/{frame,types,package,unpacker}.rs 双向对照：AA 11 | body 长 | TypeKey | key | 可选 invoke | 非 FIN 的 index | params | body 累加和 mod 256。保留 type_key 位域、key 原字节、invoke、index 和 params；secure 位不等于已认证。TX ≤240，RX ≤259，key 按现有 ≤31 字节，覆盖旧 32 边界拒绝。
2. gh-rpc/src/{commands,executor,frame_decoder,types}.rs 以 key 分派，GH3X_GetVersion、Event、F、FW 和未知 key 保留类型及参数；G 单独解包 PackHeader、varint、zigzag，拒绝溢出和截断。GhFuncFrame.id/frame_cnt/timestamp 为元数据；gsensor_data.acc、GhFrameData.rawdata/ipd_pa 为字段，flag/agc_info 单独保留。遵守 32 通道、6 GS、32 算法项限制。分片按路由、key、invoke 隔离，非连续索引拒绝，FIN 完成；组包 ≤64 KiB、至多 16 个在途、超时 5 秒清理，不自动重发。未验证的 key 不做推测性数值转换。
3. 以旧库独立构造的固定包验证参数类型、数组、空参数、索引、校验、分片乱序/重复/过期及 G 字段。不能仅做本端编码后本端解码。仅离线验证，不向 GH3220 发送 RPC。

### C · line_rules.rs 与 line_rules/：通用字符串

- 沿用 MAX_PENDING_BYTES=64 KiB，LF 结束，去紧邻 LF 的单个 CR；UTF-8 完整行后严格验证，跨块字符合法。非法行报 InvalidUtf8；超长仅报一次，丢至下个 LF 后恢复；EOF 残行报 IncompleteFrame。空行不发样本。保留 plain-text 原语义。
- 分隔符默认逗号，允许 Tab、分号或 1–16 字节非空字面串，不含 CR/LF。按字面切分，保留首尾/连续空列，最多 256 列；UI 第 1 列映射内部 0。引号无转义含义，不支持 RFC CSV 引号内逗号或多行，完整 CSV 另走文件导入。样例 1,,3, → 四列，第 3 列仍为 3。
- 正则使用 Rust regex，配置时编译，模式 ≤4 KiB，编译及 DFA 各限 2 MiB；不支持环视、反向引用，不用回溯引擎；每行只取首个匹配，按名称或 1 起捕获组映射，最多 32 项。例 ^T=(?<t>-?[0-9.]+)$ → t → temperature。无匹配只计数，非法模式/不存在组/重复别名在应用前报错。
- 每字段显式选择文本或有限 f64，数字解析前 trim；空、缺失、NaN、Inf 或非法数字不发该点，其余列有效，保留原时间位置。测试 UTF-8 每字节拆分、CRLF 跨包、多行粘连、上限 ±1、不匹配及恢复。

## P2 · L2 集成（单独负责人）

在 janus-services/src/app_service.rs、app_service/binding.rs 与对应流处理模块扩展 bind_protocol_config(expected, config)，校验 StreamBinding 全字段 device_id/transport/generation/protocol，再原子替换，失败不动旧状态。重绑、断连、清空、切换字段后重新取得令牌；传输缺口复位半帧、压缩状态与待回复请求。旧代次数据、迟到响应和旧句柄操作不得污染新会话。

每条记录附端口、路由、会话、代次、协议版本、记录序号和接收时间；有设备时间另存原始值及已知单位。同记录多字段共享横轴；仅发布选中有限数值，绘图源键再加字段路径。原始日志/录制不因解码失败而丢失，二进制不走 UTF-8。每绑定待消费结果至多 256 条且累计 ≤1 MiB，溢出显式计数和缺口，限批拉取，UI 不阻塞。测试双设备交错、同名字段、错误版本回滚、断连重连、迟到包、慢消费者、录制不重复。

命令配置分固定模板和自定义：文本命令仅一行、明确结尾；RPC 配 key、参数类型/值及响应关联；µProtocol 只开放已校验模板。先编码预览，再显式发送；更改下拉、保存、重连不发送。未关联回复不得解除其他请求；超时/断连明确结束，默认无重试。配置持久化带 schemaVersion=1，仅保存规则与逻辑路由，不保存原始数据、临时会话令牌或自动执行状态。

## P3 · L3 交付（独立 UI 负责人）

pages/protocols.rs 用真实 L2 列表和 Kit Select 选择设备/路由、协议及字段；按类型展示规则、样例预览、错误位置、应用/解除和命令预览。复用固定 Tab，避免嵌套或调试文字。live_network.rs 不再只展示分类；pages/plot/workspace/protocol_source.rs 区分真实与 mock 源，源失效显示断开，不自动改绑。测试窗口窄宽、深浅色、错误配置还原、无数据和多设备切换。以普通启动入口走一次“设备 → 协议 → 字段 → 实时绘图”，截图仅用合成数据，交新审查人复核。

## P4 · 发布门槛

1. 每模块提交前运行 cargo test -p janus-protocols；集成后 cargo test -p janus-services、cargo test -p janus-ui、cargo fmt --all -- --check、cargo clippy --workspace --all-targets -- -D warnings、cargo test --workspace 及完整应用构建。复验 plain-text、JSON Pointer、原 rpc drain、日志、录制和绘图；必要时仅 COM9→COM10 合成文本回环。记录失败和未跑项，禁止将 mock 算成真机。
2. Windows 仅唯一匹配 GH3220_Nordic，已有连接占用则停止，不抢占、不关闭用户应用。核实 --smoke-gh3220 与进程环境 JANUS_TEST_GH3220=GH3220_Nordic 双门禁及实际调用链；短时订阅 Notify（约 5 秒），允许一次上述只读 GET_VER，无重试，不配对、不配置采集、不写寄存器、无 OTA/产测。只释放本次订阅和连接。禁止保存或输出地址、原始通知、版本内容、样本值。
3. 仅报告通知数/字节、合法帧、CRC/长度错误、有效记录/数值字段数量、丢帧、版本响应次数与断开状态。至少一条有效 0B 记录和对应字段进入真实 L2 才通过数据链路；仅识别帧头不算。无推流、设备不可达、权限受限或版本未回应须逐项标未验证。按模块记录 commit、测试范围、兼容差异和剩余风险；不推送。

## 实际验收 · 第一批（代码截至 23308b2）

| 范围 | 已验证 | 边界与后续 |
| --- | --- | --- |
| GH3220_Nordic 真机 → L2 | 经授权关闭旧 Janus 后独立运行 --smoke-gh3220，唯一匹配。31 次 Notify，RX 5796 B；单次 GET_VER，TX 6 B。30 个数据帧、1 次固件版本响应，CRC 和长度错误均为 0。L2 输出 150 条记录、1530 个数值字段，错误和丢弃均为 0，正常 Closed。 | 旧窗口仍开时精确匹配为 0，不能据此认定进程占用。仅证明此次数据链路，不含真机绘图或全部包型；压缩且带 AGC 的 FIFO 包仍拒绝解析。 |
| 行规则 → 实时绘图 | 独立 Windows 窗口，880×560、英文深色；本机 TCP 送入 56 条合成记录，经 line-delimited 映射 value 绘图。 | 不等于 BLE 真机曲线或所有正则场景验收。 |
| 规则持久化 | c8e2fe1 验证 L2 命名规则存储 API，严格校验 schema、原子替换；草稿不含活跃绑定、命令或样本。 | 不代表 UI 重启恢复已验收；不自动连接或发送。 |
| GH RPC 与路由 | 已有离线分片组装及 G 数据解码。当前协议流绑定支持串口、TCP、原生 BLE。 | 分片关联不等于请求应答匹配。待补 RPC 应答关联、请求超时、真实 RPC 设备验证，以及 MQTT 按实际 topic 隔离的接入。 |


最终合并回归：全工作区 526 项通过、10 项专项忽略，格式检查、严格全目标 Clippy 和 Windows Release 构建通过。另以 1280×800 中文浅色窗口独立复核设备协议→绘图：本机 TCP 合成数据选择指定接收路由、应用分隔符和字段规则，试解及实时绘图通过；截图不包含 GH3220 真机样本。不把草稿按钮可见等同于用户配置现场验收。已打开单个正常 Release，不自动接设备。
