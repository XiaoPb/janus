<p align="center"><img src="assets/icons/app_icon_128.png" width="88" height="88" alt="Janus 应用图标"></p>
<h1 align="center">Janus</h1>
<p align="center"><strong>连接设备，收发数据，查看实时波形。</strong></p>
<p align="center">
  <a href="https://github.com/XiaoPb/janus/releases"><img src="https://img.shields.io/github/v/release/XiaoPb/janus?label=version&color=c2410c" alt="Latest release"></a>
  <a href="https://github.com/XiaoPb/janus/stargazers"><img src="https://img.shields.io/github/stars/XiaoPb/janus" alt="GitHub 星标数"></a>
  <a href="docs/upgrade/34-cross-platform-desktop.md"><img src="https://img.shields.io/badge/targets-Windows%20%7C%20macOS%20%7C%20Linux-6e7781" alt="目标平台：Windows、macOS、Linux"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="Apache 2.0 许可证"></a>
  <a href="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml"><img src="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml/badge.svg" alt="桌面 CI 状态"></a>
</p>

<p align="center">简体中文 · <a href="docs/readme/en.md">English</a></p>

![Janus 桌面应用工作区](docs/readme/images/overview.jpg)

*串口终端：收发记录、编码切换与发送。*

## 快速开始

目前尚无公开安装包，可从源码运行。Windows 是主要桌面验证环境；macOS 和 Linux 的支持范围见[跨平台检查清单](docs/upgrade/34-cross-platform-desktop.md)。

在 Windows 上安装 [Rust 工具链](rust-toolchain.toml)及 Visual Studio 2022 的「使用 C++ 的桌面开发」工作负载（含 Windows SDK），然后在仓库根目录的 Developer PowerShell 运行：

```powershell
cargo run -p janus-ui --locked
```

打开串口、BLE、TCP 或 MQTT 页面建立连接。只想看波形时，直接在绘图页打开本地 CSV，不用连接设备。

[查看发布页](https://github.com/XiaoPb/janus/releases) · [构建与打包说明](packaging/README.md)

## 功能

| 工作流 | 能做什么 |
| --- | --- |
| 连接与调试 | 串口、BLE GATT、TCP 客户端与服务端、RFC 2217、MQTT 3.1.1 / 5.0；支持收发、查看和记录数据。 |
| 协议与波形 | 将协议绑定到设备，查看解析后的实时曲线并记录 CSV；也可打开本地 CSV 进行比较。 |
| 自动化 | 保存命令和发送序列，设置定时发送与自动回复，或使用可选的 Lua 脚本运行器。 |
| 设备工具 | 使用 SMP / MCUmgr 或 Goodix OTA 页面准备升级并核对结果；升级前请确认固件与设备匹配。 |

MQTT 3.1.1 和 MQTT 5 均可显式选择 TCP、TLS、WS 或 WSS。MQTT 5 支持 Clean Start 和高级订阅选项，暂不支持持久会话恢复。

![Janus 绘图工作区](docs/readme/images/waveform.jpg)

*波形工作区：多通道实时曲线、统计与 X 轴联动。*

## 文档与贡献

- [用户指南](docs/guides/user-guide.md) · [协议用法](docs/guides/protocol-usage.md) · [实时波形](docs/guides/realtime-waveforms.md)
- [自动化](docs/guides/39-automation-user-guide.md) · [Lua 脚本](docs/guides/38-lua-automation-guide.md) · [固件升级](docs/screens/ota/README.md)
- [文档索引](docs/README.md) · [项目结构](PROJECT_STRUCTURE.md) · [架构](docs/architecture/overview.md) · [开发](docs/guides/development.md) · [测试](docs/guides/testing.md)
- [贡献指南](CONTRIBUTING.md) · [反馈问题](https://github.com/XiaoPb/janus/issues)

Janus 使用 [Apache-2.0](LICENSE) 许可证；第三方组件遵循各自的许可证。
