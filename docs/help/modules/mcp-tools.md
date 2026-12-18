# Janus MCP 工具参考

## 访问与权限等级

在 Janus 桌面应用的「设置 → MCP」开启本机监听。默认关闭；使用 Streamable HTTP 地址 `http://127.0.0.1:37387/mcp`，不是 stdio。监听器拒绝外部网络及浏览器请求。当前进程持有信任记录，重启后不会保留。客户端可能把工具结果传给其模型服务，只应授权允许分享的数据。

| 等级 | 能力 |
| --- | --- |
| 仅信任（启动默认） | 可配对客户端，不开放设备工具。 |
| 只读 | 列出已授权设备，查询状态并读取接收数据。 |
| 联调 | 在只读基础上允许发送数据、打开或关闭已批准连接配置。 |
| 高级 | 在联调基础上允许读取 UART 调制解调器输入、设置 DTR/RTS。 |
| 自定义 | 分别设置功能开关，工具列表按启用能力呈现。 |

等级本身不授予设备。在 Janus 中选中已信任的客户端，再授予具体连接、路由或配置。降级或撤销后拒绝后续调用，已经交给设备的命令无法撤回。调整等级后，刷新工具列表或重新连接客户端。

## 添加 AI 客户端

状态卡显示已信任的客户端数量，不是当前连接数或设备数。可复制交给 AI 的设置指令，也可以复制地址和模板手动配置。复制的文本不含真实令牌。

1. 启动监听，选择需要的等级，在 Janus 复制该客户端的配置模板。合并到现有配置，不要覆盖其他服务。
2. 生成专用客户端令牌。Codex 或 Claude Code 从客户端进程的 `JANUS_MCP_TOKEN` 环境变量读取；VS Code 使用密码式输入。不要把真实令牌发送到对话、写进仓库、共享配置、命令行参数或日志。邀请未批准时，两分钟后失效。
3. 重载或启动客户端。首次请求会被拒绝并弹出信任提示；在 Janus 确认后重连。然后在 Janus 选中对应客户端，只授予所需设备。
4. 可停止本机 MCP 或撤销全部令牌以结束访问，服务重启不保留信任。Windows 成功收起托盘后，已授权会话继续运行；邀请新客户端前恢复窗口。如果 Windows 无法注册托盘图标，Janus 保留可见窗口。

| 客户端 | 合并配置的位置 |
| --- | --- |
| Codex | Codex TOML 配置的 `[mcp_servers.janus]`，使用 `url` 与 `bearer_token_env_var`。 |
| Claude Code | MCP JSON 的 `mcpServers.janus`，设置 `type: "http"`，认证头引用环境变量。 |
| VS Code | MCP JSON 的 `servers.janus` 以及 `inputs` 中配套的密码式输入。 |

## 工具与参数

参数是 JSON 对象，不接受未列出的字段。`device` 是 `devices_list` 返回的正整数；仅当客户端恰有一个授权路由时可省略。`profile` 是 `connection_profiles` 返回的正整数，不是设备编号。编号仅当前客户端可用；撤销、重新授权或设备重连后旧编号失效。调用的工具前缀必须与设备的传输类型一致。

| 工具 | 所需能力 | 参数 | 返回内容 |
| --- | --- | --- | --- |
| `devices_list` | 任一设备能力 | `{}` | `devices`：当前客户端的在线授权列表，含 `device`、`name`、`transport`、`status`、`owned`。 |
| `connection_profiles` | 管理连接 | `{}` | `profiles`：含 `profile`、`name`、`transport`、`status`（`available`、`connecting`、`connected`）、`device`（编号或 null）。 |
| `connection_open` | 管理连接 | `{profile}` | 返回 `status: "connecting"`，或已连接的设备编号。 |
| `connection_poll` | 管理连接 | `{profile}` | 返回 `status: "connecting"`，或 `status: "connected"` 与 `device`。 |
| `connection_close` | 管理连接 | `{profile}` | 取消等待中的连接或关闭该客户端自行打开的连接，返回 `status: "disconnected"`。 |
| `uart_status`、`tcp_status` | 接收与状态 | `{device?}` | 在线数据流的 `rx_bytes` 与 `tx_bytes`。 |
| `ble_status`、`mqtt_status` | 接收与状态 | `{device?}` | 授权接收路由的 `cached_bytes`。 |
| `uart_read`、`tcp_read` | 接收与状态 | `{device?}` | `hex`：授权后最近最多 2,048 字节；读取不清空。 |
| `ble_read`、`mqtt_read` | 接收与状态 | `{device?}` | `hex`：最近一个匹配的完整包，最多 2,048 字节，或空字符串；超长包不返回，不截断。 |
| `uart_send`、`tcp_send`、`ble_send`、`mqtt_send` | 发送数据 | `{hex, device?}` | 返回 `queued` 请求编号。使用 2–4,096 个十六进制字符，长度为偶数，不加空格或前缀。 |
| `uart_get_lines` | 串口线路控制 | `{device?}` | 返回 `queued` 请求编号，轮询取得 CTS、DSR、DCD、RI。 |
| `uart_set_line` | 串口线路控制 | `{line, level, device?}` | 返回 `queued` 请求编号。`line` 为 `"dtr"` 或 `"rts"`，`level` 为布尔值。 |
| `uart_poll` | 发送数据或串口线路控制 | `{id, device?}` | `status` 为 `pending`、`completed` 或 `failed`；`lines` 为 null 或含 `cts`、`dsr`、`dcd`、`ri` 的对象。 |
| `tcp_poll`、`ble_poll`、`mqtt_poll` | 发送数据 | `{id, device?}` | 同样的回执格式，`lines: null`。 |

成功结果的 JSON 位于 MCP 的 `content` 文本项内；失败返回 `isError` 与原因文本。用原客户端、原设备和非负整数请求编号轮询；回执 30 秒过期，每路最多保留 32 项。完成回执只说明本地操作完成，不代表对端设备已执行。

## 路由与连接边界

- **串口**：授权现有数据流，或批准一个本机连接配置。DTR/RTS 可能影响硬件，只在需要时开启高级权限。
- **TCP**：可授权普通客户端、单个已接受对端或 RFC 2217 客户端数据流。授权对端不等于授权监听器或其他对端。普通 TCP 与 RFC 2217 客户端都可从批准配置主动打开。RFC 2217 先在 Janus 的 TCP/RFC 2217 页面填写草稿，再到 MCP 设置批准。通过 `tcp_*` 收发数据，不开放远端串口控制或服务端管理。
- **BLE（Windows）**：可授权现有连接的确切 RX/TX 特征路径，也可从 Janus 的发现缓存批准连接配置。先在 Janus 扫描并明确选择 RX 和 TX 特征 UUID。批准时锁定原生设备身份和所选 UUID；连接时解析完整的服务与特征路径，支持有响应写入时优先采用，否则使用无响应写入。接收只返回授权 RX 路径最近的完整包。MCP 不会主动扫描。
- **MQTT**：授予已确认的精确 RX 订阅及已配置的精确 TX 主题。发布用 QoS 0；不使用通配符、保留发布，不管理订阅或主动打开连接。
- 每个客户端最多八条在线授权和八个批准配置。批准串口、TCP 客户端、RFC 2217 客户端或 Windows BLE 配置时不会立即连接。等待连接最多 15 秒；客户端自有连接的授权最多 24 小时。按配置关闭只作用于客户端自行打开的会话，不会断开 Janus 手动连接。撤销配置、关闭连接管理或停止服务会回收对应连接。
- 当前目录没有协议绑定、解码或命令、自动化、图表、产测和 OTA 工具，也不开放通用系统命令、任意文件或任意目标。

## 本机验证与排障

使用本机 TCP 回显服务或明确授权的虚拟串口对，不用生产设备。选择「联调」，批准相应配置；依次调用 `connection_profiles`、`connection_open` 和 `connection_poll`。将实际返回的设备编号代入 `tcp_send`，发送如 `{"device":1,"hex":"50494e47"}` 的测试载荷（把 1 替换成实际编号）。轮询回执，再调用 `tcp_read` 检查回显。最后按原配置编号关闭。

| 表现 | 处理 |
| --- | --- |
| 连接被拒绝 | 打开 Janus 并启动本机 MCP，核对客户端使用上述精确回环地址。 |
| 首次请求未授权 | 在可见 Janus 窗口确认新客户端后重连。拒绝或令牌过期则重新生成邀请。 |
| 没有工具或工具不存在 | 检查权限等级和开关，刷新客户端工具列表。 |
| 设备或配置未授权、编号失效 | 核对当前客户端的授权并重新获取编号，在调用时传入正确编号。 |
| 找不到请求或没有数据 | 用同一客户端、设备及时轮询，并检查授权后是否有数据进入确切路由。 |
| 连接超时或失败 | 在 15 秒内轮询，并检查端点是否可用、端口是否被占用和本地批准的连接配置。 |
