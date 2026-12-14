# Janus GPUI 重构文档目录

> 本目录集中存放 Janus 从 Tauri/React 重构成 GPUI + Rust 原生应用的全部设计文档。
> 与 `docs/design-system/`（Arke/arke-ui/Argus 分析）互补：那边讲「可参考什么」，这边讲「Janus 怎么做」。

---

## 文档清单

| 编号 | 文档 | 内容 | 何时读 |
|---|---|---|---|
| 01 | [01-project-setup.md](01-project-setup.md) | 新建仓库还是原地重构、目录布局、crate 分层、依赖规则 | 开始重构前 |
| 02 | [02-architecture.md](02-architecture.md) | L0/L1/L2/L3 架构、数据流、边界、错误链 | 定架构时 |
| 03 | [03-transport.md](03-transport.md) | L0 传输层：串口/BLE/TCP/CSV 回放 | 实现传输时 |
| 04 | [04-protocol.md](04-protocol.md) | L1 协议层：注册表、PlainText/GH3036/GH3220/Lua/JSON | 实现协议时 |
| 05 | [05-services.md](05-services.md) | L2 应用服务：AppService、DeviceManager、EventBus、PlotPipeline、SettingsStore | 实现业务中台时 |
| 06 | [06-ui-framework.md](06-ui-framework.md) | L3 UI：gpui-kit 组合实现 Arke 风格、主题、布局、组件映射 | 实现 UI 时 |
| 07 | [07-icons-assets.md](07-icons-assets.md) | 图标资源方案：gpui-kit 内置图标、自定义 SVG、应用图标、字体 | 准备资源时 |
| 08 | [08-i18n.md](08-i18n.md) | 多语言方案：rust-i18n、locale 文件、切换语言、旧翻译迁移 | 做多语言时 |
| 09 | [09-chart.md](09-chart.md) | 绘图方案：gpui-kit Chart 实时/历史、降采样、必要时接 Argus 核心 | 实现图表时 |
| 10 | [10-tools.md](10-tools.md) | 工具箱：OTA/产测/回环测速/数据缓冲/脚本批处理 | 实现工具箱时 |
| 11 | [11-migration.md](11-migration.md) | 旧代码迁移策略：哪些搬走、哪些重写、迁移顺序、checklist | 迁移阶段 |
| 12 | [12-build-packaging.md](12-build-packaging.md) | 构建、打包、签名、自动更新、与旧 Tauri app 的发布策略 | 发布前 |
| 13 | [13-themes.md](13-themes.md) | 主题视觉设想（历史参考） | 设计主题时 |
| 16 | [16-ui-parity-queue.md](16-ui-parity-queue.md) | 原型对齐、实窗证据和独立审查 | 当前优先 |
| 17 | [17-theme-system-execution.md](17-theme-system-execution.md) | JSON 主题、五种材质、可访问性和逐主题实窗矩阵 | 全部适用原型验收后 |
| 20 | [20-gpui-kit-component-audit.md](20-gpui-kit-component-audit.md) | 全局原生组件、复用边界、连接单选与验收 | UI 实现与审查 |
| 21 | [21-uart-backend-execution.md](21-uart-backend-execution.md) | 真实串口首轮接入、COM9/COM10 复测和后续边界 | 后端迁移与验收 |
| 22 | [22-backend-implementation.md](22-backend-implementation.md) | BLE、MQTT、CSV、RPC 和事件订阅的底层边界与验证 | 底层接入及服务集成 |

---

## 两条技术路线

### 路线 A：gpui-kit 风格（推荐快速落地）
- UI 全用 gpui-kit 组件组合；
- 主题参考 Arke，但用 gpui-kit `ThemeConfig` 实现；
- 图表先用 gpui-kit Chart + L2 降采样；
- 新仓库许可证可独立选择 Apache-2.0。

阅读顺序：
```
01 → 02 → 03 → 04 → 05 → 06 → 07 → 08 → 09 → 10 → 11 → 12
```

### 路线 B：arke-ui 风格（长期可控）
- 通用组件用 Arke 自研 `arke-ui`；
- 图表按 12 号文档把 Argus 自研核心接入 arke-ui；
- 新仓库会继承 AGPL 约束。

阅读顺序：
```
01 → 02 → 03 → 04 → 05 →（参考 docs/design-system/18 改 UI）→ 07 → 08 → 09 → 10 → 11 → 12
```

---

## 关键外部参考

- `docs/design-system/21-gpui-kit-vs-arke-ui.md` — gpui-kit 与 arke-ui 的关系澄清
- `docs/design-system/22-arke-ui-vs-gpui-kit-replace-assessment.md` — 替换 arke-ui 的评估
- `docs/design-system/23-license-agpl-vs-apache.md` — 许可证影响
- `docs/design-system/24-gpui-kit-arke-style-mapping.md` — gpui-kit 组合实现 Arke 风格
- `docs/design-system/25-gpui-kit-chart-vs-argus.md` — gpui-kit Chart 与 Argus 图表对比
- `docs/design-system/26-janus-restructure-plan.md` — 重构方式与目录框架
