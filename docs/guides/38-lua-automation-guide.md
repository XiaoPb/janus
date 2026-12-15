# Janus Lua 脚本使用手册

Lua 是「工具箱 → 自动化」的可选扩展。脚本适用于自己控制的设备和测试会话。定时发送、命令库、序列和自动回复不依赖 Lua。

## 从离线验证到实机

1. **检查脚本**：只编译源码，不执行。先确认语法和行号。
2. **离线预览**：在预览输入填 UTF-8 样本 RX，脚本的 TX 只进入内存预览，不写设备。先核对实际输出字节、超时分支和结果字段。
3. **设备运行**：手动选择一个已连接会话及其路由，按本次任务授予读或写权限，再启动。默认不授权。运行时不能通过脚本打开连接、更换设备、BLE 特征或 MQTT 主题。已经交给传输层的写入不可撤回。

工作区只绑定启动时的会话代际。切换 Tab、分离窗口不改变目标。断连或停机不应让已取消的任务在重连后复活。

脚本库保存的是版本。给脚本命名后使用「保存版本」，再通过版本选择器回看。加载或修改源码、改变目标会话，以及发起一次运行，都会使之前的运行授权失效；下一次设备运行要重新选择权限。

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

## API v1

以下函数均在 `janus` 命名空间。方括号表示可选参数。

| 函数 | 用法与返回 |
|---|---|
| `api_version()`、`context()` | API 字符串与当前运行上下文（读/写权限、编码、传输种类）。修改返回对象不会改变会话或权限。 |
| `param(name)`、`now_ms()`、`sleep(ms)` | 已提供的参数；未配置返回 nil；单调相对毫秒；暂停指定时长。 |
| `send(bytes)`、`send_hex(hex)` | 发送原始字符串或成对的十六进制字节，返回请求编号。两者不自动加行尾。 |
| `send_text(text[,eol])` | 使用会话编码，附加实际行尾字节。可用 Lua 字面量 `"\r\n"`；不要用 `"CRLF"`。 |
| `read(n[,ms])`、`read_line([ms])` | 精确读取 n 字节或读到 LF（返回含 LF）。等待默认 1000 ms，超时返回 nil 和原因。 |
| `read_available()`、`clear_rx()` | 不阻塞地取当前可用字节；清空脚本自己的缓冲，不清屏或清除设备收发记录。 |
| `expect(mode,pattern[,ms])` | `text` 为精确字节串，`hex` 将模式转换为字节。命中返回结果表，含 `bytes`（从缓冲开头到匹配结束）、`index` 和 `captures`；超时返回 nil。 |
| `expect_any(patterns[,ms])` | 比较一组原始字节串，按最早命中结束处决胜；同终点先列表项。返回 `index` 从 1 开始；当前无正则捕获。 |
| `encode(text,encoding)`、`decode(bytes,encoding)` | 支持 UTF-8、GBK、GB18030、Big5、Shift-JIS；不能转换则报错，不替换为问号。 |
| `to_hex(bytes)`、`from_hex(text)` | 原始字节和十六进制字符串互转；半字节输入不自动补零。 |
| `checksum(kind,bytes)`、`verify_checksum(kind,bytes,value)` | SUM8、XOR、CRC16/MODBUS 数值校验及比较。根据设备协议决定线上端序。 |
| `result(key,value)`、`log(level,text)` | 输出结构化标量结果及限定长度日志。结果支持 UTF-8 文本、整数、有限小数及布尔值；二进制数据请先转 HEX。 |
| `finish(ok[,code])` | 写入结果并结束脚本。 |

`send_command("selected")` 仅在界面明确选定命令时可用，不代表设备已经应答。当前不提供 `next_frame`、`on_rx`、`on_stop` 或直接绘图。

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

保留包自带的签名和配套文件。不要用从不明来源下载的同名程序替换 Worker。

## 内置脚本

在编辑器卡片的「脚本文件」选择已安装的 PING/PONG、参数或二进制示例文件，源码立即载入编辑框。切回「原草稿」可找回原先未保存内容。选择不会运行脚本或修改已保存版本。保存用户脚本后，可绑定选定设备；切换设备不会转移绑定。真实运行仍须明确授权当前会话和路由。Windows、Linux 和 macOS 的脚本导入过滤 .lua。

## 项目目录

保存版本将源文件写入当前设置根目录下 scripts/lua/，旁边的 index.json 保存索引。切换根目录会换库，不迁移授权或启动任务。
