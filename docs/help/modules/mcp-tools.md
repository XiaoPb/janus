# Janus MCP 工具参考

## 访问与权限等级

驻留 Streamable HTTP 端点实际实现 MCP 2025-11-25。合法的不同初始化版本提议可以收到实际支持版本的反提议，客户端接受后方可使用；初始化之后显式 MCP-Protocol-Version 请求头须匹配协商版本，缺失请求头仅根据已识别会话推断。非法/不匹配版本及未认证/他人会话拒绝。现有 stdio 适配器另有实际实现的现代 2026-07-28 路径，legacy 路径仍受原有显式配置及授权限制。不扩大工具或设备权限。串口打开工具接受非零无符号 32 位波特率（1–4294967295），实际驱动/对端支持及匹配应答/回读决定成功。

在 Janus 桌面应用的「设置 → MCP」开启本机监听。初次使用默认关闭，重启后恢复上次的开关状态；使用 Streamable HTTP 地址 `http://127.0.0.1:37387/mcp`，不是 stdio。监听器拒绝外部网络及浏览器请求。Janus 只在本机用户配置目录保存 Token 摘要、信任日期和权限设置，不保存设备会话或 MCP 使用的 MQTT 登录凭据。客户端可能把工具结果传给其模型服务，只应授权允许分享的数据。

| 等级 | 能力 |
| --- | --- |
| 仅信任（启动默认） | 可配对客户端，不开放设备工具。 |
| 只读 | 列出已授权设备，查询状态并读取接收数据；不主动发现或打开连接。 |
| 联调 | 在只读基础上允许发送数据、管理连接，仍受客户端能力限制。 |
| 高级 | 在联调基础上允许读取 UART 调制解调器输入、设置 DTR/RTS。 |
| 自定义 | 分别设置功能开关，工具列表按启用能力呈现。 |

等级本身不授予设备。在 Janus 中选中已信任的客户端，再分别开启所需的主动发现、连接和数据收发能力。降级或撤销后拒绝后续调用，已经交给设备的命令无法撤回。调整等级后，刷新工具列表或重新连接客户端。

## 添加 AI 客户端

状态卡显示已信任的客户端数量。复制指令和复制地址不含令牌；点击 Codex、Claude Code 或 VS Code，则立即为该份配置签发新令牌，填入认证请求头并复制到本机剪贴板，无需再点「生成并复制客户端令牌」。每次点击都会生成独立邀请，不撤销已信任的客户端。

1. 启用 MCP，选择访问等级，点击所需客户端按钮。把复制结果合并到客户端的本机个人配置，不要覆盖其他服务器，也不要保留同一 Janus 条目的旧认证字段。
2. 在两分钟内启动或重载客户端并在 Janus 批准首次信任，然后重连。超时就重新复制并替换配置中的旧邀请。选择客户端，只开启需要的能力。
3. 配置含明文令牌，不要粘贴到对话、命令行、日志或共享配置，也不要提交到仓库。单独生成令牌用于手动配置；复制指令仍使用不含令牌的设置说明。
4. 已信任的 Token 在重启后仍可使用。从上次批准起满 15 天后，下一次访问会暂停，直到你在 Janus 窗口确认续期。确认后原 Token 和权限再生效 15 天；拒绝不会续期。确认后请让客户端重试或重连。 信任到期或主动撤销时，即使客户端静默或 Janus 收入托盘，已启动的自动化也停止提交新设备写入；已入队写入仍可完成，不关闭其他客户端或手动连接的会话。续期不会自动恢复旧自动化任务。
5. 关闭 MCP 只暂停访问，不删除信任。使用「撤销此客户端令牌」或「撤销所有客户端令牌」可使对应的旧 Token 永久失效。Windows 收入托盘后仍会监听，首次确认或续期时请恢复窗口。重启不自动重连设备。

| 客户端 | 合并配置的位置 |
| --- | --- |
| Codex | 本机个人 TOML 的 `[mcp_servers.janus]`，通过 `http_headers.Authorization` 发送令牌。 |
| Claude Code | 本机个人 MCP JSON 的 `mcpServers.janus`，通过 `headers.Authorization` 发送令牌。 |
| VS Code | 用户级 MCP JSON 的 `servers.janus`，通过 `headers.Authorization` 发送令牌。 |

![本机 MCP 设置](../images/mcp.jpg)

*在本机 MCP 设置页选择访问等级后再连接客户端，不要分享邀请中的令牌。*

## MCP 协议会话生命周期

每个已信任客户端最多持有八个 MCP 协议会话，监听器全局最多 32 个。这些会话与下文的设备句柄分别计数；单个会话闲置 30 分钟后过期。正常退出时，支持的客户端可向 `/mcp` 发送无请求体的 HTTP `DELETE`，携带本客户端的 Bearer 认证及初始化时返回的 `Mcp-Session-Id`，主动释放会话。成功返回 HTTP 204；会话不存在、过期或属于其他客户端时返回 404；认证失效时返回 401。初始化返回 429 表示客户端或监听器会话已达上限，请释放未用会话或等待闲置过期后再试。结束协议会话不关闭设备、不撤销其所属客户端租约，也不撤销 Token。自建设备用 `connection_close` 关闭，Token 撤销在 Janus 设置中操作。

## 主动发现与连接

在已信任的客户端下开启「主动发现与连接」。仍需开启全局的「管理连接」。发现、打开、主动连接的收发与线路控制、协议绑定、协议查询、自动化及已连接 RTT 访问分别授权，无需逐台勾选设备。设置页不再逐设备勾选授权；客户端用已开启的能力建立连接。RFC 2217 使用 TCP 开关，只接受 IP 地址或 localhost。

- 串口：发现本机端口，指定其中一个端口，按需传入连接参数，默认 115200、8N1。
- BLE：使用可用的原生适配器扫描并查询结果。MCP 的 GATT 查询和主动连接目前仅支持 Windows（macOS/Linux 无设备占用安全检查，操作会被拒绝）。查询不会订阅或写入。连接可填写两项精确的 RX/TX 特征 UUID；只填一项时，另一项必须能在同一服务内唯一确定；两项留空时须能明确解析默认通道对。扫描结果有效期为 60 秒，特征查询结果只读取一次。
- TCP/RFC 2217/MQTT：默认允许本机和私有地址；公网另有独立开关。域名解析后只拨号到允许的地址，TLS 仍验证原域名。公网 MQTT 必须使用 TLS/WSS。TCP/WS 可填写 Broker 和可选 WebSocket 路径，TLS/WSS 使用本地保存的唯一配置及 CA。至少设置一个精确 RX 或 TX 主题，并开启对应的主动连接权限；有 RX 时，收到 SUBACK 才返回设备句柄。
- MQTT 若需认证：在 MQTT 页选中已保存的 TLS/WSS 配置，填写脱敏凭据；在该 MCP 客户端下点「授权当前 MQTT 凭据」。调用 mqtt_open 时传 profile_name 和 authenticated=true。凭据只留在 Janus 内存，绑定该配置，不通过 MCP 返回；撤销凭据会关闭使用它的连接。
- 主动连接返回 `profile`，使用 `connection_poll` 获取设备句柄，再调用原有收发工具；`connection_close` 使用原配置句柄（不是设备句柄）可断开。当前设置页采用直接能力开关，不逐设备勾选。`connection_profiles` 列出已建立或等待中的配置；`connection_open` 保留兼容，可报告现有打开状态，但新建主动连接应调用对应传输类型的打开工具。撤销能力只回收相关客户端自建连接，已送出的数据无法撤回；Agent 创建的配置不保存。

## 工具与参数

参数是 JSON 对象，不接受未列出的字段。`device` 是 `devices_list` 返回的正整数；只有参数表中标为 `device?` 的工具，在客户端恰有一个授权路由时才可省略；表中未带 `?` 的 `device` 必须传入。`profile` 是主动打开工具或 `connection_profiles` 返回的正整数，不是设备编号。编号仅当前客户端可用；撤销、重新授权或设备重连后旧编号失效。调用的工具前缀必须与设备的传输类型一致。

| 工具 | 所需能力 | 参数 | 返回内容 |
| --- | --- | --- | --- |
| `uart_discover` | 串口发现 | `{}` | 本机端口名、厂商和产品。 |
| `uart_open` | 打开串口 | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | 连接中的配置句柄。 |
| `ble_scan` | 扫描 BLE | `{seconds?}` | 扫描句柄，1–20 秒。 |
| `ble_scan_results` | 扫描 BLE | `{scan}` | 状态或设备句柄、名称、可用的 MAC 和 RSSI。 |
| `ble_inspect` | 连接 BLE | `{scan, peer}` | GATT 查询句柄。 |
| `ble_inspect_result` | 连接 BLE | `{inspection}` | 服务、特征 UUID 和属性。 |
| `ble_open` | 连接 BLE | `{scan, peer, rx_uuid?, tx_uuid?}` | 连接中的配置句柄。 |
| `ble_characteristics` | 连接 BLE | `{device}` | 当前自建 BLE 连接的特征。 |
| `tcp_open` | 连接 TCP | `{host, port}` | 连接中的配置句柄。 |
| `rfc2217_open` | 连接 TCP | `{host, port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | 连接中的 RFC 2217 客户端配置（用 tcp_* 收发）。 |
| `udp_open` | UDP 独立授权 + 管理连接 | `{mode, bind, peer?}` | 返回待连接 `profile`；固定目标模式需指定 peer。 |
| `udp_status` | UDP 独立授权 + 读取 | `{device}` | 当前实际本地绑定和会话状态。 |
| `udp_read` | UDP 独立授权 + 读取 | `{device}` | 一条完整数据报、来源、时间、长度及显式溢出信息；无包为 null。 |
| `udp_send` | UDP 独立授权 + 发送 | `{device, hex}` | 向冻结 peer 发送一条（含零字节）数据报；返回待确认请求 ID。 |
| `udp_poll` | UDP 独立授权 + 发送 | `{device, id}` | 查询该写入的本机传输结果，不代表远端已接收。 |
| `modbus_rtu_open` | Modbus 只读独立授权 + 管理连接 | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | 新建专用 RTU 会话配置。 |
| `modbus_tcp_open` | Modbus 只读独立授权 + 管理连接 | `{host, port}` | 新建专用 TCP 会话配置。 |
| `modbus_read` | Modbus 只读独立授权 + 读取及发送 | `{device, unit, function, address, quantity, timeout_ms?}` | 提交单次 FC01–04 查询，返回待确认请求 ID。 |
| `modbus_status` | Modbus 只读独立授权 + 读取及发送 | `{device, request_id}` | 同一请求的终态/匹配布尔值、无符号寄存器或异常码。 |
| `modbus_rtu_write_open` | Modbus 写入独立授权 + 管理连接 + 收发 | `{port, baud_rate?, data_bits?, parity?, stop_bits?, flow_control?}` | 建立可写专用 RTU 配置。 |
| `modbus_tcp_write_open` | Modbus 写入独立授权 + 管理连接 + 收发 | `{host, port}` | 建立可写专用 TCP 配置。 |
| `modbus_prepare_write` | Modbus 写入独立授权 + 管理连接 + 收发 | `{device, unit, function, address, values, timeout_ms?}` | 准备不可变写入票据，等待本机确认。 |
| `modbus_write_status` | Modbus 写入独立授权 + 管理连接 + 收发 | `{device, ticket}` | 查询该票据及实际匹配状态。 |
| `modbus_cancel_write` | Modbus 写入独立授权 + 管理连接 + 收发 | `{device, ticket}` | 取消尚未提交的票据。 |
| `modbus_simulator_start` | Modbus 模拟器独立授权 + 管理连接 | `{unit?, table_size?, port?}` | 启动本机回环内存模拟器，返回句柄。 |
| `modbus_simulator_status` | Modbus 模拟器独立授权 + 管理连接 | `{simulator}` | 查询当前所属模拟器。 |
| `modbus_simulator_page` | Modbus 模拟器独立授权 + 管理连接 | `{simulator, table, start, count}` | 按页读取内存表。 |
| `modbus_simulator_set_local` | Modbus 模拟器独立授权 + 管理连接 | `{simulator, table, address, value}` | 修改单个内存单元，不发送设备命令。 |
| `modbus_simulator_stop` | Modbus 模拟器独立授权 + 管理连接 | `{simulator}` | 停止自己的模拟器。 |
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
| `connection_profiles` | 管理连接 | `{}` | 客户端自行打开的配置 `profiles`：含 `profile`、`name`、`transport`、`status`（`available`、`connecting`、`connected`）、`device`（编号或 null）。 |
| `connection_open` | 管理连接 | `{profile}` | 兼容工具可查询现有打开状态；当前设置页不再逐个批准连接配置，新建主动连接使用对应传输类型的打开工具。返回 `status: "connecting"`，或已连接的设备编号。 |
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

`flow_control` 可选 `none`（默认）、`xon_xoff`、`rts_cts`。新连接的确认参数包含流控，未知值拒绝；不改变客户端授权等级，RFC 2217 仍仅在已有 TCP 权限范围内。RTS/CTS 自动管理 RTS。

成功结果的 JSON 位于 MCP 的 `content` 文本项内；失败返回 `isError` 与原因文本。用原客户端、原设备和非负整数请求编号轮询；回执 30 秒过期，每路最多保留 32 项。完成回执只说明本地操作完成，不代表对端设备已执行。

### RTT 已连接会话

启用全局「管理连接」和客户端权限中的 **访问已连接的 RTT**。按需开启全局接收或发送权限及对应的客户端「读取主动连接」或「向主动连接发送」。先在 Janus 的 RTT 页打开 J-Link 本机桥接或 USB 直连，再调用下列工具；MCP 不扫描或接管物理探针，不替用户开启、关闭或重绑定该会话。

| 工具 | 参数 | 结果 |
| --- | --- | --- |
| `rtt_discover` | `{}` | Janus 已打开的本机 RTT 会话与下行是否可写。 |
| `rtt_attach` | `{session}` | 返回本客户端的 `device` 句柄，不重新连接。 |
| `rtt_status` | `{device?}` | 字节计数。 |
| `rtt_read` | `{device?}` | 授权后主 Up 通道的最近字节，HEX 格式。 |
| `rtt_send` | `{device?, hex}` | 向已选 Down 通道排队写入，只读会话不写入。 |
| `rtt_poll` | `{device?, id}` | 查询刚才写请求的处理结果，不代表固件 ACK。 |

额外 Up 监看通道不进入 MCP 主通道缓存。关闭会话或撤销 RTT 权限会使设备句柄失效；普通 TCP 权限不会自动授予 RTT。

### MQTT 高级能力

- `mqtt_open` 可用 `subscription: {"qos":1}` 为精确 `rx_topic` 设置 MQTT 3.1.1 或 5 的订阅 QoS。MQTT 5 另支持 `identifier`（1–268435455）、`no_local`、`retain_as_published`、`retain_handling`（`always`、`new_only`、`never`）、最多 16 个有序的 `user_properties`（`{"name":"key","value":"value"}`，每个字段最多 256 UTF-8 字节，可重名）。
- MQTT 5 可用 `subscription: {"shared_group":"workers","qos":1}` 和 `rx_topic:"sensor/in"` 创建共享订阅。Janus 向代理订阅 `$share/workers/sensor/in`，收包、协议解析和自动化仍使用精确主题 `sensor/in`。不支持通配符；共享订阅不能开启 `no_local`。Janus 创建独立的非恢复连接；使用保存的配置也不会复用界面客户端 ID 或会话。
- 客户端自己打开的连接上，`mqtt_send` 支持 `qos:0|1|2` 与 `retain:true|false`。默认仍为 QoS 0、不保留。QoS 0 的 `mqtt_poll` 仅表示本地发送完成，QoS 1/2 则等待 PUBACK/PUBCOMP，不代表订阅端已处理消息。保留消息可能在连接关闭后仍存于代理。

- 不断开连接也可停收。对自己打开的设备调用 `mqtt_unsubscribe`，再用 `mqtt_subscription_status` 查询 `queued` 编号。Janus 立即清空接收缓存、解除协议绑定并停止依赖接收的自动化。代理拒绝时，本地保持停收，必须重试取消成功后才可恢复。`mqtt_subscribe` 只重新订阅原过滤器和参数，确认 SUBACK 后恢复接收，不恢复旧消息、解析器或自动化。更改主题或参数须新建连接。

### 协议绑定

协议工具只作用于客户端自己打开的串口、TCP/RFC 2217、BLE 或 MQTT。不会接管界面绑定的解析器，也不回放绑定前的接收。BLE 使用连接时选定的收发特征。需同时启用「绑定与读取协议」和「读取主动连接」；字节流的类型化查询还需启用「发送只读协议查询」和「向主动连接发送」。

**原生帧协议边界：** 应用设备协议页可接收 `native-frame`（COBS/SLIP 的 MessagePack、TLV 或 JSON，以及 LF/CRLF 多字段 JSON），但当前 MCP `protocol_catalog` 不列出该解析器，`protocol_bind` 不接受其规则；请勿将其他协议的配置结构套用为替代绑定。仪表盘布局及组件编辑也不是 MCP 已实现的独立工具。

MQTT 调用 `protocol_bind` 时必须填写该设备已收到 SUBACK 的精确 RX `topic`。例如以 `json-lines` 解析 `sensor/in`，传 `{"device":1,"topic":"sensor/in","protocol":"json-lines","rule":{"pointer":"/temperature","channel":"temperature"}}`。每条消息独立解析，文本不要求尾部换行，二进制仍须包含完整协议帧。超过 2 KiB 的消息计入 `oversized`，不截断解析。每个主题句柄独立保留最近 24 条解析记录；不会自动订阅其他主题、拼接跨消息数据，或通过 MQTT 执行 GH 类型化查询。

JSON Lines 的规则填写 pointer（JSON Pointer）和 channel。分割符或正则规则的字段填写 index/name，可选 text=true。分割列从 0 开始，正则捕获组从 1 开始。波形正则填写 pattern，二进制波形填写 layout 和 sync。读数或查询须传入绑定返回的 generation；游标失效时用 oldest_after 明确选择继续位置。命令从 protocol_commands 获取，当前只支持 `gh3220.version`（可选 `kind`，默认 1）、`gh3220.max_len`、`gh3220.opened_func`、`gh3220.reg_read` 和 `gh3036.link_status`、`gh3036.reg_read`；寄存器读取必须提供 `address`，可选 `count`（1–16，默认 1）。不含寄存器写入、启停或 OTA。发送完成不代表设备已应答。

### 设备自动化

启用全局「管理连接」「发送数据」及客户端的「向主动连接发送」「运行设备自动化」。自动回复和序列的 `expect` 步骤同时需要全局接收权限、「读取主动连接」及有效的匹配接收路由。自动化仅运行在该客户端自己打开的可写连接上，不接管借用会话（含 RTT），也不替换正在运行的界面/Lua 任务。运行期限和作用范围有界：定时发送、序列遵守上表限制，回复持续时间为 100–600000 ms。回复匹配模式有 `text`、`hex`、`regex`；每条规则限制匹配数 1–100、冷却 100–60000 ms（默认 250 ms）、延迟 0–60000 ms（默认 0 ms）。撤销对应路由或释放连接会解除自动化租约，已提交的写入仍可能完成。

## 路由与连接边界

### UDP 专用连接与报文

UDP 不继承 TCP 权限。仅在全局自定义能力与当前可信客户端分别启用 UDP 独立能力后，配合已有管理连接、对应收发权限才能使用。旧版本授权及任意访问等级预设不会自动开启 UDP 或 Modbus。`udp_open` 选择 `mode:"fixed_peer"`（冻结数值地址 `peer`，仅收该精确来源）或 `mode:"loopback_receive"`（无 peer，仅本机回环监听与回环来源）。`bind` 和 `peer` 使用带端口的数字地址，IPv6 用 `[::1]:0`；端口 0 仅用于分配本地端口。绑定需指定回环或允许的私有/ULA 地址，不允许通配监听、组播、广播、链路本地、映射地址；固定目标公网地址仍受独立公网授权。打开后按原 `profile` 调用 `connection_poll`，以返回 device 调用 `udp_status/read/send/poll`，关闭按原 `profile`。

`udp_read` 区分无报文与实际空数据报（长度 0、空 HEX）。包含来源与长度，不用最近来源替换固定目的。MCP 单报文发送上限 2048 字节、HEX 可为空；超过接收上限的报文以省略标记及实际长度/来源报告，不截成可误用的半包，积压溢出有显式计数。需要较大完整报文可使用本地 UI 或获准的 Lua。UDP 本机发送成功不代表对端收到、排序或去重；本机计数不是网络丢包率。

### Modbus 专用只读主站

全局自定义能力和当前可信客户端都需明确启用 Modbus 只读，以及原管理连接、读取和发送权限。独立 `modbus_rtu_open` / `modbus_tcp_open` 建立新会话，不能借用普通串口/TCP、现有 UI Modbus、其他客户端或历史连接。RTU 使用 8 位且无 XON/XOFF 的实际串口；TCP 使用原地址范围约束。按 `profile` 等待 `connection_poll`，用新 device 提交 `modbus_read`（FC01–04；unit 1–247、TCP 另可 255；零基地址；位 1–2000、寄存器 1–125；地址+数量不超 65536；timeout_ms 1–60000、默认1000）。用同一 `request_id` 查询 `modbus_status`，不要把 queued 当成功。匹配结果返回 bool、原始 u16 或标准异常码，不自动解释符号或端序。超时或不确定帧需关闭重连，无自动重试。

专用会话从打开即独占，通用原始发送、协议绑定和自动化不能操作它；旧 TCP/UART 权限也不授予新接口。切换能力、撤销或到期会结束相关客户端自建连接，其他客户端及手动连接不受影响，已提交字节不撤回。可写连接与模拟器管理需另行授权，见下节。

**软件回环示例**：先在本机 Modbus 模拟从站手动启动并配置已知寄存器，检查实际端口；`modbus_tcp_open({"host":"127.0.0.1","port":实际端口})` 后轮询 `connection_poll({"profile":返回编号})`。读取 `modbus_read({"device":返回设备编号,"unit":1,"function":3,"address":0,"quantity":1})` 返回 `{"queued":...}`。使用 `modbus_status({"device":同一编号,"request_id":queued编号})`；匹配回应的 `phase` 为 `matched`，`reply` 如 `{"registers":[4660]}`；布尔结果为 `{"bits":[true]}`，异常是 `{"exception":异常码}`。状态还包括 `transaction_id`、`elapsed_ms`、`reconnect_required`。最后按原 profile 关闭。示例端口和句柄是占位，必须使用实际返回值，不扫描其他设备。

UDP 同样只在隔离回环验证：`udp_open({"mode":"loopback_receive","bind":"127.0.0.1:0"})` 后取得实际 `local`，由受控软件对端发送空包或已知二进制；`udp_read` 返回 `packet`、累计 `overflow`、`oversized`。实际包字段是 `source`、`timestamp_unix_ms`、`length`、`omitted` 以及未省略时的 `hex`；零长度包的 hex 是空字符串，无包则 packet 为 null。固定对端模式的 `udp_send` 返回 `queued`，以 `udp_poll({"device":同一编号,"id":queued编号})` 查 `pending/completed/failed`。收到超时/撤权错误后不能保证旧已提交包未发送，避免自动重试。

### Modbus 专用写主站（本机逐次确认）

全局及当前客户端均需开启「Modbus 写入（逐次确认）」，配合管理连接、读取和发送权限。使用 `modbus_rtu_write_open` 或 `modbus_tcp_write_open` 新建可写专用连接，按返回的 profile 轮询。已有只读连接不可升级，旧授权不隐含写权限。`modbus_prepare_write` 准备单笔 FC5/6/15/16：`values` 为数组，FC5 一个布尔值、FC6 一个 u16、FC15 1–1968 个布尔值、FC16 1–123 个 u16。站号 1–247（TCP 另可 255），零基地址，地址+数量不超65536；超时1–60000ms，默认1000。

返回 `ticket` 与 `status: pending_local_confirmation`，尚未向设备发送。当前活动 Janus 主界面点击「查看」（Review），核对来源（MCP/Lua）、本机会话编号、实际目标（TCP 实际对端数字地址或串口端口）、RTU/TCP、站号、功能码、地址、数量、超时和全部原始值，选择「确认并发送一次」或「拒绝」。不可变票据30秒失效（授权或运行期限可更早），MCP/Lua 均不能自行确认。用原 device 与 ticket 查询 `modbus_write_status`：状态 `pending_local_confirmation`、`cancelled`、`failed` 或 `submitted`；存在实际匹配请求时另有 `matched`、`exception`、`queued`、`transmitted`、`timed_out`、`failed`、`cancelled`、`reconnect_required` 等 phase。精确结果已被后续事务覆盖或无法取得时为 `outcome_unknown`；同一会话的新票据可能替换旧票据。已提交或结果未知均不能证明设备状态。RTU FC5/6 回包可能与本地回显相同。取消只限尚未入队，结果不确定时不可自动重试。撤权、断线阻止后续未提交的写入，已入队字节不能撤回。

### 独立所有权的本机 Modbus TCP 模拟器

全局及当前客户端分别开启「Modbus 本地模拟器」，配合管理连接权限。模拟器为单个有界本机内存服务，不接管其他所有者或真实硬件。启动可选 `unit`（1–247，默认1）、`table_size`（1–4096，默认256）、`port`（0–65535，默认0由系统分配）；使用返回的 simulator 句柄和 endpoint。分页 `start` 为零基地址、`count` 为1–256且不得超出表长。`table` 支持 `coils`、`discrete_inputs`、`holding_registers`、`input_registers`；`set_local` 仅修改内存，位表使用布尔量，寄存器表整数0–65535。网络写默认关闭，只能由本机界面开启；仅回环监听、最多4个连接，不桥接设备。可明确停止；所有者授权到期、撤销时回收，不影响非本所有者的手动或自建会话。本机界面也可停止。模拟数据不保证持久化。

### 其他连接与统一限制

- **串口**：通过 `uart_discover` 和 `uart_open` 建立客户端自建数据流。DTR/RTS 可能影响硬件，只在需要时开启高级权限。
- **TCP**：用 `tcp_open` 或 `rfc2217_open` 主动连接，再用 `tcp_*` 收发；不开放远端串口线路控制和监听器管理。当前 MCP 设置不支持附加界面已开启的 TCP 会话或服务端对端。
- **BLE（原生扫描；查询及主动连接当前限 Windows）**：开启客户端的「扫描 BLE」和「连接 BLE」，调用 `ble_scan`、轮询 `ble_scan_results`，可选调用 `ble_inspect` / `ble_inspect_result` 查询 GATT，再用该客户端的扫描/设备编号调用 `ble_open`。填写精确 RX/TX 特征 UUID；省略一项时另一端必须能在同一服务内唯一确定。两项留空时须能明确解析默认通道对。连接时解析完整的服务与特征路径，支持有响应写入时优先采用，否则使用无响应写入。接收只返回所选 RX 路径最近的完整包。无需先在 Janus 界面扫描。
- **MQTT**：调用 `mqtt_open` 建立客户端自建连接，当前设置不支持附加界面已开启的 MQTT 连接。自建连接支持上述高级能力。更改订阅过滤器需新建连接。
- 每个客户端最多持有八个活动句柄；打开请求最多 15 秒，自建连接最长 24 小时。通过连接配置关闭时，不影响在 Janus 手动打开的会话。
- 当前工具支持前述权限与路由边界内的协议绑定、解码、列出的只读协议查询和有界设备自动化。本机 MCP 工具目录尚未开放图表、录制/回放、Lua 执行、产测和 OTA。不开放通用系统命令或任意文件操作；目标连接受启用能力与允许的网络范围限制。

## 本机验证与排障

使用本机 TCP 回显服务或明确授权的虚拟串口对，不用生产设备。选择「联调」，开启该客户端的「连接 TCP」「读取主动连接」「向主动连接发送」。调用 `tcp_open`（例如本机测试服务监听 20550 端口时传入 `{"host":"127.0.0.1","port":20550}`），再用返回的 `profile` 轮询 `connection_poll`。将实际返回的 `device` 代入 `tcp_send`，发送如 `{"device":1,"hex":"50494e47"}` 的测试载荷（把 1 替换成实际设备编号）。调用 `tcp_poll` 查询回执，再调用 `tcp_read` 检查回显。最后使用原 `profile` 调用 `connection_close`。可用 `connection_profiles` 列出本客户端现有或等待中的配置句柄。

| 表现 | 处理 |
| --- | --- |
| 连接被拒绝 | 打开 Janus 并启动本机 MCP，核对客户端使用上述精确回环地址。 |
| 请求未授权 | 打开 Janus 窗口确认首次信任或续期，再重试。首次邀请未批准且超过两分钟需重新生成；已信任的 Token 只要未撤销，就可用原 Token 续期。 |
| 初始化返回 HTTP 429 | 释放未用的 MCP 协议会话或等待闲置过期，不要反复初始化而不关闭旧会话。 |
| 没有工具或工具不存在 | 检查权限等级和开关，刷新客户端工具列表。 |
| 设备或配置未授权、编号失效 | 核对当前客户端的授权并重新获取编号，在调用时传入正确编号。 |
| 找不到请求或没有数据 | 用同一客户端、设备及时轮询，并检查授权后是否有数据进入确切路由。 |
| 连接超时或失败 | 在 15 秒内轮询，并检查端点是否可用、端口是否被占用、网络允许范围和客户端已启用的能力。 |

### 调用失败诊断

工具执行失败响应可包含附加的 `diagnostic_id`。高频相同类别的错误在短时间内复用编号，避免日志风暴；原工具失败消息和权限规则不变。应用日志不记录令牌、请求参数、设备地址或收发数据。参见[应用日志](settings.md#diagnose-an-error)。
