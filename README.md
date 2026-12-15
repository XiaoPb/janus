# Janus

Janus 是用 Rust 与 GPUI Kit 构建的桌面调试工具。Windows 是已验证基线；macOS 与 Linux 见[跨平台桌面验收清单](docs/34-cross-platform-desktop.md)。普通启动使用真实设备和网络会话，支持串口、BLE 扫描与 GATT 通信、TCP 客户端和 MQTT。原型和计划中的其他能力以实际接入情况为准。

## 从这里开始

| 想了解什么 | 文档 |
|---|---|
| 产品目标、页面原型和分阶段验收 | [产品需求文档（PRD）](docs/prd/PRD.md) · [v3 · R5.4 原型图谱（R6 PRD 基线）](docs/prd/prototypes/janus-v3.html) |
| 当前阻塞、开发顺序、哪些功能后做 | [实施计划](tasks/plan.md) · [分工、顺序与测试](tasks/execution/01-execution.md) |
| 接下来改什么、怎样算通过 | [验收清单](tasks/todo.md) |
| 主页、紧凑侧栏、调试会话和功能页 | [UI 布局](docs/design_prototype/ui.md) · [视觉与语言](docs/design_prototype/visual-system.md) |
| 波形交互、CSV、采样与测量 | [绘图规格](docs/design_prototype/plot.md) |
| 应用偏好、跨会话默认值与持久化 | [设置规格](docs/design_prototype/settings.md) |
| 数据流、设备扩展与工具 | [架构](docs/design_prototype/architecture.md) · [传输与协议](docs/design_prototype/io.md) · [工具箱](docs/design_prototype/tools.md) |
| 本机 MCP 的配置、权限与接入 | [MCP 规格](docs/design_prototype/mcp.md) |
| 旧版迁移、安装与更新 | [迁移对照](docs/design_prototype/migration.md) · [发布](docs/design_prototype/release.md) |

## 本地验证

需求、原型和执行文档包含历史基线记录；本地 PRD、设计和执行资料被 Git 忽略，不随仓库检出。集成记录见[实施进度](tasks/execution/implementation-progress.md)。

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

[传输会话与订阅方式](docs/l0-sessions.md)记录了应用接口及限制。以下命令只渲染硬件页并执行本机 TCP 回显，不打开串口、不扫描 BLE、不连接公网。

```powershell
cargo run -p janus-ui --locked -- --smoke-hardware
```

模拟数据仅用于显式测试入口，例如设置 `JANUS_BACKEND=mock` 后运行 `cargo run -p janus-ui -- --smoke-mock`。

项目采用 [Apache-2.0](LICENSE)；第三方依赖保留各自许可证。
