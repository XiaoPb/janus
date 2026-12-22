# Janus MCP 工具参考

## 访问与权限等级

在 Janus 桌面应用的「设置 → MCP」开启本机监听。初次使用默认关闭，重启后恢复上次的开关状态；使用 Streamable HTTP 地址 `http://127.0.0.1:37387/mcp`，不是 stdio。监听器拒绝外部网络及浏览器请求。Janus 只在本机用户配置目录保存 Token 摘要、信任日期和权限设置，不保存设备会话或 MCP 使用的 MQTT 登录凭据。客户端可能把工具结果传给其模型服务，只应授权允许分享的数据。

| 等级 | 能力 |
| --- | --- |
| 仅信任（启动默认） | 可配对客户端，不开放设备工具。 |
| 只读 | 列出已授权设备，查询状态并读取接收数据。 |
| 联调 | 在只读基础上允许发送数据、打开或关闭已批准连接配置。 |
| 高级 | 在联调基础上允许读取 UART 调制解调器输入、设置 DTR/RTS。 |
| 自定义 | 分别设置功能开关，工具列表按启用能力呈现。 |

等级本身不授予设备。在 Janus 中选中已信任的客户端，再授予具体连接、路由或配置。降级或撤销后拒绝后续调用，已经交给设备的命令无法撤回。调整等级后，刷新工具列表或重新连接客户端。

## 添加 AI 客户端

状态卡显示已信任的客户端数量。复制指令和复制地址不含令牌；点击 Codex、Claude Code 或 VS Code，则立即为该份配置签发新令牌，填入认证请求头并复制到本机剪贴板，无需再点「生成并复制客户端令牌」。每次点击都会生成独立邀请，不撤销已信任的客户端。

1. 启用 MCP，选择访问等级，点击所需客户端按钮。把复制结果合并到客户端的本机个人配置，不要覆盖其他服务器，也不要保留同一 Janus 条目的旧认证字段。
2. 在两分钟内启动或重载客户端并在 Janus 批准首次信任，然后重连。超时就重新复制并替换配置中的旧邀请。选择客户端，只开启需要的能力。
3. 配置含明文令牌，不要粘贴到对话、命令行、日志或共享配置，也不要提交到仓库。单独生成令牌用于手动配置；复制指令仍使用不含令牌的设置说明。
4. 已信任的 Token 在重启后仍可使用。从上次批准起满 15 天后，下一次访问会暂停，直到你在 Janus 窗口确认续期。确认后原 Token 和权限再生效 15 天；拒绝不会续期。确认后请让客户端重试或重连。
5. 关闭 MCP 只暂停访问，不删除信任。使用「撤销此客户端令牌」或「撤销所有客户端令牌」可使对应的旧 Token 永久失效。Windows 收入托盘后仍会监听，首次确认或续期时请恢复窗口。重启不自动重连设备。

| 客户端 | 合并配置的位置 |
| --- | --- |
| Codex | 本机个人 TOML 的 `[mcp_servers.janus]`，通过 `http_headers.Authorization` 发送令牌。 |
| Claude Code | 本机个人 MCP JSON 的 `mcpServers.janus`，通过 `headers.Authorization` 发送令牌。 |
| VS Code | 用户级 MCP JSON 的 `servers.janus`，通过 `headers.Authorization` 发送令牌。 |

![本机 MCP 设置](../images/mcp.jpg)

*在本机 MCP 设置页选择访问等级后再连接客户端，不要分享邀请中的令牌。*

## 主动发现与连接

在已信任的客户端下开启「主动发现与连接」。仍需开启全局的「管理连接」。发现、打开、主动连接的收发与线路控制分别授权，无需逐台勾选设备。设置页不再逐设备勾选授权；客户端用已开启的能力建立连接。RFC 2217 使用 TCP 开关，只接受 IP 地址或 localhost。

- 串口：发现本机端口，指定其中一个端口，按需传入连接参数，默认 115200、8N1。
- BLE（Windows 原生）：扫描并查询结果，可先对某一个扫描结果查询 GATT 特征，查询不会订阅或写入。连接时可填 RX/TX 的特征 UUID；两项留空时，只选能够明确确定的路径。扫描结果有效期为 60 秒，特征查询结果只读取一次。
- TCP/RFC 2217/MQTT：默认允许本机和私有地址；公网另有独立开关。域名解析后只拨号到允许的地址，TLS 仍验证原域名。公网 MQTT 必须使用 TLS/WSS。TCP/WS 可填写 Broker，TLS/WSS 使用本地保存的唯一配置及 CA。至少设置一个精确 RX 或 TX 主题，并开启对应的主动连接权限；有 RX 时，收到 SUBACK 才返回设备句柄。
- MQTT 若需认证：在 MQTT 页选中已保存的 TLS/WSS 配置，填写脱敏凭据；在该 MCP 客户端下点「授权当前 MQTT 凭据」。调用 mqtt_open 时传 profile_name 和 authenticated=true。凭据只留在 Janus 内存，绑定该配置，不通过 MCP 返回；撤销凭据会关闭使用它的连接。
- 主动连接返回 profile，使用 connection_poll 获取设备句柄，再调用原有收发工具；connection_close 可断开。撤销能力只回收相关客户端自建连接，已送出的数据无法撤回；Agent 创建的配置不保存。

## 工具与参数

参数是 JSON 对象，不接受未列出的字段。`device` 是 `devices_list` 返回的正整数；仅当客户端恰有一个授权路由时可省略。`profile` 是 `connection_profiles` 返回的正整数，不是设备编号。编号仅当前客户端可用；撤销、重新授权或设备重连后旧编号失效。调用的工具前缀必须与设备的传输类型一致。

| 工具 | 所需能力 | 参数 | 返回内容 |
| --- | --- | --- | --- |
| `uart_discover` | 串口发现 | `{}` | 本机端口名、厂商和产品。 |
| `uart_open` | 打开串口 | `{port, baud_rate?, data_bits?, parity?, stop_bits?}` | 连接中的配置句柄。 |
| `ble_scan` | 扫描 BLE | `{seconds?}` | 扫描句柄，1–20 秒。 |
| `ble_scan_results` | 扫描 BLE | `{scan}` | 状态或设备句柄、名称、可用的 MAC 和 RSSI。 |
| `ble_inspect` | 连接 BLE | `{scan, peer}` | GATT 查询句柄。 |
| `ble_inspect_result` | 连接 BLE | `{inspection}` | 服务、特征 UUID 和属性。 |
| `ble_open` | 连接 BLE | `{scan, peer, rx_uuid?, tx_uuid?}` | 连接中的配置句柄。 |
| `ble_characteristics` | 连接 BLE | `{device}` | 当前自建 BLE 连接的特征。 |
| `tcp_open` | 连接 TCP | `{host, port}` | 连接中的配置句柄。 |
| `rfc2217_open` | 连接 TCP | `{host, port, baud_rate?, data_bits?, parity?, stop_bits?}` | 连接中的 RFC 2217 客户端配置（用 tcp_* 收发）。 |
| `mqtt_subscribe`、`mqtt_unsubscribe` | 连接 MQTT + 读取主动连接 | `{device}` | 开关 `mqtt_open` 声明的精确 RX 订阅；需要与代理交互时返回 `queued` 编号。 |
| `mqtt_subscription_status` | 连接 MQTT + 读取主动连接 | `{device, id?}` | 本地 `active`、代理最近确认的 `broker_subscribed` 及 `granted_qos`；按编号查询 `pending`、`completed` 或 `failed`。 |
| `mqtt_open` | 连接 MQTT | `{host?, port?, version?, ws_path?, profile_name?, rx_topic?, tx_topic?, authenticated?, subscription?}` | 连接中的配置句柄；主机与端口和已保存配置二选一。 |
| `protocol_catalog` | 绑定与读取协议 | `{}` | 解析器 ID 与配置要求。 |
| `protocol_bind` | 绑定与读取协议 | `{device, protocol, topic?, rule?}` | 绑定解析器，返回代次及初始游标。 |
| `protocol_unbind` | 绑定与读取协议 | `{device, generation}` | 仅卸载本客户端的解析器。 |
| `protocol_status` | 绑定与读取协议 | `{device}` | 解析器代次、历史计数与错误数。 |
| `protocol_read` | 绑定与读取协议 | `{device, generation, after?, limit?}` | 读取最多 8 条解析记录；游标失效时明确返回。 |
| `protocol_commands` | 只读协议查询 | `{device, generation}` | 当前绑定支持的只读命令。 |
| `protocol_query` | 只读协议查询 | `{device, generation, command, kind?, address?, count?}` | 提交类型化只读查询，返回请求编号。 |
| `protocol_poll` | 只读协议查询 | `{device, generation, request}` | 只读取该客户端请求的匹配应答或状态。 |
| `automation_start_timer` | 运行设备自动化 | `{device, hex, every_ms, count, immediate?}` | 定时发送，10–60000 ms，1–100 次，总时长须小于 10 分钟。 |
| `automation_run_sequence` | 运行设备自动化 | `{device, steps}` | 最多 32 步：`{kind:"send",hex}`、`{kind:"wait",ms}` 或 `{kind:"expect",mode,pattern,timeout_ms}`。 |
| `automation_start_reply` | 运行设备自动化 | `{device, rules, duration_ms}` | 只匹配授权 RX；最多 8 条 `{mode,pattern,hex,limit,cooldown_ms?,delay_ms?}`，最长 10 分钟。 |
| `automation_status` | 运行设备自动化 | `{device, run}` | 查询原设备上本客户端的运行状态、已写和匹配计数。 |
| `automation_stop` | 运行设备自动化 | `{device, run}` | 停止该运行；已经交给传输层的写入仍可能完成。 |
| `devices_list` | 任一设备能力 | `{}` | `devices`：当前客户端的在线授权列表，含 `device`、`name`、`transport`、`status`、`owned`。 |
| `connection_profiles` | 管理连接 | `{}` | `profiles`：含 `profile`、`name`、`transport`、`status`（`available`、`connecting`、`connected`）、`device`（编号或 null）。 |
| `connection_open` | 管理连接 | `{profile}` | 返回 `status: "connecting"`，或已连接的设备编号。 |
| `connection_poll` | 管理连接 | `{profile}` | 返回 `status: "connecting"`，或 `status: "connected"` 与 `device`。 |
| `connection_close` | 管理连接 | `{profile}` | 取消等待中的连接或关闭该客户端自行打开的连接，返回 `status: "disconnected"`。 |
| `uart_status`、`tcp_status` | 接收与状态 | `{device?}` | 在线数据流的 `rx_bytes` 与 `tx_bytes`。 |
| `ble_status`、`mqtt_status` | 接收与状态 | `{device?}` | 授权接收路由的 `cached_bytes`。 |
| `uart_read`、`tcp_read` | 接收与状态 | `{device?}` | `hex`：授权后最近最多 2,048 字节；读取不清空。 |
| `ble_read`、`mqtt_read` | 接收与状态 | `{device?}` | `hex`：最近一个匹配的完整包，最多 2,048 字节，或空字符串；超长包不返回，不截断。 |
| `uart_send`、`tcp_send`、`ble_send` | 发送数据 | `{hex, device?}` | 返回 `queued` 请求编号。使用 2–4,096 个十六进制字符，长度为偶数，不加空格或前缀。 |
| `uart_get_lines` | 串口线路控制 | `{device?}` | 返回 `queued` 请求编号，轮询取得 CTS、DSR、DCD、RI。 |
| `uart_set_line` | 串口线路控制 | `{line, level, device?}` | 返回 `queued` 请求编号。`line` 为 `"dtr"` 或 `"rts"`，`level` 为布尔值。 |
| `uart_poll` | 发送数据或串口线路控制 | `{id, device?}` | `status` 为 `pending`、`completed` 或 `failed`；`lines` 为 null 或含 `cts`、`dsr`、`dcd`、`ri` 的对象。 |
| `mqtt_send` | 发送数据 | `{hex, device?, qos?, retain?}` | 发布到已配置的精确 TX 主题；显式高级参数仅用于客户端自己打开的连接。 |
| `tcp_poll`、`ble_poll`、`mqtt_poll` | 发送数据 | `{id, device?}` | 同样的回执格式，`lines: null`。 |

成功结果的 JSON 位于 MCP 的 `content` 文本项内；失败返回 `isError` 与原因文本。用原客户端、原设备和非负整数请求编号轮询；回执 30 秒过期，每路最多保留 32 项。完成回执只说明本地操作完成，不代表对端设备已执行。

### RTT 已连接会话

在客户端权限中启用 **访问已连接的 RTT**，并按需开启读取或发送权限。先在 Janus 的 RTT 页打开 J-Link 本机桥接或 USB 直连，再调用下列工具；MCP 不扫描或接管物理探针，不替用户开启、关闭或重绑定该会话。

| 工具 | 参数 | 结果 |
| --- | --- | --- |
| `rtt_discover` | `{}` | Janus 已打开的本机 RTT 会话与下行是否可写。 |
| `rtt_attach` | `{session}` | 返回本客户端的 `device` 句柄，不重新连接。 |
| `rtt_status` | `{device}` | 字节计数。 |
| `rtt_read` | `{device}` | 授权后主 Up 通道的最近字节，HEX 格式。 |
| `rtt_send` | `{device, hex}` | 向已选 Down 通道排队写入，只读会话不写入。 |
| `rtt_poll` | `{device, id}` | 查询刚才写请求的处理结果，不代表固件 ACK。 |

额外 Up 监看通道不进入 MCP 主通道缓存。关闭会话或撤销 RTT 权限会使设备句柄失效；普通 TCP 权限不会自动授予 RTT。

### MQTT 高级能力

- `mqtt_open` 可用 `subscription: {"qos":1}` 为精确 `rx_topic` 设置 MQTT 3.1.1 或 5 的订阅 QoS。MQTT 5 另支持 `identifier`（1–268435455）、`no_local`、`retain_as_published`、`retain_handling`（`always`、`new_only`、`never`）、最多 16 个有序的 `user_properties`（`{"name":"key","value":"value"}`，每个字段最多 256 UTF-8 字节，可重名）。
- MQTT 5 可用 `subscription: {"shared_group":"workers","qos":1}` 和 `rx_topic:"sensor/in"` 创建共享订阅。Janus 向代理订阅 `$share/workers/sensor/in`，收包、协议解析和自动化仍使用精确主题 `sensor/in`。不支持通配符；共享订阅不能开启 `no_local`。Janus 创建独立的非恢复连接；使用保存的配置也不会复用界面客户端 ID 或会话。
- 客户端自己打开的连接上，`mqtt_send` 支持 `qos:0|1|2` 与 `retain:true|false`。默认仍为 QoS 0、不保留。QoS 0 的 `mqtt_poll` 仅表示本地发送完成，QoS 1/2 则等待 PUBACK/PUBCOMP，不代表订阅端已处理消息。保留消息可能在连接关闭后仍存于代理。

- 不断开连接也可停收。对自己打开的设备调用 `mqtt_unsubscribe`，再用 `mqtt_subscription_status` 查询 `queued` 编号。Janus 立即清空接收缓存、解除协议绑定并停止依赖接收的自动化。代理拒绝时，本地保持停收，必须重试取消成功后才可恢复。`mqtt_subscribe` 只重新订阅原过滤器和参数，确认 SUBACK 后恢复接收，不恢复旧消息、解析器或自动化。更改主题或参数须新建连接。

### 协议绑定

协议工具只作用于客户端自己打开的串口、TCP/RFC 2217、BLE 或 MQTT。不会接管界面绑定的解析器，也不回放绑定前的接收。BLE 使用连接时选定的收发特征。需同时启用「绑定与读取协议」和「读取主动连接」；字节流的类型化查询还需启用「发送只读协议查询」和「向主动连接发送」。

MQTT 调用 `protocol_bind` 时必须填写该设备已收到 SUBACK 的精确 RX `topic`。例如以 `json-lines` 解析 `sensor/in`，传 `{"device":1,"topic":"sensor/in","protocol":"json-lines","rule":{"pointer":"/temperature","channel":"temperature"}}`。每条消息独立解析，文本不要求尾部换行，二进制仍须包含完整协议帧。超过 2 KiB 的消息计入 `oversized`，不截断解析。每个主题句柄独立保留最近 24 条解析记录；不会自动订阅其他主题、拼接跨消息数据，或通过 MQTT 执行 GH 类型化查询。

JSON Lines 的规则填写 pointer（JSON Pointer）和 channel。分割符或正则规则的字段填写 index/name，可选 text=true。分割列从 0 开始，正则捕获组从 1 开始。波形正则填写 pattern，二进制波形填写 layout 和 sync。读数或查询须传入绑定返回的 generation；游标失效时用 oldest_after 明确选择继续位置。命令从 protocol_commands 获取，当前只支持 GH3220 版本、状态和寄存器查询及 GH RPC 链路、寄存器查询，不含寄存器写入、启停或 OTA。发送完成不代表设备已应答。

## 路由与连接边界

- **串口**：授权现有数据流，或批准一个本机连接配置。DTR/RTS 可能影响硬件，只在需要时开启高级权限。
- **TCP**：用 tcp_open 或 rfc2217_open 主动连接，再用 tcp_* 收发；不开放远端串口线路控制和监听器管理。
- **BLE（Windows）**：可授权现有连接的确切 RX/TX 特征路径，也可从 Janus 的发现缓存批准连接配置。先在 Janus 扫描并明确选择 RX 和 TX 特征 UUID。批准时锁定原生设备身份和所选 UUID；连接时解析完整的服务与特征路径，支持有响应写入时优先采用，否则使用无响应写入。接收只返回授权 RX 路径最近的完整包。MCP 不会主动扫描。
- **MQTT**：借用会话按确认过的精确 RX/TX 收发，只支持 QoS 0、不保留。客户端自己打开的连接支持上述高级能力。更改订阅过滤器需新建连接。
- 每个客户端最多持有八个活动句柄；打开请求最多 15 秒，自建连接最长 24 小时。通过连接配置关闭时，不影响在 Janus 手动打开的会话。
- 当前目录没有协议绑定、解码或命令、自动化、图表、产测和 OTA 工具，也不开放通用系统命令、任意文件或任意目标。

## 本机验证与排障

使用本机 TCP 回显服务或明确授权的虚拟串口对，不用生产设备。选择「联调」，批准相应配置；依次调用 `connection_profiles`、`connection_open` 和 `connection_poll`。将实际返回的设备编号代入 `tcp_send`，发送如 `{"device":1,"hex":"50494e47"}` 的测试载荷（把 1 替换成实际编号）。轮询回执，再调用 `tcp_read` 检查回显。最后按原配置编号关闭。

| 表现 | 处理 |
| --- | --- |
| 连接被拒绝 | 打开 Janus 并启动本机 MCP，核对客户端使用上述精确回环地址。 |
| 请求未授权 | 打开 Janus 窗口确认首次信任或续期，再重试。首次邀请未批准且超过两分钟需重新生成；已信任的 Token 只要未撤销，就可用原 Token 续期。 |
| 没有工具或工具不存在 | 检查权限等级和开关，刷新客户端工具列表。 |
| 设备或配置未授权、编号失效 | 核对当前客户端的授权并重新获取编号，在调用时传入正确编号。 |
| 找不到请求或没有数据 | 用同一客户端、设备及时轮询，并检查授权后是否有数据进入确切路由。 |
| 连接超时或失败 | 在 15 秒内轮询，并检查端点是否可用、端口是否被占用和本地批准的连接配置。 |
