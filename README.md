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

[查看发布页](https://github.com/XiaoPb/janus/releases) · [v0.7.3 变更说明](docs/releases/v0.7.3.md) · [构建与打包说明](scripts/packaging/README.md)

Windows x64：ZIP / EXE / MSI；macOS Apple Silicon：ZIP / PKG / DMG；Ubuntu 24.04 x64：tar.gz / DEB / AppImage（从 v0.2.0 起）。

Windows Setup 和 MSI 首次安装时可以选择安装目录，后续同类型安装包的更新保留原路径。macOS PKG 支持安装位置选项，ZIP、DMG、AppImage 和 tar.gz 可按需放置；DEB 仍使用系统标准安装目录。

## 功能

### 设备连接与调试

| 模块 | 核心功能 | 支持范围 |
| --- | --- | --- |
| [串口 UART / VT100](docs/screens/uart/README.md) | 文本与 HEX 收发、日志检索、交互式终端 | 波特率自定义、XON/XOFF、RTS/CTS、DTR/RTS、Break 及线路状态 |
| [BLE](docs/help/modules/ble.md) | 设备扫描、GATT 服务与特征值发现、数据收发 | 指定写入特征值、多特征值通知、按来源筛选；标准 GATT 12 服务/34 特征只读解析、仪表盘 |
| [TCP](docs/help/modules/tcp.md) | 客户端连接、服务端监听、多客户端管理 | 每个会话独立收发与记录 |
| [UDP](docs/help/modules/tcp.md) | 单播固定对端、多源监听 | IPv4 / IPv6、报文边界、来源地址、空报文；监听发送需显式配置固定目的端 |
| [RFC 2217](docs/help/modules/rfc2217.md) | 远程串口客户端、串口转发服务端 | 远程串口参数、流控协商、线路状态 |
| [RTT](docs/help/modules/rtt.md) | USB 探针直连、控制块自动定位 / ELF / AXF 解析、多 Up 通道 | Auto、probe-rs、SEGGER Native、J-Link Bridge；支持能力确认后的 probe-rs 复位并重连 |
| [MQTT](docs/help/modules/mqtt.md) | Broker 连接、主题订阅与发布、消息预览 | MQTT 3.1.1 / 5.0；TCP、TLS、WS、WSS；QoS、Retain、进程内会话恢复；MQTT 5 支持 Clean Start、会话过期及高级订阅 |

RTT 首次打开自动枚举 USB 探针，不自动连接目标。原厂模式自动发现并验证已安装的 J-Link 运行库（含 Windows 官方登记的自定义安装目录）。Windows 使用受控兼容回退；Linux/macOS 原厂模式为实验性，尚未真机验收；目前真机验收为 Windows nRF54L15 DK / J-Link。Bridge 使用本地默认通道 0。MQTT 会话恢复不跨应用重启。

### 数据分析、自动化与工具

| 模块 | 核心功能 | 支持范围 |
| --- | --- | --- |
| [设备协议](docs/help/modules/protocols.md) | 协议绑定、规则预览、数据解析、命令与 CSV 录制 | 文本、分隔符、正则、JSON、Wave Text / Regex、JustFloat、Wave Binary、Native Frame（COBS / SLIP + MessagePack / TLV）、GH µProtocol / GH RPC / RPC |
| [Modbus](docs/help/modules/protocols.md) | RTU / TCP 主站、读写寄存器及线圈、TCP 模拟从站 | 读取 FC01–04，写入 FC05/06/15/16；本机模拟器，设备写入需确认 |
| [波形与 CSV](docs/help/modules/plot.md) | 多图实时绘图、大 CSV 离线分析、缩放、悬停读数、统计与导出 | 离线 CSV 使用 UTF-8；每图最多 4 条曲线，支持 X 轴联动、分通道偏移及后台索引 |
| [在线仪表盘](docs/help/modules/dashboard.md) | 多来源实时监控、离线 CSV 回放、数值卡、状态、趋势、频谱、姿态、离线轨迹及只读终端 | 24 列布局、分区、组件独立无效值规则、数据表导出、布局模板导入导出；不发送控制指令 |
| [记录与回放](docs/help/modules/tools.md#记录与回放) | 设备收发录制、离线回放、暂停、单步、导出 | JCAP 与传统 DAT/LOG 录制；JCAP、DAT/IDX 离线回放，不向设备发送数据 |
| [自动化](docs/help/modules/automation.md) | 命令库、定时发送、命令序列、自动回复 | 指定设备和收发线路，支持响应匹配与任务控制 |
| [Lua 脚本](docs/guides/lua/zh-CN/README.md) | 多设备协同、协议调用、定制自动化 | 独立 Lua Worker，正式发行默认包含；按运行权限操作 |
| [本机 MCP](docs/help/modules/mcp-tools.md) | AI 客户端接入、设备查询、管理、收发与自动化 | 默认关闭、仅回环监听；分级授权，UDP / Modbus 等能力独立启用，Modbus 写入逐次人工确认 |
| [固件升级](docs/screens/ota/README.md) | 固件包检查、版本读取、升级传输与进度 | BLE SMP / MCUmgr、Goodix DFU；需匹配实际设备 |
| [GH3220 离线产测](docs/help/modules/factory.md) | 产测流程演练、阈值配置、结果判定 | 合成样例或 JSON 测试计划与样例；不控制真实硬件 |
| [工具箱](docs/help/modules/tools.md) | HEX、CRC、文本编解码、波特率计算、计时器 | 本地转换、CRC-16/MODBUS、Base64、时钟与分频误差计算 |
| [工作区与外观](docs/help/modules/workspace.md) | 多会话标签、独立窗口、搜索、浅色/深色与整窗背景 | 窗口材质、组件透明度、折叠栏提示；桌面使用 GPUI Kit 1.0（[组件版本](docs/screens/settings/README.md)） |
| [设置与诊断](docs/help/modules/settings.md) | 本地存储配置、统一通知、应用诊断日志 | 操作原因与诊断编号、Windows J-Link 只读驱动检测 |

![Janus 在线仪表盘](docs/help/images/dashboard-gallery-overview.jpg)

*在线仪表盘：v0.7.2 对应功能的 Windows Release 验证界面、本机 TCP 合成数据，按字段组合多种组件。[更多实际界面与设置说明](docs/readme/gallery.md#在线仪表盘)。*

![Janus 绘图工作区](docs/readme/images/waveform.jpg)

*绘图工作区：打开示例 CSV 后，按通道查看波形。也可从设备协议打开实时绘图。*

[串口与 VT100](docs/readme/images/terminal.jpg) · [协议解析](docs/readme/images/protocols.jpg) · [Lua 自动化](docs/readme/images/lua.jpg) · [固件升级](docs/readme/images/ota_goodix.jpg)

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
