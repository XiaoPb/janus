# 46 · RTT 原厂后端跨平台 / Native RTT on Linux and macOS

## 模式和兼容边界 / Mode and compatibility

`Config.backend` 使用 Auto、ProbeRs、SeggerNative；Bridge 仍为独立 `NetworkTarget::RttBridge`。UI 新建草稿默认 USB 自动，不扫描后即连接目标，不将新模式持久化到 Lua/MCP 权限。Windows x64 Auto 保持 v0.6.6 的精确不兼容 claim 错误、唯一健康原厂驱动绑定及本地许可门禁；POSIX Auto 不加载原厂库。显式 Native 在可用平台中独立连接，失败不得切到其他后端。probe-rs 模式不会回退。

Native 仅允许核心 0、有效的已确认控制块地址、明确的 Up/Down 通道配置，不用 vendor START 读取元数据，因为可能消耗 Up 数据。ELF/AXF 在后台解析地址，取消/失败清除旧值，defmt 仅保留对应有效来源。原有 Bridge、probe-rs 自动地址和速率查找仍可使用。Native Auto 速率为保守 1000 kHz，不宣称探针上限。

Auto, ProbeRs and SeggerNative are explicit Config backends; Bridge remains a separate target. Auto preserves the Windows driver-compatibility gate and uses probe-rs only on POSIX. Native and ProbeRs do not silently switch on failure. Native requires core 0, confirmed explicit address and known channel selection, never performs metadata-only vendor START, and uses a conservative 1000 kHz in Auto speed. ELF/AXF selection, defmt and existing Bridge behavior are retained. No new Lua/MCP attach or open permissions are granted.

## 平台库验证 / Platform library validation

| Platform | Installed library | Validation and support |
| --- | --- | --- |
| Windows x64 | Official installed Software 9.80 DLL | Existing exact driver/ABI/signer/identity and installed-record checks from v0.6.6 |
| Linux x64/arm64 | `/opt/SEGGER/JLink_V980/libjlinkarm.so` | Protected root-administrator-controlled install, bounded same-directory symlinks, ELF architecture and runtime dependencies; not separate vendor signature verification. Experimental |
| macOS x64/arm64 | `/Applications/SEGGER/JLink_V980/libjlinkarm.dylib` | Protected canonical location, ACL, Mach-O architecture/imports, validated Apple Developer ID Application certificate with organization SEGGER Microcontroller GmbH; no guessed TeamID. Experimental |

父子独立验证文件身份及实际 SHA256，并校验实际运行库版本 98000。拒绝不支持的架构、路径、依赖、版本或不可信文件。Linux 权限检查以管理员控制的安装为信任前提，不是 SEGGER 独立签名认证。Unix 不开放任意目录、不自动安装或下载受限文件；Windows 已审查的官方注册表发现机制保持不变。日志不包含私有路径、序列号或原始载荷。

Both processes validate physical file identity and SHA256, and the runtime library must report version 98000. Unix installation paths are restricted, not configurable; there is no automatic install or gated download. Windows registry discovery remains unchanged. Local diagnostics omit private paths, serial numbers and raw payloads. No reset, halt or firmware update is part of Native connection.

## 验收范围 / Acceptance boundary

- 软件层测试覆盖模式隔离、平台库候选及约束、Worker 协议和 Mock；正式 CI 和真实 UI 通过情况应根据具体候选版本单独确认。
- v0.6.6 已对 Windows Software 9.80 实物台架验证收发和重连，未对 V9.60/GR5525 等旧组合验证。
- v0.6.7 POSIX 未使用真实 Linux/macOS 原厂库或 USB 探针，故为实验性支持。未来实测须经用户授权，使用可确认探针身份和固件的台架，明确 PING/PONG、二进制数据、通道、关闭/重连及丢帧指标；不可将软件测试等同硬件验收。

Software-level tests are not hardware acceptance. Real Linux/macOS official libraries, USB probing and physical RTT have not been validated. Prior Windows validation concerns v0.6.6 Software 9.80 only; older hardware remains unverified. Future physical acceptance should use explicitly authorized fixtures with exact probe identity and compare sequence/drop counters, read/write and closure.

## v0.6.8 compatibility update

The fixed 9.80 profile described above is historical. New POSIX discovery selects a protected official alias or unambiguous versioned installation, with the same Linux ELF/root ownership and macOS real code-signing/ACL/dependency checks and same-file identity/digest on both parent and Worker. When a protected physical standard directory has no reliable version hint, the isolated Worker validates the actual positive GetDLLVersion before selecting/opening the probe; known hints must match. V5 is the private Worker protocol, not an external vendor or MCP wire version. Real POSIX hardware/library acceptance is still unverified.
