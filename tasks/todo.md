# Janus GPUI 重构任务清单

> 路线（2026-12-12 调整）：**先完成 UI，再深化底层**。Phase 4 只保留支撑 UI 的最小真后端，Phase 6 是当前主战场。

## Phase 0: 项目骨架
- [x] Task 0.1：创建新仓库 `E:\Code\Rust\janus`
- [x] Task 0.2：创建六个 crate 壳（core/transports/protocols/services/tools/ui）
- [x] Task 0.3：Hello Window 能弹出

## Checkpoint: Phase 0
- [x] `cargo build -p janus-ui` 无错
- [x] 窗口启动正常

## Phase 1: Stub 后端
- [x] Task 1.1：`janus-core` 基础类型与单测
- [x] Task 1.2：`janus-services` EventBus、过滤与广播测试
- [x] Task 1.3：AppServiceStub（模拟扫描/连接/发送/断开与 100ms 数据事件）
- [x] Task 1.4：SettingsStore（内存实现）

## Checkpoint: Phase 1
- [x] `cargo test -p janus-services` 通过
- [x] UI 能订阅并消费 stub 事件

## Phase 2: UI 骨架
- [x] Task 2.1：主题资源与即时切换
- [x] Task 2.2：主窗口五段布局
- [x] Task 2.3：多语言 en / zh-CN
- [x] Task 2.4：页面路由与设备 Tab

## Checkpoint: Phase 2
- [x] Sidebar + Workspace + StatusBar 完整
- [x] 中英文切换、页面/Tab 切换不崩溃

## Phase 3: 各页面首版（毛坯）
- [x] Task 3.1：连接页首版
- [x] Task 3.2：终端页首版
- [x] Task 3.3：绘图页首版
- [x] Task 3.4：工具箱页首版
- [x] Task 3.5：设置页首版

## Checkpoint: Phase 3
- [x] 五个页面可打开、有数据

## Phase 4: 最小真后端（深度开发暂缓）
- [x] Task 4.1：`janus-transports` SerialTransport（6 项单测）
- [x] Task 4.2：`janus-protocols` PlainTextProtocol（7 项单测）
- [x] Task 4.3：DeviceManager + AppService 双模式（Hardware/Mock）接入 UI
- [x] Task 4.4：PlotPipeline 有界缓存 + 抽稀（单测）
- [ ] Task 4.5：协议扩展 / BLE / OTA / 产测 —— **UI 完成后再做**

## Checkpoint: Phase 4
- [x] 真实串口可连接、收行、发送
- [x] 绘图缓存有上界
- [ ] 深度协议与 BLE —— 缓

## Phase 6: UI 完善（当前优先）
- [ ] Task 6.1：设计系统与可复用组件基座（token + Card/Section/StatTile/Toolbar/EmptyState）
- [ ] Task 6.2：连接页完善（端口列表卡片、连接参数表单、最近连接、错误/空状态）
- [ ] Task 6.3：终端页完善（多行日志、RX/TX 分色、输入框与 HEX 切换、自动滚动、计数）
- [ ] Task 6.4：绘图页完善（图例显隐、Y 轴范围、自动缩放、采样统计、空状态）
- [ ] Task 6.5：工具箱页完善（卡片升级：图标/描述/状态徽标/可访问性）
- [ ] Task 6.6：设置页完善（分组卡片、字号即时生效、后端模式与关于）
- [ ] Task 6.7：壳层完善（Sidebar 图标与选中态、状态栏统计、窗口最小尺寸、可访问性、双语补齐）

## Checkpoint: Phase 6
- [ ] 五个页面视觉统一、无占位毛坯文案
- [ ] 双语齐全、交互完整、mock 模式可走通全部流程
- [ ] `cargo fmt --check` / `cargo clippy --workspace --all-targets` / `cargo test --workspace` 全绿

## Phase 6T: 主题系统（全部适用 UI 原型验收后）
- [ ] G0：独立实窗验收通过后再开始。
- [ ] TH-01～06：执行 [主题系统计划](../docs/17-theme-system-execution.md)，交付全部主题的亮暗、五材质实窗证据与对比度报告。

## Phase 5: 打磨与发布（UI 和主题验收后）
- [ ] Task 5.1：字体资源
- [ ] Task 5.2：窗口状态持久化
- [ ] Task 5.3：Windows 打包
- [ ] Task 5.4：迁移旧配置（可选）
