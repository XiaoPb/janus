# Serial flow control and RFC 2217 / 串口流控与 RFC 2217 (v0.5.3)

## Scope and references

- [RFC 2217](https://www.rfc-editor.org/rfc/rfc2217), §§2–5; [pySerial 3.5 RFC 2217 client and PortManager](https://pyserial.readthedocs.io/en/latest/pyserial_api.html#rfc-2217-network-ports); [Windows DCB](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-dcb).
- Common typed modes `None`, `XonXoff`, `RtsCts`; legacy UI persistence uses historical indices 0=None, 1=RTS/CTS, 2=XON/XOFF (not enum ordinal). Opening defaults to None; existing RPC callers may omit `flow_control`. Legacy Lua `configure_serial` without the optional field is a framing-only request on the authorized owned UART and preserves its existing associated flow. Explicit None changes flow. No new permissions are minted, no new endpoint identity model, no automatic connection or profile write.
- Ordinary Windows overlapped UART, guarded Windows same-handle configuration, RFC server Windows adapter and POSIX same-fd checks are distinct paths. The locked `serialport` Windows Hardware getter and setter are not adequate for proving the driver applied RTS handshaking: the setter historically uses RTS enable. Windows exact DCB transformation and readback distinguish both software flags and CTS with RTS handshake; transactional online changes restore verified prior settings on failure or close if rollback fails. Known manual line levels are preserved when relevant; no guessed output state. POSIX native termios reads the flags on the descriptor already owned by the port; rejects partial or mixed states rather than trusting the coarse library getter. No reconnect, rescan of physical hardware or permissions expansion.
- Local UART and connected RFC client share the existing manual line row, scoped to the exact live session. Flow-managed RTS is not a manual level or pin reading. The UI clears a stale indicated RTS state after successful flow changes. Failure does not promote staged settings to applied. RFC remote read may be Unsupported without invalidating an otherwise negotiated session.

## Wire command support matrix (client request / server response)

| Command | Wire | Support / boundary |
| --- | --- | --- |
| Baud, size, parity, stop | 1–4 / 101–104 | Exact five-part negotiation also includes flow below. A different actual value is refusal, not success. |
| Shared flow | 5 / 105, values 0 query / 1 none / 2 XON/XOFF / 3 RTS/CTS | Requested mode is checked against actual driver readback. Independent inbound or DSR/DTR flow is unavailable; no pseudo-success. |
| Break, DTR, RTS | 5 / 105, groups 4–6 / 7–9 / 10–12 | Query only known output state; exact set ACK. Manual RTS blocked while hardware flow manages it. Break cleanup on disconnect, stop and error, best effort when a remote socket is already lost. |
| Modem input | 7 / 107 | Default mask FF, actual four pin levels, selected change/delta events with RI falling edge; zero is a valid value, missing pin observation is unknown. pySerial empty-7 poll optional; no response does not close a valid connection. |
| Line error input | 6 / 106 with 10 / 110 | No synthetic UART error bits. Unsupported line mask returns 0. |
| Modem mask | 11 / 111 | Actual supported mask; mask0 disables unsolicited notification, direct query remains possible where supported. |
| Suspend / Resume | 8–9 / 108–109 | Existing server payload-only suspend direction is retained; not a claim of full bidirectional RFC suspension. |
| Purge | 12 / 112 | Server clears requested native buffers and confirms outcome; cannot recall network bytes already delivered or prior logs. |

The application starts only after all five requested parameter values are confirmed. No automatic downgrade to raw TCP or to a four-ACK peer. Pending RFC mutation commands serialize with one family/value expectation; a different-family or unsolicited modem notice cannot confirm a mutation, a same-family refusal is reported, and a mutation timeout closes an uncertain session. RFC has no request IDs, so an identical delayed same-family/value ACK cannot universally be distinguished from the current request; no retries on the uncertain socket. Modem reads are non-mutating optional observations: use 500 ms fresh actual values or a bounded 200 ms poll, and on unsuccessful local UI automatic read retry no sooner than five seconds (explicit read remains available). No missing data is presented as false. Control bytes are not application payload.

## 中文设计边界

严格五项远端协商，不降级、不假确认；旧 Lua 四字段保留当前流控，显式值才修改，原有授权不变。Windows 两类原生口和同句柄受控串口、POSIX 同 fd 使用实际读回，不将库的粗略 Hardware getter 当作硬件双向握手证明。RTS/CTS 时驱动管理 RTS，禁止手动操作，已确认的状态与编辑草稿区分。RFC 不支持的独立方向、不可读线路错误和缺少的状态如实标注；不宣称完整双向 suspend 或已发至网络的数据还能清除。电气连线、真实设备握手、Linux/macOS 真机需单独验证。

## Local Release measurements / 本地专项

- Real authorized Windows virtual COM9:COM10 (0.10 s): all three opening modes and actual DCB readback, framing-only preservation, explicit None restoration, runtime mode change and manual RTS arbitration, exact peer payload; exclusive sessions closed. This verifies the virtual driver accepted the requested configuration, not electrical handshaking or sustained hardware backpressure.
- Independent Python pySerial 3.5 on localhost (all three opt-in tests passed): pySerial client/Janus server on a deterministic serial endpoint; pySerial client/Janus server on actual virtual COM9/10 (both directions of line levels, binary FF transfer, Break cleanup and reconnect, exclusive ports released); Janus client/pySerial PortManager software `loop://` server all three modes, actual settings, binary `00 FF FF 11 13 0D 0A 80`, DTR/RTS/Break and observed modem levels. The software fixture represents wire/library compatibility, not physical control bytes or electrical behavior.
- Core + Lua Release first pass 62 passed, 0 failed, 4 skipped; integrated transport/service tests verified fragmented/coalesced IAC, all-zero status, RI trailing edge, mask0, wrong/unacknowledged flow, duplicate responses, optional polling, peer disconnect and cleanup. Final Windows Release v0.5.3: 1,690 passed, 0 failed, 63 ignored, 62 test targets. All six explicitly selected opt-in cases were repeated using the exact final Release test binaries, all passed (flow modes, manual UART lines, timer, two separate Janus-server pySerial cases, and the pySerial-server interoperability case).
- Default no-flow virtual UART timer regression: 100 ms 130/130, peer p95 100.929 ms, p99 101.418 ms; 10 ms 510/510, peer p95 10.776 ms, p99 11.020 ms. No inferred missed slots; both exact virtual sessions retired.
- Locked dependency metadata resolved for Linux x86_64 and Apple Silicon macOS with the already pinned libc 0.2.191. The exact workflow formatting command passed. Help export 40 bilingual pages and 33 images, license-generator tests 5 passed, packaging/release tests 39 passed with two platform skips. No native Linux/macOS physical port, actual electrical wiring or hardware gating qualification was performed locally.

最终本机 Windows Release 完整回归 1690 通过、0 失败、63 跳过（62 个测试目标）；6 项主动选择的真实虚拟串口与独立pySerial测试全部通过。定时发送原有默认无流控 100ms 130/130、10ms 510/510，无推测漏槽。非 Windows 实机、电气流控与真实硬件背压不在本机验收范围内。
