# Janus Lua 脚本使用手册

[English](../en/README.md) · [Janus 帮助](../../../help/README.md) · [API 参考](api.md)

Lua 是「工具箱 → 自动化」的可选扩展。脚本适用于自己控制的设备和测试会话。定时发送、命令库、序列和自动回复不依赖 Lua。

## 从离线验证到实机

1. **检查脚本**：只编译源码，不执行。先确认语法和行号。
2. **离线预览**：在预览输入填 UTF-8 样本 RX，脚本的 TX 只进入内存预览，不写设备。先核对实际输出字节、超时分支和结果字段。
3. **设备运行**：手动选择一个已连接会话及其路由，按本次任务授予读或写权限，再启动。默认不授权。运行时只能使用启动前逐项授予的设备和路由。通过「可主动连接」授予的目标，可以按别名在脚本中连接；脚本不能输入任意端点或改用未经授权的 BLE 特征/MQTT 主题。已经交给传输层的写入不可撤回。

从编辑器手动运行草稿时无需先写入长期绑定；如已保存版本或命令有绑定，仍必须匹配所选设备和路由。快捷函数默认绑定启动时的设备和会话代际。通过句柄操作其他获准设备，不会改变默认设备。切换 Tab、分离窗口不改变目标。断连或停机不应让已取消的任务在重连后复活。

脚本库保存的是版本。给脚本命名后使用「保存版本」，再通过版本选择器回看。加载或修改源码、改变目标会话，以及发起一次运行，都会使之前的运行授权失效；下一次设备运行要重新选择权限。

![Lua 编辑器与 API 文档入口](../../../help/images/lua.jpg)

*Lua 编辑器：通过脚本检查和离线预览验证逻辑，再按任务授权运行。*

UDP、Modbus 只读、逐次确认写入及本机模拟器管理分别独立授权，默认关闭：配置并勾选专用别名才可打开。不能接管当前用户设备或旧的 UART/TCP 权限；仅本机回环/私有/ULA 网络。详情见 [Lua API](api.md)。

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

## 实机排查

| 表现 | 先核对 |
| --- | --- |
| 检查脚本通过，实机无法开始 | 检查只编译，不验证 Worker 对外读写。确认安装了与主程序配套的 Worker、正确选中会话，且本次授予了对应读写权限。 |
| 打印中的中文乱码 | Lua 字符串是字节串，先用 `janus.to_hex` 确认收到了正确字节，再调用 `janus.decode`；发送文本指定编码和行尾，二进制优先 `send_hex`。 |
| 能写但等不到回包 | 对照设备回包边界。BLE 核对可写 TX 与通知 RX；MQTT 核对主题、订阅是否生效和 QoS；串口核对速率、校验与行尾。改成已知有效的只读请求后再观察。 |
| `not_bound` | 先用 `janus.protocol.current(dev)` 查清当前有效绑定，绑错设备时不要用其他会话的帧做成功判据。借用会话不要从脚本改绑；先在 [设备协议页](../../../help/modules/protocols.md) 配置，或给本轮脚本分配专用设备。 |
| 图表有数据但脚本没取到当前响应 | 使用请求返回值或本次会话的 RX 游标区分历史数据和新响应。超时时先停下来检查路由，不要无限重试。 |

更多接口与错误语义见 [Lua API 参考](api.md)。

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
