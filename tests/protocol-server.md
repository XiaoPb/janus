# Janus 独立测试服务

在仓库根目录用 Python 3.10+ 启动。不会修改 Janus 设置，也不会把模拟功能编进应用。TCP 只侦听本机，一次服务一个连接；重新连接后设备状态重置。按 Ctrl+C 停止。

```powershell
python -B tests/protocol_server.py --protocol automation --tcp 7321 --interval-ms 1000
python -B tests/protocol_server.py --protocol gh3220 --tcp 7322
python -B tests/protocol_server.py --protocol ghrpc --tcp 7323
python -B tests/protocol_server.py --protocol wave-binary --tcp 7324 --interval-ms 40
```

Janus 在 TCP 页连接 `127.0.0.1` 和对应端口。串口用显式端口，例如一对虚拟串口的服务端 COM10，应用连接 COM9，双方 115200、8N1：

```powershell
python -m pip install pyserial
python -B tests/protocol_server.py --protocol gh3220 --serial COM10 --baud 115200
```

优先用虚拟配对，不要指向正在工作的物理设备。每种协议、每个串口各开一个进程。定时发送间隔至少 10 ms，默认 40 ms，自动化模式默认不主动发触发消息。用 `--interval-ms 0` 禁止周期输出；`--count 100` 发送 100 次后停止周期输出，仍可响应命令。TCP 端口 0 由系统选择，实际端口会打印出来。

## 模式及验证

| 模式 | Janus 配置或测试 |
|---|---|
| `automation` | 文本发送附加 CR/LF/CRLF：`AT` → `OK`、`PING` → `PONG`、`ECHO hello` → `hello`。命令序列可按此配置；周期 `TRIGGER` 可用于自动回复，匹配后回发 `ECHO AUTO_OK`，观察 `AUTO_OK`。不要把返回值再作为匹配条件。Lua 可发送 `PING` 并读取或等待 `PONG`。 |
| `gh3220` | 绑定 GH3220，查询版本返回 `V01`。支持最大包长、功能掩码、调试状态、读写寄存器与寄存器列表、工作模式、启动/停止、若干控制/产测回包。先设置工作模式及对应功能，再启动采样。选中的功能发布带帧编号、双通道 RAW、加速度、AGC 的合成数据。 |
| `ghrpc` | 绑定 GH RPC，查询版本返回 `V01`。支持读写寄存器、寄存器位域、配置批次、模式、芯片状态/控制与启动/停止。启动采样后发布 `G` 帧，包含帧编号、双通道 RAW、加速度。 |
| `plain` | 一行一个变化中的数值。绑定 PlainText。 |
| `delimited` | 逗号分隔，例如 `0,0,100,fixture`。 |
| `regex` | 正则如 `T=(?<temp>[-\d.]+),test`。 |
| `json-lines` | 每行独立 JSON，包含嵌套数值 `a.b` 与 `index`。 |
| `wave-text` | 带名称的数值，例如 `ADC=1023 temp=0.0`。 |
| `wave-regex` | 正则如 `T=(?<temp>[-\d.]+)C H=(\d+)%`。 |
| `justfloat` | 三个小端 `f32`；尾标 `00 00 80 7F`，连接后先发同步尾标。 |
| `wave-binary` | 同步头 `AA 55`，格式 `<hhHf`，四个通道。 |

GH 模式中的应答是测试夹具，不代表真实芯片语义或全量固件命令。未知命令通常不回包；GH3220 的 0x12（FIFO 阈值）、0x13（事件上报）、0x17（芯片控制）、0x1C（切换槽位）和 GH RPC 的 GH3X_ChipCtrl 只回 ACK，不模拟控制效果。不会模拟 OTA、BLE/MQTT 传输或真实硬件故障。二进制报文规则来自仓库的 GH UART 集成测试与 L1 解析器；模拟端不复用 Janus 编解码路径，避免双方一起通过同一个编码错误。

```powershell
python -B -m unittest discover -s tests -p test_protocol_server.py -v
```
