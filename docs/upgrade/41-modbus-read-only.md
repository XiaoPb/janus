# Modbus RTU / TCP read-only qualification / 只读主站验收

## Contract

- Local Protocols existing-session page only. FC01/02: 1–2000 bits, FC03/04: 1–125 words; zero-based 0–65535, no address overflow. Unit 1–247 (TCP also unit 255); no broadcast or writes. Read request explicitly initiated by a user. Raw unsigned register words are preserved, not guessed floats.
- Fresh eligible UART or ordinary outbound TCP: no previous raw write admission, verified 8-bit serial framing without software flow control, no active automation/worker lease. Explicit transition to Raw; exact-session claim blocks raw sends and control/rebinding/automation/agent attempts. Other sessions independent. Healthy explicit release restores raw use but fresh connection required to claim again. Unknown state, error/timeout or late bytes require reconnect, never hidden retries. No dedicated MCP/Lua Modbus capability; existing generic permissions are unchanged outside the claim.
- TCP: bounded MBAP, protocol 0, exact matching TID/Unit/function/count. IDs allocated from 1 without wrap; structurally valid earlier nonzero IDs may be discarded; future or zero IDs fail closed, not accepted as stale. No resynchronization after malformed/extra frames.
- RTU: known response length and CRC; overall timeout; t3.5 minimum between requests from observed completed reply and confirmed serial framing (fixed 1750us above 19200); an OS-batched byte stream cannot measure physical character timing. Within a response, host chunk gaps are not interpreted as t1.5/t3.5 physical silence. 8N1 compatibility is not proof of strict physical Modbus compliance (no parity normally uses 2 stop bits). Reconnect discards the old local epoch, but cannot guarantee late physical bytes are absent. Raw bytes remain in history/JCAP, not synthesized waveform samples.
- No server, writes, auto-discovery/auto-poll, UDP/RFC2217/RTT/BLE/MQTT/inbound TCP, no assumed device registers.

## Test matrix

| Test | Environment | Coverage |
| --- | --- | --- |
| Protocol codec | Pure Rust | Function/quantity/range/unit; fragmented and concatenated MBAP; strictly older/zero/future TID; invalid headers, count, function, padding; unsigned and max quantities; RTU CRC and exceptions |
| Runtime | Injected clock/typed events | Exact epoch/ACK ordering; cancellation/timeout; late responses; gap gate; TID exhaustion; release |
| Service | Independent localhost TCP peers | Actual wire/read/exception, malformed future & zero IDs, independent other session, all send/control guards; stale epoch/prior raw admission prevents claim |
| RTU software | Independent localhost byte-stream used as simulated UART | Actual AppService frame dispatch/fragmented CRC reply, wrong CRC fails closed |
| RTU virtual serial (explicit opt-in) | Windows confirmed idle VSerial COM9↔COM10, 9600 8N2 | Exact FC03 wire request and reply, value 4660, release; no physical RS485, electrical line timing or device register map verification |
| UI | Production GPUI offscreen component + independent local TCP peers | Exact callback target/epoch/revision, Raw transition, pending release, 32769/0x8001, page navigation, healthy release; both locales, dark/light, glass alpha/no-glass, 600×500 and 1200×850; no native desktop input or wallpaper refraction claim |

The full named Modbus test index is in [Protocol test cases](../help/modules/protocol-tests.en.md#modbus-read-only-transaction-cases). Cross-platform CI is an automated qualification, not physical device certification. The virtual serial check is ignored in default CI; only run with a confirmed idle virtual pair.

## 中文边界

Modbus 只读功能复用现有设备协议界面，支持 FC01/02/03/04，使用实际连接的普通串口或出站 TCP；不会扫描、自动连接、轮询、重试、写入寄存器或接管真实设备。仅精确会话在占用期间拒绝原始收发控制、其他自动化、MCP/Lua 竞争写入；其他会话不受影响。RTU 观察到完整回复后保证请求之间的最小间隔，但操作系统批量读取并不能认证物理字符间时序；虚拟 COM9/10 与纯软件回环均不代表物理 RS485 验收。TCP 事务 ID 连接内不循环复用，未来与零标识不能作为旧帧忽略；异常/超时或不确定状态须明确重连。保留原始数据及每个无符号 16 位值，不推断设备专有寄存器语义。

Standards: [Modbus Application Protocol V1.1b3](https://modbus.org/docs/Modbus_Application_Protocol_V1_1b3.pdf); [Modbus TCP implementation guide](https://modbus.org/docs/Modbus_Messaging_Implementation_Guide_V1_0b.pdf); [Serial Line V1.02](https://modbus.org/docs/Modbus_over_serial_line_V1_02.pdf).
