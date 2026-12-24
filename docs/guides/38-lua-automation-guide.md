# Janus Lua 脚本使用手册

Lua 是「工具箱 → 自动化」的可选扩展。脚本适用于自己控制的设备和测试会话。定时发送、命令库、序列和自动回复不依赖 Lua。

## 从离线验证到实机

1. **检查脚本**：只编译源码，不执行。先确认语法和行号。
2. **离线预览**：在预览输入填 UTF-8 样本 RX，脚本的 TX 只进入内存预览，不写设备。先核对实际输出字节、超时分支和结果字段。
3. **设备运行**：手动选择一个已连接会话及其路由，按本次任务授予读或写权限，再启动。默认不授权。运行时只能使用启动前逐项授予的设备和路由。通过「可主动连接」授予的目标，可以按别名在脚本中连接；脚本不能输入任意端点或改用未经授权的 BLE 特征/MQTT 主题。已经交给传输层的写入不可撤回。

从编辑器手动运行草稿时无需先写入长期绑定；如已保存版本或命令有绑定，仍必须匹配所选设备和路由。快捷函数默认绑定启动时的设备和会话代际。通过句柄操作其他获准设备，不会改变默认设备。切换 Tab、分离窗口不改变目标。断连或停机不应让已取消的任务在重连后复活。

脚本库保存的是版本。给脚本命名后使用「保存版本」，再通过版本选择器回看。加载或修改源码、改变目标会话，以及发起一次运行，都会使之前的运行授权失效；下一次设备运行要重新选择权限。

![Lua 编辑器](../help/images/lua.jpg)

*先进行脚本检查及离线预览，再明确授权。*

## 脚本规则

- 写 UTF-8 文本源码，按 Lua 5.4 语法。每次运行开启独立 worker 和新的 VM，不继承上次脚本的全局变量。
- Lua 字符串是**字节串**。`#value` 是字节数；RX 可能含 `NUL`。将读到的字节当文本处理前，明确调用 `janus.decode`。要看原始字节，用 `janus.to_hex`。
- 不开放 `os`、`io`、`package`、`debug`、`require`、动态加载、协程、系统指令、任意文件和网络。基本运算及选定的 `math`、`table`、`string`、`utf8` 可用；不要假设标准 Lua 的模式、格式化和动态执行功能保留。
- 读取是消费操作：匹配消耗到命中末尾，之后缓冲留给下一次读取。同一个命中不会被下一次等答重新消费。使用长窗口前先明确协议边界；不要用脚本把不同设备的流拼接。
- 普通读取超时返回 `nil, "timeout"`，应显式处理。权限不足、无效参数和资源限制属于运行错误，不要把错误当设备有效应答。设备命令应使用协议自己的回包作为成功证据；返回发送请求编号不等于设备 ACK。
- 运行报告仅写必要的数值、文本和状态；不要写入凭据或无需保存的完整设备数据。

## 参数、命令与版本

参数面板每行一项，总量上限 16 KiB。空行忽略；同名键、空键或类型不匹配会阻止运行。没有写类型时按字符串处理，也可显式使用 `string`。

```text
marker=PONG
attempts:int=3
threshold:number=1.5
checked:bool=true
header:hex=00 FF
```

在 Lua 中用 `janus.param("attempts")` 取整数，`janus.param("header")` 取两个原始字节。用命令选择器明确选中一条已保存命令后，脚本可调用 `janus.send_command("selected")`，发送本轮冻结的命令字节。脚本不能按名称浏览整个命令库，也不能改变该命令的目标。选择的命令或参数有变化时，重新检查和授权。

导入只接受 UTF-8 `.lua` 文本，先载入草稿，不自动运行。导出只包含 Lua 源码，不包含参数、会话、选中命令、权限或历史。以版本选择器重新加载源码时，需要重新选择参数和命令。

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

## API 1.1：多设备、编码和协议

### 设备与权限

| 接口 | 用途 |
|---|---|
| `janus.device.current()` | 启动时选中的设备，旧的 `janus.send/read` 等只作用于这台设备。 |
| `janus.device.list([filter])`、`janus.device.find(selector)` | 查找本轮已经获准的在线会话，支持按实际类型筛选、按名字或 ID 精确查找；名字不唯一时报错。不自动扫描。 |
| `janus.device.attach(ref)`、`janus.device.aliases()` | 使用已授权在线会话；列出可主动连接的已授权别名。 |
| `janus.device.connect(alias[, opts])`、`dev:close()` | 使用冻结配置连接，`opts.timeout_ms` 可限制等待。关闭已有会话句柄不会断开用户原有连接；脚本新开的会话由脚本关闭或退出后回收。连接被关闭或失败后，同轮不自动重开。 |
| `dev:info()`、`dev:status()`、`dev:get_encoding()`、`dev:set_encoding(name)` | 查看当前句柄和授权状态；指定句柄的文本编码，不改设备页。 |

每次运行最多八台设备，并保留一台启动设备。额外已连接设备在「联动设备」逐项选读写；多个 RX 路由时明确选择一条。主动连接只使用串口页配置、已保存的 TCP 客户端、蓝牙已有扫描结果、已保存的 MQTT 配置。BLE 和 MQTT 的主动连接需要读权限来启动所选 RX 路由，写权限另外授权。主动 BLE 当前仅 Windows：检查目标空闲，仍以操作系统实际占用为准。其他平台可附加通过 Janus 已建立的 BLE 会话。MQTT 必须显式填入精确 TX/RX 主题；订阅收到有效 SUBACK 才交付句柄。Lua 新开的 MQTT 连接使用独立临时 Client ID，不接管正常会话，不恢复旧会话/凭据。订阅完成之前抵达的消息不会从历史补读。打开新会话不会自动发送脚本以外的设备命令。

专用连接入口为 `janus.serial.open(alias[,opts])`、`janus.ble.connect(alias[,opts])`、`janus.tcp.connect(alias[,opts])` 和 `janus.mqtt.connect(alias[,opts])`；调用仍须命中界面本轮授权的别名，不接受脚本自填的网络地址或串口路径。 `janus.serial.list()` 仅返回已为本轮授权的串口会话，不触发扫描。通用入口 `janus.device.connect` 同样可用。

### 公共收发、编码与匹配

- `dev:send`、`dev:send_hex`、`dev:send_text(text[, eol[, encoding]])`、`dev:read`、`dev:read_available`、`dev:read_line`、`dev:expect`、`dev:expect_any`、`dev:clear_rx` 提供与旧公共接口对应的句柄操作。冻结的 `send_command("selected")` 只可用于启动设备。
- `dev:read_until(delimiter[, opts])` 与 `dev:read_text([opts])` 支持 `timeout_ms`、`max_bytes`、`include_delimiter`。后者还可指定 `delimiter` 和 `encoding`；未指定分隔符按 LF 读取。TX/RX 均默认 UTF-8，单次指定 > 句柄指定 > 默认值，支持前文五种编码。HEX、原始字节和校验均不转码。
- `dev:rx_cursor()` 和 `janus.wait_any(cases[, timeout_ms])` 可等待多个设备的精确回包。每个条件为 `{device=dev, mode="text", pattern="ACK", after=cursor}`，返回命中条件的 `index`、`device` 和 `bytes`；只消费胜出设备的匹配。匹配窗口按字节计，不等同协议级自动应答。

### 传输和协议

- 串口：`dev:configure_serial({baud_rate=115200, data_bits=8, parity="none", stop_bits=1})` 仅适用于本轮主动建立并授予写权限的串口，参数以驱动读回确认才算成功。校验支持 `none`、`odd`、`even`，不可更换串口或改写用户配置。 可选 `flow_control="none" | "xon_xoff" | "rts_cts"`；省略保持当前已应用流控（旧四字段调用与返回格式兼容），显式 `none` 才关闭流控。RTS/CTS 下不可手动 RTS。
- BLE：`dev:services()` 返回当前会话已发现的服务、特征和通知/写入能力。发现列表不等同权限；`dev:write_char({service_uuid=...,characteristic_uuid=...}, bytes)` 只允许写入已授权 TX，默认使用会话已配置的响应模式，也可显式设 `opts.mode` 为 `with_response` 或 `without_response`。目标不支持指定模式时直接失败，不静默切换。`dev:next_notification({timeout_ms=...})` 读取授权 RX 的一条原始通知，返回 `bytes`、服务和特征 UUID、接收时间。
- BLE 主动读取：Windows 上，本轮通过授权别名新建并授予读权限的 BLE 会话，可用 `dev:read_char({service_uuid=..., characteristic_uuid=...}[, opts])` 读取已冻结、可读的 RX 特征。两个 UUID 均需完整，可带连字符。对不具备条件的路径返回拒绝或不支持；不允许改读其他特征、借用 Janus 已连接的设备或仅凭写权限读取。成功返回原始字节串，允许为空；`opts.timeout_ms` 接受 1–600000 的整数，默认 1000 毫秒；单次实际等待取请求值、15 秒和本轮剩余时间中的最短值。若上一笔超时的系统读取仍在收尾，下一次读取可能暂不可用。读取结果只返回给调用者，不作为通知、普通 RX、日志、协议输入或收发计数。
- TCP 服务端：`janus.tcp.listen_aliases()` 列出本轮获准的保存监听配置。用 `janus.tcp.listen(alias[, opts])` 打开实际监听，`listener:local_addr()` 返回绑定地址，`listener:accept({timeout_ms=...})` 返回一个独立的 TCP 对端句柄，可用常规收发接口。关闭监听只回收其对端；不会关闭操作员手动打开的服务。授权前核对监听 IP，能访问该地址的对端可能接入；它不是用户身份认证。
- MQTT：`dev:next_message({timeout_ms=...})` 读取授权主题的一条原始消息，保留空负载、主题、QoS、Retain 和接收时间。用 `dev:publish(topic, bytes[, opts])` 或 `dev:publish_text(topic, text[, opts])` 向授权 TX 主题发布。选项支持 `qos`、`retain`，文本还支持 `encoding`。QoS 1/2 等待正确的 broker 阶段完成，不代表设备业务应答。停止不会撤回已被传输层接受的发送。BLE/MQTT 如已通过原始接口读掉一条消息的一部分，不会把剩余字节误报为完整消息。
- MQTT 动态订阅：本轮主动建立、读权限已授权且不保留 Broker 会话状态的连接，可以用 `dev:unsubscribe(rx_topic[, opts])` 暂停原先已授权主题的接收，再用 `dev:subscribe(rx_topic[, opts])` 恢复。只允许冻结的精确 RX 主题，不允许通配符、共享订阅或更改借用会话。退订收到有效 UNSUBACK 才返回 `true`，并丢弃退订前尚未读出的 Lua RX、缓存帧和未拼完的协议帧，保留私有解析器配置；订阅收到有效 SUBACK 后返回实际授予的 QoS。订阅选项 `qos` 默认 0；两者的 `timeout_ms` 默认 1000，宿主单次等待最多 5000 ms 且不超过本轮剩余时间。Broker 拒绝不会改变已有订阅；已提交操作结果不明时关闭该运行自有连接，不把迟到的回执算成功。
- `janus.protocol.list([filter])`、`janus.protocol.current([dev])`、`janus.protocol.bind(dev, id[, opts])` 用于协议发现、查看当前绑定或创建本轮私有解析器。普通绑定不改设备 TAB 的协议配置。例外：本轮通过已授权的 `janus.ble.connect()` 新建、且拥有读权限的 BLE 会话，显式 `bind(dev, "gh-uprotocol")` 会将该会话从原始模式接入实际的 GH3220 命令和解析通道，只使用连接时选择的 RX/TX；不会改动手动连接，也不会重新订阅、发送命令、启动录制或写入配置。首次切换时丢弃 Lua 尚未读取的旧通知，不用它们拼接新协议帧。同协议重复绑定不会重置接收和命令状态；已有其他协议时不会覆盖。用 `proto:schema()`、`proto:commands([filter])` 查看参数与已可执行命令；`proto:configure(opts)` 只调整本轮私有解析器。
- `proto:send(command_id[, args[, opts]])`、`proto:request(command_id[, args[, opts]])` 复用当前已绑定的 GH 命令执行器与实际收发路由。只允许 schema 和宿主实际支持的命令；需要回包的用 `request`，不能把异步写入当作应答。协议超时、拒绝和不支持应分别处理。
- `proto:send_frame(frame[, opts])` 仅用于具备编码能力的协议；`proto:next_frame([opts])` 和 `dev:next_frame([opts])` 读取结构化上报、字段和存在时的 Frame ID；后者使用实际已绑定的解析器。用 `proto:close()` 释放 Lua 侧引用；自建 BLE 会话的实际绑定随 `dev:close()` 或运行结束一起释放。
- 仅在已有授权范围使用串口线路和流控接口，不能通过脚本扩展设备权限或改变已保存配置。使用设备页配置后可附加已支持的会话。协议命令与帧处理可能受传输、固件和实际协议限制。

API 1.2 新增单独授权的 UDP 完整报文及 Modbus 只读 FC01–04 新建会话；API 1.3 增加独立授权的可写别名（每笔本机确认）及本机回环内存模拟器；默认关闭、不借用已有 UART/TCP 会话或原始收发权限。具体授权及接口见 [Lua API 参考](lua/zh-CN/api.md)。

代码内可调用 `janus.api_version()` 确认可用接口。1.3 应用与 1.3 Worker 必须成对更新；启动时先校验版本，再发送脚本与授权。旧的 Lua 源码仍可使用，旧 Worker 二进制不能与新宿主混装。独立帮助窗口的布局见[实施计划](../specs/42-lua-help-window.md)。

## GH3220 BLE 固件版本查询

先在「可主动连接」选择设备、通知 RX 与写入 TX，同时授予读写权限。把界面显示的准确别名（也可通过 `janus.device.aliases()` 查询）填入脚本参数 `gh_device`，例如 `ble:<设备 MAC>`。绑定本身不发命令；`request` 才发送单次固件版本查询。

```lua
local alias = assert(janus.param("gh_device"), "missing gh_device")
local dev = assert(janus.ble.connect(alias))
local proto = assert(janus.protocol.bind(dev, "gh-uprotocol"))
local result, err = proto:request("gh3220.version", {kind=1}, {timeout_ms=2000})
assert(dev:close())
assert(result, err)
janus.result("firmware", result.fields.version)
```

## 双设备示例

在编辑器选择主设备，并勾选另一台已连接设备的读取/写入权限。将参数 `peer` 填成第二台设备的准确名称。按设备文档替换这里的只读查询以及响应模式。示例只在实际收到目标设备的响应后才记为通过：

```lua
local main = janus.device.current()
local helper = assert(janus.device.attach(assert(janus.device.find(janus.param("peer")))))
local cursor = helper:rx_cursor()
assert(main:send_text("PING", "\r\n"))
assert(helper:send_text("CHECK", "\r\n"))
local hit = assert(janus.wait_any({
    { device = helper, mode = "text", pattern = "OK\r\n", after = cursor },
}, 1500))
janus.result("reply_hex", janus.to_hex(hit.bytes))
janus.finish(true, "reply_received")
```

## 离线示例

在预览输入中填两行 `PONG` 和 `OK`，第二行末尾也输入换行。示例用 LF 作为 RX 行尾，而 TX 仍明确追加 CRLF。脚本发一条实验室设备命令，连续消费两段响应：

```lua
janus.send_text("PING", "\r\n")
local answer, why = janus.read_line(500)
if not answer then
    janus.finish(false, why)
end
janus.result("answer_hex", janus.to_hex(answer))
local match, reason = janus.expect("text", "OK\n", 500)
if not match then
    janus.finish(false, reason)
end
janus.finish(true, "reply_received")
```

预览 TX 应只含一次 `50 49 4E 47 0D 0A`。删除 RX 样本第二段后，脚本应报 `timeout`，不自动重发。以上 `PING` 只是离线示例；运行到设备前应换成设备文档实际支持的只读查询。

## 资源边界与安装

源码上限 256 KiB，VM 内存 16 MiB，连续计算预算 100 ms。默认总运行时限 60 秒，宿主上限 10 分钟；最多 10000 次 IPC 调用，单次读写上限 64 KiB，报告预算 256 KiB，IPC 帧上限 1 MiB。限制以当前版本为准；长等待不能延长总体时限。

带 Lua 的 Windows/Linux/macOS 分发包将可执行 Worker 放在应用可执行文件旁。未安装 Worker 时设备自动化的其他功能仍可用。开发环境可通过下列命令构建同一工作区的辅助程序：

```sh
cargo build --locked --release -p janus-automation-lua --features worker --bin janus-automation-lua
```

Windows 本地签名构建可给 `scripts/build-windows-signed.ps1` 加 `-WithLua`；同目录已有 Worker 时脚本会自动重建并签名配套 Worker，避免只升级主程序。保留包自带的签名和配套文件。不要用从不明来源下载的同名程序替换 Worker。

## 内置脚本

「脚本文件」默认包含七个示例：PING/PONG、参数、二进制、五种编码、多设备等待、协议帧解析、TCP 监听接入。选择后只载入源码，不执行。后三个实机示例默认不连接、不发送；阅读注释后，明确设置 `run_live:bool=true` 并授予对应别名的权限，才会执行获准操作。仓库原始测试夹具和测试环境变量不随包分发。

Windows 安装版及便携版在应用目录的 `scripts/lua/`；macOS 在 `Janus.app/Contents/Resources/scripts/lua/`；Linux DEB 在 `/usr/share/janus/scripts/lua/`，便携版在应用目录的 `scripts/lua/`。未包含可选 Worker 的包也保留源码供查看，运行需要同版本 Worker。编辑器从配置的存储根目录下 `scripts/lua/` 加载可编辑脚本。若 Windows 安装目录和存储根目录相同，两者共享同一目录，安装或升级不会覆盖同名脚本，卸载也不会删除这些脚本。切回「原草稿」可找回原先未保存内容。选择不会运行脚本或修改已保存版本。保存用户脚本后，可绑定选定设备；切换设备不会转移绑定。真实运行仍须明确授权当前会话和路由。Windows、Linux 和 macOS 的脚本导入过滤 .lua。

## 项目目录

保存版本将源文件写入当前设置根目录下 scripts/lua/，旁边的 index.json 保存索引。切换根目录会换库，不迁移授权或启动任务。
