# Confirmed Modbus writes and independent local TCP simulator / 确认写与本机模拟从站

## Local master contract

Existing ordinary UART or outbound TCP only. All traffic uses the existing exact SessionKey claim, protocol watermark, TX acknowledgement and response decoder. FC05/06 single coil/register and FC0F/10 multiple coil/register writes use strict address bounds, 0/1 or raw unsigned u16, quantity 1–1968 bits or 1–123 words, canonical coil values and zero padding. FC05/06 echoes address and raw wire value; FC0F/10 echoes start/quantity. Matching response is protocol evidence, not read-back and not proof of physical register state.

An immutable local preview binds exact epoch, raw binding revision, target label/mode, previous typed receipt, request data and timeout. At most one ticket is held, monotonically numbered and valid for 30s; preview never claims/transmits or allocates a wire TID. Confirm consumes the exact ID once, rejects stale target/time/receipt, revalidates the transport and performs a final clock check after frame preparation. The L0 default-stream admission path checks the deadline under its actual progress lock immediately before the nonblocking send queue. State-changing serial controls and admitted raw sends cancel only that device's preview; read-only status queries and other devices retain theirs. Neither UI nor old generic agent grants exposes a typed write API. A new receipt can require a new explicit preview. No automatic retries/polling.

After successful L0 admission, already-queued or in-flight hardware writes cannot be recalled: failure, timeout, lost ACK or reconnect does not prove rollback. Reconnect and independently verify documented device state; don't repeat blindly. For RTU FC05/06, the request bytes equal the valid response bytes; use an echo-free physical adapter. Host OS batches cannot distinguish a local adapter echo from an actual slave acknowledgement or certify t1.5/t3.5 physical timing. No physical-device writes are part of this qualification.

## Simulator contract

Separate AppService-owned localhost TCP server; only exactly 127.0.0.1 or ::1; port 0 chooses a local ephemeral port. Unit 1–247 or 255. Bounded memory: four equally sized tables of 1–4096 elements, maximum page 256; four clients with fixed 260-byte request and reply arrays per peer, one server thread, absolute incomplete-frame/response deadline 3s and idle timeout 60s. Explicit Start/Stop; Stop joins worker and closes listener and clients, destroys in-memory values. Navigation does not stop; running simulator blocks unattended restart. No persistence, physical bridge, externally routable listen, RTU slave, dedicated Lua/MCP or ordinary device session/recording pipeline.

Client read-only by default (FC01/02/03/04); local manual editing requires matching bit/u16 table type. Only when operator enables writes before Start may clients write coils/holding registers (FC05/06/0F/10), using validate-all then atomic apply. Valid addressed bad function/disabled writes => 01, illegal address => 02, invalid quantity/value/length => 03. Wrong unit, nonzero MBAP protocol or invalid MBAP framing closes that connection without resynchronization. Read-only inputs remain read-only to external clients. No external forwarding and no actual-device side effects.

## Qualification

| Area | Evidence |
| --- | --- |
| Codec | All four write request shapes and split replies, exact echo/CRC, stale/zero/future TID, max quantities and address bounds |
| Runtime/admission | Exact typed TX/session, uncertain write/no retries, cross read/write TID, fake-clock preview expiry before/after frame prepare, L0 deadline rejection without pending write admission, mutation/replacement/target invalidation |
| Real local TCP | Independent peers verify preview no-wire, confirmed once exact FC06/ACK, wrong echo fails closed, raw/intervening read/other target cannot submit old ticket |
| Simulator | Independent local TCP sockets, fragmented ADU, all eight functions, default read-only, atomic multiple writes, malformed/wrong unit and no resync, max four peers and stop/restart; AppService updater gate |
| GPUI | Production component with real isolated TCP peers; exact preview/check/explicit confirm and protocol echo, actual simulator start/read-only/stop; programmatic offscreen rendering, not a native screenshot |
| RTU | Software framing/CRC/echo and explicitly opted-in Windows VSerial COM9/10: confirmed actual ReadSerialLines preserved preview, DTR mutation invalidated it, exact FC06 wire 01 06 00 05 12 34 94 BC and independent virtual-peer echo; released both ports. No physical RS485 writes or adapter timing certification. |

[All named cases](../help/modules/protocol-tests.en.md#modbus-writes-and-local-simulator-cases)

## 中文说明

以现有串口与主动 TCP 连接为主站，写 FC05/06/0F/10 必须逐笔真实预览和明确确认。服务票据一次消费、30 秒有效期，构造帧后以及传输层实际入队前均核验截止；目标、绑定、原始发送、线路控制与其他事务变化使旧票据失效。纯状态查询不取消；不同会话不受影响。写 ACK 只代表匹配协议回显，不代表读回或物理状态认证。排队后超时仍可能写入，不能撤回已经提交的字节；重连并人工验证，不自动重试。RTU 05/06 本地回显不可区分，必须采用无回显适配器。

模拟器仅本机环回 TCP、四表各最多4096项、最多4客户端，默认来访客户端只读，明确启动前允许写入才改变模拟器自身内存。原子校验、边界异常、停止线程和端口回收，不会接管物理设备，未实现实际 RTU 从站或桥接。不把模拟器测试作为实物认证。

Standards: [Application Protocol V1.1b3](https://modbus.org/docs/Modbus_Application_Protocol_V1_1b3.pdf), [TCP implementation guide](https://modbus.org/docs/Modbus_Messaging_Implementation_Guide_V1_0b.pdf), [Serial Line V1.02](https://modbus.org/docs/Modbus_over_serial_line_V1_02.pdf).
