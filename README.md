# Janus

> Janus 是从 Tauri/React 的 `combridge-rust` 重构成 GPUI + Rust 原生桌面的串口/BLE 调试工具。
> 当前已完成 Phase 0–3 的 stub 后端与可交互 UI；接下来按计划接入真实串口后端。

## 当前状态

- ✅ 项目目录已创建
- ✅ 设计文档已复制到 `docs/`
- ✅ 实施计划已复制到 `tasks/plan.md` 和 `tasks/todo.md`
- ✅ 六 crate Cargo workspace、Rust 1.100.0 工具链和 Apache-2.0 许可证已创建
- ✅ Hello Janus GPUI 窗口已构建并启动，展示 stub 设备连接状态
- ✅ 原创 Janus 图标（PNG/多尺寸 ICO）已生成并嵌入 Windows 可执行文件
- ✅ Phase 1：核心类型、EventBus、AppService stub 与 SettingsStore 已实现并测试
- ✅ Phase 2：五路由主窗口、Fluent Light/Dark 主题、中英文切换和设备 Tab
- ✅ Phase 3：stub 连接/断开、终端收发、LineChart 暂停清空、工具箱占位和设置控件
- ✅ 原创 Janus PNG/多尺寸 ICO 已嵌入 Windows EXE，运行截图确认

## 目录结构

```text
janus/
├── Cargo.toml              # 六 crate workspace
├── README.md               # 本文件
├── assets/
│   ├── themes/             # 主题 JSON 待创建
│   ├── icons/              # Janus PNG/ICO 应用图标
│   └── fonts/              # 字体资源待添加
├── crates/
│   ├── janus-core/         # 基础类型、Error、Transport trait
│   ├── janus-transports/   # Serial/BLE/TCP/CSV 实现
│   ├── janus-protocols/    # 协议注册表、PlainText/GH3036/GH3220/Lua/JSON
│   ├── janus-services/     # AppService、EventBus、PlotPipeline、SettingsStore
│   ├── janus-tools/        # OTA/产测/回环/缓冲/批处理工具
│   └── janus-ui/           # GPUI 入口、主题、窗口、页面
├── docs/                   # 设计文档
├── locales/                # rust-i18n 多语言文件
├── scripts/                # 构建/打包脚本
├── tasks/                  # 实施计划与任务清单
└── tests/                  # 集成测试与 fixtures
```

## 设计文档

按阅读顺序：

1. `docs/01-project-setup.md` — 目录布局与依赖规则
2. `docs/02-architecture.md` — L0-L3 架构与发布订阅薄层
3. `docs/03-transport.md` — 传输层
4. `docs/04-protocol.md` — 协议层
5. `docs/05-services.md` — 应用服务层（含 EventBus）
6. `docs/06-ui-framework.md` — UI 框架与 gpui-kit 组合
7. `docs/07-icons-assets.md` — 图标与资源
8. `docs/08-i18n.md` — 多语言
9. `docs/09-chart.md` — 绘图方案
10. `docs/10-tools.md` — 工具箱
11. `docs/11-migration.md` — 旧代码迁移清单
12. `docs/12-build-packaging.md` — 构建与打包
13. `docs/13-themes.md` — 主题设计与命名

## 实施计划

见 `tasks/plan.md` 和 `tasks/todo.md`。

本次路线：**先做 stub 后端，再做 UI，最后替换真实后端。**

## 构建与运行

需要 Windows 的 Visual Studio 2022 C++ 桌面开发工具（MSVC 与 Windows SDK），以及可用的图形驱动。
Rust 由 [rust-toolchain.toml](rust-toolchain.toml) 固定为 1.100.0；首次构建会下载 GPUI 依赖。

```powershell
cargo build -p janus-ui --locked
cargo run -p janus-ui --locked
```

预期：弹出标题为 Janus 的 960 × 640 窗口，中央显示 **Hello Janus**；关闭最后一个窗口后进程退出。
如果普通终端缺少 C++ 构建环境，请在 **Developer PowerShell for VS 2022** 中运行上述命令。

```powershell
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

当前仅实现项目骨架与 Hello Window。后续按计划先实现 stub 服务契约，再实现 UI 页面，最后接入真实后端。
UI 通过 `janus-services` 访问业务，不直接依赖协议和传输 crate；不引入 arke-ui/Argus 或旧 Tauri/React 代码。
项目源码采用 [Apache-2.0](LICENSE)，第三方依赖保留各自许可证。
