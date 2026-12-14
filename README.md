# Janus

Janus 是用 Rust 与 GPUI Kit 构建的桌面调试工具。面向 Windows。v3 先以模拟应用服务完成前端：CSV 多图分析、UART/BLE/TCP/MQTT 多会话调试与实时记录、协议映射与实时绘图，再分批替换真实后端。原型和计划不代表这些功能已可运行。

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

检查通过后，在单独的 PowerShell 会话用模拟设备看界面，不需要接串口：

```powershell
$env:JANUS_BACKEND = "mock"
cargo run -p janus-ui --locked
```

未设置 `JANUS_BACKEND` 时默认使用真实串口。切回硬件模式可在当前会话执行 `$env:JANUS_BACKEND = "hardware"` 后重新启动。原型是目标布局，当前构建状态见[实施计划](tasks/plan.md)。

项目采用 [Apache-2.0](LICENSE)；第三方依赖保留各自许可证。
