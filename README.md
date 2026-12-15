# Janus

Janus 是用 Rust 与 GPUI Kit 构建的桌面调试工具。Windows 是已验证基线；macOS 与 Linux 见[跨平台桌面验收清单](docs/upgrade/34-cross-platform-desktop.md)。普通启动使用真实设备和网络会话，支持串口、BLE 扫描与 GATT 通信、TCP 客户端和 MQTT。原型和计划中的其他能力以实际接入情况为准。

[English](docs/readme/en.md) · [文档总索引](docs/README.md) · [项目地图](PROJECT_STRUCTURE.md) · [参与贡献](CONTRIBUTING.md)

## 从这里开始

- [首次连接与记录](docs/guides/user-guide.md)：建立会话，选择协议，查看实时图表或导入 CSV。
- [协议用法](docs/guides/protocol-usage.md)与[实时波形](docs/guides/realtime-waveforms.md)：先选帧格式，再绑定数据源。
- [自动化操作](docs/guides/39-automation-user-guide.md)与[Lua 脚本规则](docs/guides/38-lua-automation-guide.md)：从离线预览开始。
- [固件升级](docs/screens/ota/README.md)：区分 SMP 与 Goodix 镜像及验收步骤。
- [架构](docs/architecture/overview.md) · [开发](docs/guides/development.md) · [测试](docs/guides/testing.md) · [版本与验收](docs/upgrade/README.md)

## 本地验证

使用 Visual Studio 2022 的 C++ 桌面开发工具、Windows SDK 和可用的图形驱动。Rust 版本由 [rust-toolchain.toml](rust-toolchain.toml) 固定，依赖见 [Cargo.toml](Cargo.toml)。在仓库根目录用 Developer PowerShell 运行：

```powershell
cargo check -p janus-ui --locked
```

普通启动固定使用硬件模式。测试环境变量不会把普通启动切到模拟模式。

```powershell
cargo run -p janus-ui --locked
```

- 串口页选择系统枚举出的端口，按需打开多个会话。COM9/COM10 只是本机验收用的一对虚拟端口。
- BLE 页扫描后，选中设备，再显式点击连接。有兼容的 GH Notify/Write 特征时优先使用；其他设备可使用唯一且同服务的 Notify/Write 配对。
- TCP 页可输入目标 IPv4、IPv6 或主机名和端口。“本机回显测试”是独立入口，不限制真实连接。
- MQTT 页可配置 Broker 地址及客户端 ID，默认 TLS，使用所选 PEM CA 验证服务器。明文 TCP 须显式选择，TLS 失败不回退。支持 MQTT 3.1.1 精确 Topic、QoS 0 与可选保留发布。

[传输会话与订阅方式](docs/architecture/l0-sessions.md)记录了应用接口及限制。以下命令只渲染硬件页并执行本机 TCP 回显，不打开串口、不扫描 BLE、不连接公网。

```powershell
cargo run -p janus-ui --locked -- --smoke-hardware
```

模拟数据仅用于显式测试入口，例如设置 `JANUS_BACKEND=mock` 后运行 `cargo run -p janus-ui -- --smoke-mock`。

项目采用 [Apache-2.0](LICENSE)；第三方依赖保留各自许可证。
