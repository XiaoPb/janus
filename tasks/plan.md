# Implementation Plan: Janus GPUI UI-First Refactor

## 当前执行顺序（2026-12-14）

剩余底层功能优先。按 L0 传输、L1 协议、L2 服务分类提交与验收，再接 L3；录制按钮的实窗复核和其他 UI 截图不阻塞底层。早期阶段编号与“UI 优先”条目保留作为历史，不代表当前依赖。

- 实际串口、录制文件和 TCP 本机回环的验收见 [串口与 TCP 执行记录](../docs/21-uart-backend-execution.md)。
- 下一轮 L0/L1/L2 边界与验收顺序见 [底层实现与验收](../docs/22-backend-implementation.md)。
- 默认继续使用 Mock；要启动真实 UART，需明确指定 `JANUS_BACKEND=hardware`。

## Overview

把旧 Tauri/React 项目 `E:\Code\CPP\combridge-rust` 重构成 GPUI + Rust 原生应用 **Janus**。

**当前路线（2026-12-12 调整）**：先把 **UI 做完整、做精致**，底层只保留「能支撑 UI 的最小真后端」，UI 全部完成后才继续深化底层（BLE、协议脚本、OTA、产测等）。

- Phase 0-3：已完成（骨架、stub 后端、UI 骨架、五个页面首版）。
- Phase 4：只保留 **4.1/4.2/4.4 已完成** 的最小真后端（串口 + 纯文本协议 + 有界绘图缓存）与 **4.3 的设备接入骨架**；其余底层深化**暂停**，等 UI 完成后再回到 4.3+。
- **Phase 6（新增，当前优先）**：UI 完善 —— 统一视觉系统、可复用组件库、五个页面重做/升级、交互与空状态打磨。

## Architecture Decisions

1. **新仓库**：`E:\Code\Rust\janus`，旧仓库 `E:\Code\CPP\combridge-rust` 仅作参考。
2. **crate 分层**：
   - `janus-core`：错误、方向、帧、设备、串口参数等基础类型；
   - `janus-transports`：L0 传输层（已完成 SerialTransport）；
   - `janus-protocols`：L1 协议层（已完成 PlainTextProtocol）；
   - `janus-services`：L2 服务层（AppService/DeviceManager/EventBus/SettingsStore/PlotPipeline）；
   - `janus-ui`：GPUI 入口、主题、窗口、页面；`pages/` 下每个路由一个模块。
3. **UI 框架**：gpui-kit 0.12.0（内含 gpui-component 组件库：Button/Label/Tab/TabBar/Input/Switch/Select/GroupBox/Empty/LineChart 等）。
4. **主题**：`assets/themes/janus-light.json` / `janus-dark.json`，经 `theme::apply` 即时切换；UI 统一走 token（背景/表面/文字/描边/强调色），不散落硬编码色值。
5. **订阅模型**：`janus-services::EventBus`（mpsc），UI 每 100ms 拉取 + `cx.notify()`。
6. **图表**：gpui-kit `LineChart` + `PlotPipeline`（有界、抽稀），不引入 Argus/arke-ui（AGPL）。
7. **后端模式**：`ServiceMode::Hardware`（默认，真实串口）/ `Mock`（`JANUS_BACKEND=mock`），UI 同一套代码两种模式都能跑。

## Progress Snapshot

| 阶段 | 状态 |
|---|---|
| Phase 0 项目骨架 | ✅ 完成 |
| Phase 1 Stub 后端 | ✅ 完成（`cargo test -p janus-services` 24 项通过） |
| Phase 2 UI 骨架 | ✅ 完成（五段布局、双语、路由、设备 Tab） |
| Phase 3 各页面 UI 首版 | ✅ 完成（毛坯版） |
| Phase 4 真后端 | 🟡 4.1/4.2/4.4 完成；4.3 设备接入骨架完成，底层深化**暂缓** |
| **Phase 6 UI 完善** | 🔵 **进行中（当前优先）** |
| Phase 6T 主题系统 | 已排期；全量原型实窗独立验收后开始 |
| Phase 5 打磨与发布 | ⬜ 未开始（字体/窗口持久化/打包/迁移） |

## Task List

### Phase 0: 项目骨架

- [x] **Task 0.1**：创建新仓库 `E:\Code\Rust\janus`（git、`.gitignore`、README、Apache-2.0 LICENSE、workspace、固定 toolchain）
- [x] **Task 0.2**：创建六个 crate 壳（core/transports/protocols/services/tools/ui），固定 gpui-kit 0.12.0
- [x] **Task 0.3**：Hello Window（`cargo build -p janus-ui` 通过，窗口启动）

### Phase 1: Stub 后端（L2 契约）

- [x] **Task 1.1**：`janus-core` 基础类型与单测
- [x] **Task 1.2**：`janus-services` EventBus（过滤、多订阅者、断连清理）
- [x] **Task 1.3**：AppServiceStub（mock 扫描/连接/发送/断开，100ms TextLine + PlotPoint）
- [x] **Task 1.4**：SettingsStore（语言、主题、窗口边界、最近连接；当前内存实现）

### Phase 2: UI 骨架

- [x] **Task 2.1**：主题资源与即时切换
- [x] **Task 2.2**：主窗口五段布局（标题栏、Sidebar、Workspace、StatusBar）
- [x] **Task 2.3**：多语言（en / zh-CN，状态栏切换）
- [x] **Task 2.4**：页面路由与设备 Tab

### Phase 3: 各页面 UI（首版 / 毛坯）

- [x] **Task 3.1**：连接页首版（mock 扫描、连接/断开、设备 Tab）
- [x] **Task 3.2**：终端页首版（实时 TextLine、发送、清空）
- [x] **Task 3.3**：绘图页首版（LineChart、200 点窗口、暂停/清空）
- [x] **Task 3.4**：工具箱页首版（五张占位卡片）
- [x] **Task 3.5**：设置页首版（主题/语言/字号/数据目录，内存设置）

### Phase 4: 真后端（只做支撑 UI 的最小闭环，深度开发暂缓）

- [x] **Task 4.1**：`janus-transports` SerialTransport（端口枚举、打开、读线程、发送、关闭、收发计数；6 项单测）
- [x] **Task 4.2**：`janus-protocols` PlainTextProtocol（跨包按行解码、`\r\n` 归一、超长行兜底、flush；7 项单测）
- [x] **Task 4.3（骨架）**：`janus-services` DeviceManager + AppService 双模式（Hardware/Mock），UI 使用真实端口枚举与重扫
- [x] **Task 4.4**：`janus-services` PlotPipeline（按通道有界缓存 + 抽稀 + 非有限值拒绝；单测覆盖）
- [ ] **Task 4.5（暂缓，UI 完成后）**：协议扩展（GH3036/GH3220/Lua 脚本）、BLE（native/AT）、OTA、产测 —— 待 UI 完成后再排

### Phase 6: UI 完善（当前优先）

统一视觉与组件先行，五个页面并行重做。

- [ ] **Task 6.1**：设计系统与组件基座（颜色/间距/圆角/字号 token、Card/Section/StatTile/Toolbar/EmptyState 等可复用组件、统一卡片与列表样式）
- [ ] **Task 6.2**：连接页完善（端口列表卡片化：端口名/USB 信息/占用状态、扫码按钮与状态、连接参数表单（波特率/数据位/校验/停止位）、最近连接、错误提示与空状态）
- [ ] **Task 6.3**：终端页完善（可滚动多行日志、RX/TX 分色与时间戳、发送输入框（文本/HEX、回车发送、历史命令）、自动滚动开关、清空、收发字节计数）
- [ ] **Task 6.4**：绘图页完善（多通道图例与显隐、暂停/清空/自动缩放、Y 轴范围、采样统计、空状态、图例颜色一致性）
- [ ] **Task 6.5**：工具箱页完善（OTA/产测/回环/缓冲/批处理卡片：图标、描述、状态徽标、「即将上线」明确提示，键盘可达）
- [ ] **Task 6.6**：设置页完善（分组卡片：外观/语言/字号（即时生效）、数据目录、后端模式展示、关于信息）
- [ ] **Task 6.7**：全局壳层完善（Sidebar 图标与选中态、状态栏（后端模式、设备、收发统计、语言/主题）、窗口最小尺寸、可访问性标签、双语补齐）

### Phase 6T: 主题系统（全量 UI 原型验收后）

- [ ] G0：关闭 [原型对齐台账](../docs/16-ui-parity-queue.md) 中所有适用场景；局部配色和隐藏渲染不等于通过。
- [ ] TH-01～06：依据 [主题系统执行计划](../docs/17-theme-system-execution.md) 分步提交 JSON/迁移、主题语义色和对比度、窗口材质、设置与回归。每个发行主题按深浅、五种材质及实际回退做 Windows 实窗截图和独立验收。

### Phase 5: 打磨与发布（UI 和主题验收后）

- [ ] **Task 5.1**：字体资源（等宽字体与回退验证）
- [ ] **Task 5.2**：窗口状态持久化（大小/位置、Sidebar 宽度、最近连接）
- [ ] **Task 5.3**：Windows 打包（单 exe / MSI / NSIS）
- [ ] **Task 5.4**：迁移旧配置（可选）

## Checkpoints

- Phase 0-3：已完成（见上）。
- Phase 4（最小闭环）：真实串口能连、能收行、能发、绘图不涨内存 —— 已完成；深度协议/BLE/OTA 暂缓。
- **Phase 6：五个页面视觉统一、交互完整、双语齐全、无占位毛坯文字。**
- Phase 6T：全部发行主题的实窗证据、材质回退及对比度验收完成。
- Phase 5：发布候选可安装运行。

## Risks and Mitigations

| 风险 | 影响 | 缓解 |
|---|---|---|
| UI 只追求好看但接口不稳，返工 | 中 | 6.1 先定 token/组件，页面只消费组件与 `PageContext` |
| 并行改同一文件冲突 | 高 | 每人只拥有自己的 `pages/<page>.rs`；`main.rs`/`pages/mod.rs`/locales 由 Lead 统一改 |
| 缺少真实硬件导致页面无法验证 | 中 | 保留 `JANUS_BACKEND=mock`，mock 下也能走通全部交互 |
| 真实串口高吞吐卡 UI | 高 | 读线程 + 有界通道 + PlotPipeline 抽稀；页面只取窗口内数据 |
| 旧 AGPL 代码误引入 | 高 | 只借鉴视觉风格，不引用 arke-ui/Argus 源码 |

## Open Questions

- [ ] 是否需要自定义无边框标题栏？
- [ ] 终端页是否需要 HEX 视图与发送？（6.3 先做文本 + HEX 切换）
- [ ] 旧 `combridge-rust` 哪些配置必须迁移（产测模板？协议脚本？）—— 推迟到 Phase 5.4
