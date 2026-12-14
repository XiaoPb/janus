# Janus

Janus 是用 Rust 与 GPUI Kit 构建的 Windows 桌面调试工具。普通启动使用真实设备和网络会话，支持串口、BLE 广播扫描、TCP 本机回环和 MQTT TLS。原型和计划中的其他能力以实际接入情况为准。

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

普通启动使用硬件模式。若当前 PowerShell 曾为测试设置 `JANUS_BACKEND=mock`，请先移除该变量。

```powershell
Remove-Item Env:JANUS_BACKEND -ErrorAction SilentlyContinue
cargo run -p janus-ui --locked
```

- 串口页选择实际端口，按需打开多个会话。虚拟串口对可从 COM9 发送，在 COM10 接收。
- BLE 页点击“扫描 10 秒”，查看去重后的设备、名称和信号强度。此入口只扫描，不连接。
- TCP 页输入本机监听地址或点击“本机回显测试”。后者临时绑定独立的 127.0.0.1 端口，字节经过实际套接字往返。
- MQTT 页默认连接 `broker.emqx.io:8883`。可填写 PEM 格式 CA 文件路径，或在启动前设置 `JANUS_EMQX_CA`。连接后订阅唯一 Topic，等待 SUBACK，再发布非敏感测试文本，核对独立的 TX 和 RX。支持 MQTT 3.1.1、精确 Topic、QoS 0。不会回退到明文连接。

[传输会话与订阅方式](docs/l0-sessions.md)记录了应用接口及限制。以下命令只渲染硬件页并执行本机 TCP 回显，不打开串口、不扫描 BLE、不连接公网。

```powershell
cargo run -p janus-ui --locked -- --smoke-hardware
```

模拟数据仅用于显式测试入口，例如设置 `JANUS_BACKEND=mock` 后运行 `cargo run -p janus-ui -- --smoke-mock`。

项目采用 [Apache-2.0](LICENSE)；第三方依赖保留各自许可证。
