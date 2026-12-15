# Janus 文档入口

开发规则先读 [AGENTS.md](../AGENTS.md)。同一主题以最新可验证的代码和验收记录为准；旧方案不是当前运行行为。

| 用途 | 文档 |
| --- | --- |
| 上手与运行 | [README](../README.md)、[项目初始化](01-project-setup.md)、[构建打包](12-build-packaging.md) |
| 设备协议 | [八种通用解析格式：选型、配置、试解样本与绘图](protocol-usage.md) |
| 产品与交互 | [PRD](prd/PRD.md)、[UI 与原型](design_prototype/ui.md)、[视觉规范](design_prototype/visual-system.md)、[MCP 设计](design_prototype/mcp.md)、[MCP 策略示例](examples/mcp-policy.example.json) |
| 设计边界 | [分层架构](02-architecture.md)、[传输](03-transport.md)、[协议](04-protocol.md)、[应用服务](05-services.md)、[UI 框架](06-ui-framework.md)、[多语言](08-i18n.md)、[绘图](09-chart.md)、[工具箱](10-tools.md) |
| 更新与反馈 | [检查更新、反馈与发布边界](36-updates-and-feedback.md) |
| OTA 接入计划 | [双协议接入、页面布局与分期验收](32-ota-integration-plan.md) |
| 设备自动化执行计划 | [定时发送、命令序列、自动回复与 Lua](37-automation-execution-plan.md) |
| 自动化使用指南 | [定时发送、命令与自动回复](39-automation-user-guide.md) · [Lua 脚本手册与 API](38-lua-automation-guide.md) |
| 存储与运行日志 | [统一根目录、日志等级、迁移和验证边界](33-unified-storage-and-runtime-logging.md) |
| 当前通讯实现与验收 | [统一 L0 会话与真实端点记录](l0-sessions.md)。按条区分服务测试、实际通讯和界面验证 |
| 执行与 UI 验收 | [总计划](../tasks/plan.md)、[任务清单](../tasks/todo.md)、[执行进度](../tasks/execution/implementation-progress.md)、[UI 验收](14-ui-acceptance.md)、[实现边界](15-ui-implementation.md)、[原型差异队列](16-ui-parity-queue.md) |
| 主题与组件 | [主题执行](17-theme-system-execution.md)、[Tabler Icons](18-tabler-icons.md)、[工具栏审查](18-toolbar-layout-audit.md)、[原生表单](19-native-form-controls.md)、[GPUI Kit 组件审查](20-gpui-kit-component-audit.md) |
| 诊断记录 | [Windows 窗口材质](windows-material-probe.md)、[Windows UIA 关闭问题](windows-uia-close.md) |
| 历史参考 | [旧迁移计划](11-migration.md)、[旧主题设想](13-themes.md)、[早期图标方案](07-icons-assets.md)、[早期串口验收](21-uart-backend-execution.md)、[早期后端验收](22-backend-implementation.md) |

## 保留和清理

- 保留需求、原型、交互/架构设计、执行计划和可重放的验收记录。旧主题、Remix 图标计划和早期通讯说明保留为历史，不能覆盖当前实现。
- 本机的 `docs/prd/`、`docs/design_prototype/` 和未跟踪的 `tasks/execution/` 文件包含独有需求及验收素材。它们目前不随 Git 历史备份；迁移或清理前须单独备份并核对。本页指向这些资料供本机阅读。
- 已移除到不存在的 `docs/design-system/` 的导航和旧双技术路线入口；Arke 是对照参考，Janus 使用 GPUI Kit。未发现可直接删除的重复文档。
