# 45 · J-Link 官方驱动 RTT 兼容技术契约（开发中，不是发布能力）

## 问题与边界

Janus v0.6.4 的日志可在 RTT `probe_open` 阶段定位 USB Communication Error；此阶段尚未读取目标控制块，因此不是调整芯片型号、RTT 地址或通道能解决的问题。probe-rs 的 Windows USB 路径需要 WinUSB，部分旧 J-Link 不能使用官方 Configurator 切换，因此计划保留原厂驱动，使用用户已经安装的 J-Link Software Pack。现有 probe-rs USB Direct 和 J-Link Bridge 均保留，不自动切换或安装驱动。

**当前只有 Rust 测试契约，尚未集成真实 DLL、UI 连接入口、进程、MCP/Lua 权限或发行文件。** 测试成功不代表 V9.60 真机已验收。没有厂商书面许可/明确豁免及对应版本无副作用连接顺序的证据前，不能发布或启用 native backend；不得把 Mock 可连接展示为真实设备能力。

## 一、公开资料及选型

- [probe-rs J-Link setup](https://probe.rs/docs/getting-started/probe-setup/#segger-j-link)：Windows 官方驱动与当前直连路径不兼容。
- [SEGGER SDK FAQ](https://www.segger.com/products/debug-probes/j-link/tools/j-link-sdk/)：应区分原厂 SDK 内部使用授权、特定 DLL/驱动再分发条款及其他组件/软件的书面授权。DLL-only、动态加载用户已安装副本是否免另行许可，需要原厂确认；不打包、不上传、不复制 DLL，包装库的 MIT/Apache-2.0 不能授权原厂 SDK。
- [PyLink source](https://github.com/square/pylink)（Apache-2.0）：可对照 `pylink/library.py` 32-bit Windows 的调用约定、`jlink.py` RTT 调用与错误、`structs.py` 布局。Device 命令本身可能引发连接；其 disable_dialog_boxes 包含 SilentUpdateFW，不能复用。
- [jlink-rs](https://github.com/wizath/jlink-rs)（MIT）：已有 libloading 动态封装，但 open/exec/target 状态验证及负错误处理不能直接提供安全保证。
- [jaylink](https://github.com/jonas-schievink/jaylink)（0BSD）使用直接 USB，不是 SEGGER vendor driver DLL 路径。
- [RTTView](https://github.com/XIVN1987/RTTView)（MIT）直接扫描/解析 RAM 和写 ring pointer；仅参考 UI 与协议展示，不复用非边界安全的 RAM 读写。其他参考 [RTT-ARM-Cortex-GUI](https://github.com/SaturnIC/RTT-ARM-Cortex-GUI) 和 [rttsh](https://github.com/z3oya/rttsh) 的许可证、数据语义需独立核对（rttsh 未查到公开明确 LICENSE，不复制代码）。
- [SEGGER official C example](https://blog.segger.com/j-run-automating-performance-tests/)展示 SetRTTAddr、RTT START 与 Read；示例其他 reset/go/下载步骤不是本功能的连接流程。
- [SEGGER command strings](https://kb.segger.com/J-Link_Command_Strings)：DisableAutoUpdateFW、ForceAttachTarget=1、InhibitConnectRetries=1、SetAllowStopMode=0、SetRestartOnClose=0。禁止用 GUI 禁止弹窗代替安全策略；后者默认可能恢复 CPU run 状态。命令支持版本和调用阶段必须实证。
- [SEGGER firmware](https://kb.segger.com/J-Link_-_Firmware)：连接默认比较 firmware；无交互环境可无提示升级。当前文档没有证明 DisableAutoUpdateFW 在 V9.60 DLL OpenEx 之前设置及跨 Open 保持生效。此阻断不能通过隐藏弹窗绕过。
- [Commander options](https://kb.segger.com/J-Link_Commander)、[RTT TELNET](https://kb.segger.com/J-Link_RTT_TELNET_Channel)：合法外部进程路线次选，官方文档支持第三方 local port；启动即可能 USB open，不能把后发 exec 当成升级前置保障。Telnet 配置前100ms窗口且非打印字符是 raw RTT，不能迟发配置或把普通目标数据做 Telnet 转义；不能把 socket 连通当目标已连接。RTT Logger仅单 Up 输出，不是全功能替代。

## 二、候选架构（未链接真实后端）

1. Native Vendor Worker：优先独立 Rust 进程，每探针独立进程；待授权后加载正版安装目录中的绝对路径、精确版本/位数和验证文件身份的 DLL。Windows 首先 x64，其他平台待对应官方 ABI/安装结构实证。同版本 ABI 必须有正式公开/许可头文件或原厂确认；不猜测符号/结构体，不搜索任意 PATH、不允许网络路径/未受信路径、不复制或分发 DLL、不自动安装。安装检测只读。
2. 在 host 用现有 `rtt.rs` 的 ProbeId/Catalog/ELF 上限、统一 J-Link 物理序列号 claim，与 probe-rs USB 共用占用；未匹配、重复序列号或未知身份拒绝。正常使用 RTT Device TAB，避免 TCP/MCP identity 或其他权限继承。UI 三模式沿用原 GPUI 风格，中英文，vendor 只显示真实可用状态，缺证据时诚实标注不支持；普通连接和 Bridge 不变。如 DLL ABI 不支持多 up/down，明确限制，不伪造目录。
3. DLL Worker IPC 通过专用匿名 pipe，单次握手 + 独立两端版本/会话身份、单 in-flight 单调序号，读写每消息 ≤16KiB，双向长度检查，返回精确已写字节数；当前测试契约的 framing（JRTT/version/reserved/op/seq/length）还未实装子进程、spawn/超时、系统级管道继承与握手。Worker 不能执行任意命令、固件/目标内存读写/调试控制、远程连接；不接受任意脚本。日志仅受控阶段/原因，不记录序列号、实际内存或原始日志数据。退出必须显式 RTT stop → close probe，验证真实 release；失败/超时结果未知，不自动重开、补写或 go/halt/reset。
4. 原生安全命令顺序草图：Resolve 全部必需 ABI → 经原厂确认的 pre-open disable upgrade → exact probe select → OpenEx → 无 target I/O 的 ForceAttach、InhibitRetries、DisableStopMode、PreserveRunState、interface/rate → Device（可能已 attach）→ Connect → 手动/ELF已验证地址 → Start RTT → 有界 catalog/readiness 检查。**这是 mock 而非厂商认证顺序**。只接受现有有界参数，首次仅明示地址/验证后的 ELF、明确 core/通道，未验证 Auto/Quick/速率自动优化不启用。反馈 invalid ABI/driver/firmware、无 CB、无有效通道、连接中断分开；未知和负错误 fail closed。
5. PyLink 参考结构仅作为待复核假设（不是确定 ABI）：start 16B、descriptor 48B、status 32B；Control 0..4、direction 0/1；-2 表示未发现 CB。Read/Write 有符号字节数；负值不是成功、正数不得大于 buffer，请求写只返回本机实际接受计数，不代表目标消费。正式实现前核实官方版本头文件、调用约定、size/alignment及真实异常。若仅上层 catalog 已检查但真实目标尚无数据，应区分 `等待 RTT 数据` 和已实际收到目标数据。

## 三、第一批安全测试与退出门槛

文件 `crates/janus-transports/src/rtt_vendor_contract.rs` 仅被 `tests/rtt_vendor_contract.rs` 路径模块引用，不进入正式应用。合成 Evidence 布尔值仅供 Mock 验证控制逻辑，未来不能由 prefs、IPC、用户文本或任意客户端构造实际安全授权。实际证据须固定到审查过的版本、授权和签名/身份配置，任一未知即不启用。

- Red/green：缺许可、ABI、preopen、attach、close 任一证明 => zero calls；安全条件齐备的 Mock 按唯一顺序前进；每个阶段失败禁止后续连接阶段，尝试部分获取也必须清理。每次 close 不重复 foreign 调用、不掩盖已知释放失败。
- RTT：Start 不等于 ready；真实目录的通道数字/容量/名称、重复 ID/不存在 channel、Down disable，二进制 00/FF、部分写、超过请求或负错误；无 CB (-2) 可有界等待，其他严重错误结束当前作用域。
- IPC：未知版本、方向/op/保留位、序列号0/重复/不匹配、截断、超额长度；typed response exact count，经确认的错误码；无合法对应 reply 的 write 结果未知，不重试。
- **尚待** 实际 native ABI fixture（不运行未知原厂 DLL）、独立子进程/定时器与退出监护、vendor 正式授权、preopen 安全证据、真实 V9.60 现场合作验收。在授权测试设备上记录 probe firmware 前/后、目标运行/停止原状态及 boot/uptime、RTT实际二进制数据可读/许可的 Down 回环、退出 probe 释放并能由官方工具重新打开；不自动更新、reset、halt、go、烧录、解锁。发生原厂安全提示由用户决定，不能自动确认。未能完成时只公布有证据的限制，不递增虚假版本。

## English summary

The next development step is a **test-only Rust contract**, not a feature shipped in Janus. It models an installed-only native SEGGER DLL worker with exact probe selection, nonintrusive attach, channel validation, bounded binary IPC and confirmed stop/close. Neither the public wrapper licences nor the official DLL redistribution terms alone establish permission to distribute a DLL-based integration. Never load a real vendor DLL until the applicable licence and exact version ABI plus pre-open firmware, attach, and shutdown semantics have been verified. Existing probe-rs and Bridge stay unchanged. The mock tests cannot prove actual V9.60 hardware compatibility, target integrity, or firmware safety. Do not announce a functional native backend until those gates and hardware acceptance pass.
