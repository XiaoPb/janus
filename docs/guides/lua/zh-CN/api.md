# Lua API 参考

[English](../en/api.md) · [Janus 帮助](../../../help/README.md) · [使用指南](README.md)

## 兼容 API（1.0 脚本）

以下函数均在 `janus` 命名空间。方括号表示可选参数。

| 函数 | 用法与返回 |
|---|---|
| `api_version()`、`context()` | API 字符串与当前运行上下文（读/写权限、编码、传输种类）。修改返回对象不会改变会话或权限。 |
| `param(name)`、`now_ms()`、`sleep(ms)` | 已提供的参数；未配置返回 nil；单调相对毫秒；暂停指定时长。 |
| `send(bytes)`、`send_hex(hex)` | 发送原始字符串或成对的十六进制字节，返回请求编号。两者不自动加行尾。 |
| `send_text(text[,eol])` | 使用有效的 Lua 文本编码，默认为 UTF-8；附加实际行尾字节。可用 Lua 字面量 `"\r\n"`；不要用 `"CRLF"`。 |
| `read(n[,ms])`、`read_line([ms])` | 精确读取 n 字节或读到 LF（返回含 LF）。等待默认 1000 ms，超时返回 nil 和原因。 |
| `read_available()`、`clear_rx()` | 不阻塞地取当前可用字节；清空脚本自己的缓冲，不清屏或清除设备收发记录。 |
| `expect(mode,pattern[,ms])` | `text` 为精确字节串，`hex` 将模式转换为字节。命中返回结果表，含 `bytes`（从缓冲开头到匹配结束）、`index` 和 `captures`；超时返回 nil。 |
| `expect_any(patterns[,ms])` | 比较一组原始字节串，按最早命中结束处决胜；同终点先列表项。返回 `index` 从 1 开始；当前无正则捕获。 |
| `encode(text,encoding)`、`decode(bytes,encoding)` | 支持 UTF-8、GBK、GB18030、Big5、Shift-JIS；不能转换则报错，不替换为问号。 |
| `to_hex(bytes)`、`from_hex(text)` | 原始字节和十六进制字符串互转；半字节输入不自动补零。 |
| `checksum(kind,bytes)`、`verify_checksum(kind,bytes,value)` | SUM8、XOR、CRC16/MODBUS 数值校验及比较。根据设备协议决定线上端序。 |
| `result(key,value)`、`log(level,text)` | 输出结构化标量结果及限定长度日志。结果支持 UTF-8 文本、整数、有限小数及布尔值；二进制数据请先转 HEX。 |
| `finish(ok[,code])` | 写入结果并结束脚本。 |

`send_command("selected")` 仅在界面明确选定命令时可用，不代表设备已经应答。实时协议帧使用 1.1 的设备/协议句柄；仍不提供 `on_rx`、`on_stop` 或直接绘图。

![Lua 编辑器与 API 文档入口](../../../help/images/lua.jpg)

*Lua 编辑器的帮助入口可直接访问 API 参考，并保持脚本执行与设备权限独立。*

## API 1.1：多设备、编码和协议

### 设备与权限

| 接口 | 用途 |
|---|---|
| `janus.device.current()` | 启动时选中的设备，旧的 `janus.send/read` 等只作用于这台设备。 |
| `janus.device.list([filter])`、`janus.device.find(selector)` | 查找本轮已经获准的在线会话，支持按实际类型筛选、按名字或 ID 精确查找；名字不唯一时报错。不自动扫描。 |
| `janus.device.attach(ref)`、`janus.device.aliases()` | 使用已授权在线会话；列出可主动连接的已授权别名。 |
| `janus.device.connect(alias[, opts])`、`dev:close()` | 使用冻结配置连接，`opts.timeout_ms` 可限制等待，默认 5000 ms。关闭已有会话句柄不会断开用户原有连接；脚本新开的会话由脚本关闭或退出后回收。连接被关闭或失败后，同轮不自动重开。 |
| `dev:info()`、`dev:status()`、`dev:get_encoding()`、`dev:set_encoding(name)` | 查看当前句柄和授权状态；指定句柄的文本编码，不改设备页。 |

每次运行最多八台设备，并保留一台启动设备。额外已连接设备在「联动设备」逐项选读写；多个 RX 路由时明确选择一条。主动连接只使用串口页配置、已保存的 TCP 客户端、蓝牙已有扫描结果、已保存的 MQTT 配置。BLE 和 MQTT 的主动连接需要读权限来启动所选 RX 路由，写权限另外授权。主动 BLE 当前仅 Windows：检查目标空闲，仍以操作系统实际占用为准。其他平台可附加通过 Janus 已建立的 BLE 会话。MQTT 必须显式填入精确 TX/RX 主题；订阅收到有效 SUBACK 才交付句柄。Lua 新开的 MQTT 连接使用独立临时 Client ID，不接管正常会话，不恢复旧会话/凭据。订阅完成之前抵达的消息不会从历史补读。打开新会话不会自动发送脚本以外的设备命令。

专用连接入口为 `janus.serial.open(alias[,opts])`、`janus.ble.connect(alias[,opts])`、`janus.tcp.connect(alias[,opts])` 和 `janus.mqtt.connect(alias[,opts])`；调用仍须命中界面本轮授权的别名，不接受脚本自填的网络地址或串口路径。 `janus.serial.list()` 仅返回已为本轮授权的串口会话，不触发扫描。通用入口 `janus.device.connect` 同样可用。

### 公共收发、编码与匹配

- `dev:send`、`dev:send_hex`、`dev:send_text(text[, eol[, encoding]])`、`dev:read`、`dev:read_available`、`dev:read_line`、`dev:expect`、`dev:expect_any`、`dev:clear_rx` 提供与旧公共接口对应的句柄操作。冻结的 `dev:send_command("selected")` 只可用于启动设备。
- `dev:read_until(delimiter[, opts])` 与 `dev:read_text([opts])` 支持 `timeout_ms`、`max_bytes`、`include_delimiter`。后者还可指定 `delimiter` 和 `encoding`；未指定分隔符按 LF 读取。TX/RX 均默认 UTF-8，单次指定 > 句柄指定 > 默认值，支持前文五种编码。HEX、原始字节和校验均不转码。
- `dev:rx_cursor()` 和 `janus.wait_any(cases[, timeout_ms])` 可等待多个设备的精确回包。每个条件为 `{device=dev, mode="text", pattern="ACK", after=cursor}`，返回命中条件的 `index`、`device` 和 `bytes`；只消费胜出设备的匹配。匹配窗口按字节计，不等同协议级自动应答。

### 串口、BLE、TCP 和 MQTT

- 串口：`dev:configure_serial({baud_rate=115200, data_bits=8, parity="none", stop_bits=1})` 仅适用于本轮主动建立并授予写权限的串口，波特率为非零 u32（1–4294967295），实际驱动支持并回读匹配才视为成功，不代表所有硬件支持全部速率。校验支持 `none`、`odd`、`even`，不可更换串口或改写用户配置。 可选 `flow_control="none" | "xon_xoff" | "rts_cts"`；省略保持当前已应用流控（旧四字段调用与返回格式兼容），显式 `none` 才关闭流控。RTS/CTS 下不可手动 RTS。
- BLE：`dev:services()` 返回当前会话已发现的服务、特征和通知/写入能力。发现列表不等同权限；`dev:write_char({service_uuid=...,characteristic_uuid=...}, bytes)` 只允许写入已授权 TX，读取服务需要读权限。默认或指定 `opts.mode="auto"` 使用会话已配置的响应模式，也可选 `with_response` 或 `without_response`。目标不支持指定模式时直接失败，不静默切换。`dev:next_notification({timeout_ms=...})` 读取授权 RX 的一条原始通知，返回 `bytes`、服务和特征 UUID、接收时间。
- BLE 主动读取：Windows 上，本轮通过授权别名新建并授予读权限的 BLE 会话，可用 `dev:read_char({service_uuid=..., characteristic_uuid=...}[, opts])` 读取已冻结、可读的 RX 特征。两个 UUID 均需完整，可带连字符。对不具备条件的路径返回拒绝或不支持；不允许改读其他特征、借用 Janus 已连接的设备或仅凭写权限读取。成功返回原始字节串，允许为空；`opts.timeout_ms` 接受 1–600000 的整数，默认 1000 毫秒；单次实际等待取请求值、15 秒和本轮剩余时间中的最短值。若上一笔超时的系统读取仍在收尾，下一次读取可能暂不可用。读取结果只返回给调用者，不作为通知、普通 RX、日志、协议输入或收发计数。
- BLE 动态通知：在自动化的「参数」中填写 `ble_notify_alias=ble:实际别名`、`ble_notify_service_uuid=完整服务UUID`、`ble_notify_characteristic_uuid=完整特征UUID`（每项一行），再为该别名勾选「读取」并启动。修改参数会清除授权。仅可用于本轮新开的、用户指定的额外通知特征；主 RX 不受影响，借用设备及其他路径没有权限。用 `dev:subscribe_notifications(path[,opts])` 订阅、`dev:next_secondary_notification(path[,opts])` 收一条原始字节（超时返回 nil）、`dev:unsubscribe_notifications(path)` 取消。三个接口使用同一完整 UUID 对象。超时整数 1–15000 毫秒，默认 1000；每轮每设备一个额外订阅，停止运行或断开即释放。额外通知不写入主协议、日志和计数。
- TCP 服务端：`janus.tcp.listen_aliases()` 列出本轮获准的保存监听配置。用 `janus.tcp.listen(alias[, opts])` 打开实际监听（默认等待 5000 ms），`listener:local_addr()` 返回绑定地址，`listener:accept({timeout_ms=...})` 默认等待 1000 ms，返回一个独立的 TCP 对端句柄，可用常规收发接口。调用 `listener:close()` 关闭监听只回收其对端；不会关闭操作员手动打开的服务。授权前核对监听 IP，能访问该地址的对端可能接入；它不是用户身份认证。
- MQTT：`dev:next_message({timeout_ms=...})` 读取授权主题的一条原始消息，保留空负载、主题、QoS、Retain 和接收时间。用 `dev:publish(topic, bytes[, opts])` 或 `dev:publish_text(topic, text[, opts])` 向授权 TX 主题发布。选项支持 `qos`、`retain`，文本还支持 `encoding`。QoS 1/2 等待正确的 broker 阶段完成，不代表设备业务应答。停止不会撤回已被传输层接受的发送。BLE/MQTT 如已通过原始接口读掉一条消息的一部分，不会把剩余字节误报为完整消息。
- MQTT 动态订阅：本轮主动建立、读权限已授权且不保留 Broker 会话状态的连接，可以用 `dev:unsubscribe(rx_topic[, opts])` 暂停原先已授权主题的接收，再用 `dev:subscribe(rx_topic[, opts])` 恢复。只允许冻结的精确 RX 主题，不允许通配符、共享订阅或更改借用会话。退订收到有效 UNSUBACK 才返回 `true`，并丢弃退订前尚未读出的 Lua RX、缓存帧和未拼完的协议帧，保留私有解析器配置；订阅收到有效 SUBACK 后返回实际授予的 QoS。订阅选项 `qos` 默认 0；两者的 `timeout_ms` 默认 1000，宿主单次等待最多 5000 ms 且不超过本轮剩余时间。Broker 拒绝不会改变已有订阅；已提交操作结果不明时关闭该运行自有连接，不把迟到的回执算成功。
#### API 1.2：专用 UDP 与 Modbus 只读

在 Lua 页面先选择启动设备，在「可主动连接」中分别配置并勾选专用 UDP 或 Modbus 只读目标。默认不授权；配置以界面显示的别名冻结，不会根据脚本、最近 RX 或其他会话改目标。专用会话不能用旧 `send/read`、协议绑定、命令库、设备控制或其他通用工具。脚本结束、关闭或出错回收新建会话；不关闭用户原有连接。旧 UART/BLE/TCP/MQTT 脚本照常使用，当前 API 1.3 Worker 与宿主需配套。

| 接口 | 用途 |
|---|---|
| `janus.udp.open(alias[, opts])` | 打开获准的冻结 UDP 别名。固定目标只接收该精确来源，也只能发往该 peer；无 peer 时仅本机回环监听、不可发送。默认等待 5000ms。 |
| `dev:udp_send(bytes[, format])` | 固定目的单数据报发送，format 为 `raw`（默认）或 `hex`，0–65507 字节，底层实际能力可能更小。返回本机传输确认字节数（0 有效），不代表远端收到。 |
| `dev:udp_read([timeout_ms])` | 等待一条完整报文（默认1000ms），返回含 `source` 与 `bytes` 的表。真实空包为 `bytes=""`，无包返回 nil/timeout，超限或溢出明确报错，不返回半包。 |
| `janus.modbus.connect(alias[, opts])` | 打开 UI 明确获准的 `modbus_tcp:` 或 `modbus_rtu:` 别名，新建专用连接；默认等待5000ms。 |
| `dev:modbus_read(unit, fn, address, quantity[, timeout_ms])` | 单次 FC01–04 查询，匹配终态才返回 `{kind="bits",values={...}}`、`{kind="registers",values={...}}` 或 `{kind="exception",code=...}`。默认1000ms，只读，无自动重试。 |

RTU 使用真实 8 数据位、无软件流控，TCP 与 UDP 的冻结目标只允许本机回环/私有/ULA 地址；本版 Lua 不新增公网目标权限。Modbus unit 1–247，TCP 另可 255；零基地址，总地址范围不能越过65535；FC1/2数量1–2000、FC3/4数量1–125，超时1–60000ms并受运行剩余期限限制。寄存器为原始 u16，不推断符号、浮点或端序；收到标准异常码不是有效读数据。发生超时或不确定帧时停止并重新授权新连接，不能自动重试或重绑。UDP 未实现广播、组播或自动回发。

#### API 1.3：逐笔确认的 Modbus 写入与本机模拟器

在「可主动连接」中另行配置 `modbus_tcp_write:` 或 `modbus_rtu_write:` 可写别名，并为该别名明确授予读取和写权限。旧只读别名仍不可写，普通设备写权限也不授予专用 Modbus 写入。TCP 仍限定本机/私有/ULA 地址。即使脚本获准，每笔设备写入仍需本机人工确认。

| API | 用法与返回 |
|---|---|
| `janus.modbus.connect(alias[, opts])` | 用已配置的精确可写别名，新建专用连接。 |
| `dev:modbus_prepare_write(unit, fn, address, values[, timeout_ms])` | 准备单次 FC5/6/15/16，返回票据编号，不是发送回执。 |
| `dev:modbus_write_status(ticket)` | 返回 `{phase=...}`，含 `pending`、`cancelled`、`failed`、`submitted`、`matched`、`exception`、`timed_out`、`outcome_unknown`。 |
| `dev:modbus_cancel_write(ticket)` | 取消尚未提交的票据，已入队不能撤回。 |
| `janus.modbus.simulator.start([unit[, size]])` | 独立授权后启动所属本机内存 TCP 模拟器，返回 endpoint 字符串；站号默认1（1–247）、表长默认256（1–4096）。 |
| `janus.modbus.simulator.status()` | 返回所属模拟器实际 endpoint 字符串。 |
| `janus.modbus.simulator.page(table, address, count)` | 返回表内1–256个内存值的列表。 |
| `janus.modbus.simulator.set_local(table, address, value)` | 修改一个所属内存单元，成功 true，不向设备发送。 |
| `janus.modbus.simulator.stop()` | 停止所属模拟器，成功 true。 |

FC5 `values` 填 `{true}` 或 `{false}`；FC6 一个 u16；FC15 1–1968个布尔值；FC16 1–123个 u16。站号、零基地址、地址加数量及超时范围同上。在 Janus 主界面点击检查入口，核对全部原始值和精确目标，确认并发送一次或拒绝。票据一次性、30秒内有效，运行或授权可更早失效；脚本不能自行批准。只能在运行期限内轮询，`submitted` 不等于 `matched`，RTU FC5/6 还可能匹配本地回显。结果不确定时不可自动重试。停止运行/撤权阻止未提交命令，已入队无法撤回。

模拟器独立授权，与读写别名分开；单个有界内存服务最多四个连接，不桥接实物。网络写默认关闭，仅本机界面可以更改。`table` 为 `coils`、`discrete_inputs`、`holding_registers`、`input_registers`；位表填布尔值，寄存器表整数0–65535，地址零基。明确停止或运行结束回收所属模拟器，不能接管手动或其他所有者的模拟器。旧脚本可继续使用配套 API 1.3 宿主/Worker，旧 Worker 二进制在传入脚本与授权前拒绝。

### 协议

- `janus.protocol.list([filter])`、`janus.protocol.current([dev])`、`janus.protocol.bind(dev, id[, opts])` 用于协议发现、查看当前绑定或创建本轮私有解析器。普通绑定不改设备 TAB 的协议配置。例外：本轮通过已授权的 `janus.ble.connect()` 新建、且拥有读权限的 BLE 会话，显式 `bind(dev, "gh-uprotocol")` 会将该会话从原始模式接入实际的 GH3220 命令和解析通道，只使用连接时选择的 RX/TX；不会改动手动连接，也不会重新订阅、发送命令、启动录制或写入配置。首次切换时丢弃 Lua 尚未读取的旧通知，不用它们拼接新协议帧。同协议重复绑定不会重置接收和命令状态；已有其他协议时不会覆盖。授权和设备代际均按本次运行固定；无编码器的协议不能发送帧。用 `proto:schema()`、`proto:commands([filter])` 查看参数与已可执行命令；`proto:configure(opts)` 只调整本轮私有解析器。
- `proto:send(command_id[, args[, opts]])`、`proto:request(command_id[, args[, opts]])` 复用当前已绑定的 GH 命令执行器与实际收发路由。只允许 schema 和宿主实际支持的命令；需要回包的用 `request`，不能把异步写入当作应答。协议超时、拒绝和不支持应分别处理。
- `proto:send_frame(frame[, opts])` 仅用于具备编码能力的协议；`proto:next_frame([opts])` 和 `dev:next_frame([opts])` 读取结构化上报、字段和存在时的 Frame ID；后者使用实际已绑定的解析器。用 `proto:close()` 释放 Lua 侧引用；自建 BLE 会话的实际绑定随 `dev:close()` 或运行结束一起释放。
- 仅在已有授权范围使用串口线路和流控接口，不能通过脚本扩展设备权限或改变已保存配置。使用设备页配置后可附加已支持的会话。协议命令与帧处理可能受传输、固件和实际协议限制。

代码内可调用 `janus.api_version()` 确认可用接口。1.3 应用与 1.3 Worker 必须成对更新；启动时先校验版本，再发送脚本与授权。旧的 Lua 源码仍可使用，旧 Worker 二进制不能与新宿主混装。

### UART 线路控制

脚本自行连接且获写权限的原生串口可调用 `dev:set_dtr(bool)`、`dev:set_rts(bool)`，收到驱动回执后返回 true。`dev:serial_line_status()` 另需读权限，返回布尔字段 `cts`、`dsr`、`dcd` 和 `ri`。改变线路电平可能导致设备重启。Lua 不提供保持型 Break。
