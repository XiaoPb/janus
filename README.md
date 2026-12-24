<p align="center"><img src="assets/icons/app_icon_128.png" width="88" height="88" alt="Janus 应用图标"></p>
<h1 align="center">Janus</h1>
<p align="center"><strong>连接设备，收发数据，查看实时波形。</strong></p>
<p align="center">
  <a href="https://github.com/XiaoPb/janus/releases/latest"><img src="https://img.shields.io/github/v/release/XiaoPb/janus?label=version&color=c2410c" alt="Latest release"></a>
  <a href="https://github.com/XiaoPb/janus/stargazers"><img src="https://img.shields.io/github/stars/XiaoPb/janus" alt="GitHub 星标数"></a>
  <a href="docs/upgrade/34-cross-platform-desktop.md"><img src="https://img.shields.io/badge/targets-Windows%20%7C%20macOS%20%7C%20Linux-6e7781" alt="目标平台：Windows、macOS、Linux"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="Apache 2.0 许可证"></a>
  <a href="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml?query=branch%3Amaster+event%3Apush"><img src="https://img.shields.io/github/actions/workflow/status/XiaoPb/janus/desktop.yml?branch=master&event=push&label=Main%20CI" alt="主线 CI 状态"></a>
  <a href="https://afdian.com/a/xiaopb"><img src="https://img.shields.io/badge/%E7%88%B1%E5%8F%91%E7%94%B5-%E6%94%AF%E6%8C%81%20Janus-946CE6" alt="在爱发电支持 Janus"></a>
</p>
<p align="center"><sub>Main CI 显示 master push 的实际状态：macOS 托管 Runner 资源不足导致取消时，也可能显示红色。正式发行仅在发布门禁通过后公开；<a href="https://github.com/XiaoPb/janus/releases/latest">最新正式发行</a>提供已签名校验清单。</sub></p>

<p align="center">简体中文 · <a href="docs/readme/en.md">English</a></p>

<p align="center"><a href="docs/readme/gallery.md"><img src="docs/readme/images/carousel.gif" alt="Janus 设备工作区：串口收发、多通道波形、MQTT 与自动化" width="100%"></a></p>

*在一个工作区连接设备、查看收发记录、分析波形和运行自动化。*

[静态功能总览](docs/readme/images/overview.jpg) · [浏览完整功能图集](docs/readme/gallery.md)

## 快速开始

以下步骤从源码运行 Janus。Windows 是主要桌面验证环境；macOS 和 Linux 的支持范围见[跨平台检查清单](docs/upgrade/34-cross-platform-desktop.md)。

在 Windows 上安装 [Rust 工具链](rust-toolchain.toml)及 Visual Studio 2022 的「使用 C++ 的桌面开发」工作负载（含 Windows SDK），然后在仓库根目录的 Developer PowerShell 运行：

```powershell
python scripts/third-party-licenses.py
cargo run -p janus-ui --locked
```

打开串口、BLE、TCP、RTT 或 MQTT 页面建立连接。只想看波形时，在绘图页打开数据源并选择本地 CSV 文件，不会连接设备。系统选档器默认筛选 CSV，也可选 TXT 或所有文件。

[查看发布页](https://github.com/XiaoPb/janus/releases) · [构建与打包说明](scripts/packaging/README.md)

Windows x64：ZIP / EXE / MSI；macOS Apple Silicon：ZIP / PKG / DMG；Ubuntu 24.04 x64：tar.gz / DEB / AppImage（从 v0.2.0 起）。

Windows Setup 和 MSI 首次安装时可以选择安装目录，后续同类型安装包的更新保留原路径。macOS PKG 支持安装位置选项，ZIP、DMG、AppImage 和 tar.gz 可按需放置；DEB 仍使用系统标准安装目录。

## 功能

| 工作流 | 能做什么 |
| --- | --- |
| 连接与调试 | 串口、BLE GATT、TCP 客户端与服务端、UDP 单播、RFC 2217、RTT、MQTT 3.1.1 / 5.0；支持收发、查看和记录数据。 |
| 协议与波形 | 将协议绑定到设备，支持 Modbus RTU / TCP 本地读写主站及 TCP 模拟从站，查看解析后的实时曲线并记录 CSV；也可按 CSV 内容导入本地 UTF-8 文件进行比较。 |
| 自动化 | 保存命令和发送序列，设置定时发送与自动回复，或使用可选的 Lua 脚本运行器。 |
| 外观与工作区 | 可选择整窗背景图与窗口材质，独立调节组件透明度，支持独立窗口和浅色/深色外观；侧栏收起时悬停图标即可查看功能名称。 |
| 本机 AI 接入 | 本机 MCP 按访问等级和独立能力授权；UDP、Modbus 只读、逐次确认写入及本机模拟器分别独立授权，默认关闭。 |
| 设备工具 | 使用 SMP / MCUmgr 或 Goodix OTA 页面准备升级并核对结果；升级前请确认固件与设备匹配。 |

RTT 支持本地 J-Link 桥接和 USB 探针直连，首次打开默认 USB 自动并自动枚举探针，不会自动连接目标；可自动定位控制块、选择芯片、调试速率及多个 Up 通道，底部区分启用与未启用通道。Windows x64 可在严格限定条件下借助已安装的 J-Link 软件兼容现有 SEGGER 驱动（自动识别标准目录及官方登记的本地自定义安装目录，按实际签名和安全能力验证 DLL，不限定固定软件版本）；可显式选择 probe-rs 或 SEGGER 原厂，Linux/macOS x64/arm64 原厂后端也动态发现并验证官方已安装运行库，为实验性支持（未做实物验收）。ELF/AXF 选档后直接显示解析出的控制块地址。详见 [RTT 使用说明](docs/help/modules/rtt.md)。目前实际硬件验收为 Windows nRF54L15 DK / J-Link，其他平台及探针按各自驱动要求使用。

本地应用诊断记录操作、原因与诊断编号，并对所选 Windows J-Link 接口提供只读驱动检查和配置指南。参见[设置和应用日志](docs/help/modules/settings.md)。

MQTT 3.1.1 和 MQTT 5 均可显式选择 TCP、TLS、WS 或 WSS。MQTT 5 支持 Clean Start、会话过期和高级订阅选项。支持在同一进程内恢复会话，不支持应用重启后接续。

串口另有 [VT100 屏幕](docs/screens/uart/README.md)：在按工作区大小调整行列的深色屏幕中直接收发；切回后仍可使用原收发记录和 HEX 模式。桌面界面使用 GPUI Kit 1.0，运行中的核心组件版本可在[关于页](docs/screens/settings/README.md)查看。

![Janus 绘图工作区](docs/readme/images/waveform.jpg)

*绘图工作区：打开示例 CSV 后，按通道查看波形。也可从设备协议打开实时绘图。*

[串口与 VT100](docs/readme/images/terminal.jpg) · [协议解析](docs/readme/images/protocols.jpg) · [Lua 自动化](docs/readme/images/lua.jpg) · [固件升级](docs/readme/images/ota_goodix.jpg)

本机 MCP 默认关闭。启用后仅监听回环接口，并按你的授权向本机客户端开放工具。详见 [MCP 工具参考](docs/help/modules/mcp-tools.md)。

## 文档与贡献

- [GitHub Wiki（中文）](https://github.com/XiaoPb/janus/wiki) · [English Wiki](https://github.com/XiaoPb/janus/wiki/Home-en) · [应用帮助源文档](docs/help/README.md)


- [用户指南](docs/guides/user-guide.md) · [协议用法](docs/guides/protocol-usage.md) · [实时波形](docs/guides/realtime-waveforms.md)
- [自动化](docs/guides/39-automation-user-guide.md) · [Lua 脚本](docs/guides/38-lua-automation-guide.md) · [固件升级](docs/screens/ota/README.md)
- [文档索引](docs/README.md) · [项目结构](PROJECT_STRUCTURE.md) · [架构](docs/architecture/overview.md) · [开发](docs/guides/development.md) · [测试](docs/guides/testing.md)
- [贡献指南](CONTRIBUTING.md) · [反馈问题](https://github.com/XiaoPb/janus/issues)

Janus 使用 [Apache-2.0](LICENSE) 许可证；第三方组件遵循各自的许可证。

---

## 💜 支持这个项目

Janus 以 Apache-2.0 开源，当前版本免费使用，无需订阅或激活码。**赞助完全自愿，不解锁任何功能。**

如果 Janus 帮你省了调试时间，可以在[爱发电](https://afdian.com/a/xiaopb)请作者喝杯咖啡。赞助将用于真机测试设备与配件、跨平台构建与签名，以及日常维护。

不赞助也没关系。提交带复现步骤的 [Issue](https://github.com/XiaoPb/janus/issues)、分享真实的使用反馈，或把 Janus 推荐给需要的人，都是实实在在的帮助。
