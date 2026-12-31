# Janus 文档索引

[项目首页](../README.md) · [English](readme/en.md) · [项目地图](../PROJECT_STRUCTURE.md) · [贡献入口](../CONTRIBUTING.md)

[应用帮助（中文）](help/README.md) · [In-app help (English)](help/en.md) · [功能图集](readme/gallery.md) · [Feature gallery](readme/gallery.en.md)

## 按任务查找

| 目标 | 文档 |
|---|---|
| 第一次使用 | [用户指南](guides/user-guide.md) · [全部页面及实现](screens/README.md) |
| 解析与绘图 | [协议格式与解析](guides/protocol-usage.md) · [实时波形与离线 CSV](guides/realtime-waveforms.md) |
| 自动化 | [命令、序列与回复](guides/39-automation-user-guide.md) · [Lua 脚本规则与 API](guides/38-lua-automation-guide.md) |
| 开发和验证 | [开发](guides/development.md) · [测试](guides/testing.md) · [仓库规则](../AGENTS.md) |
| 设计与发布 | [规格与计划](specs/README.md) · [升级及验收](upgrade/README.md) · [打包](../scripts/packaging/README.md) · [v0.7.1 变更说明](releases/v0.7.1.md) |
| Microsoft Store / MSIX | [上架与送审资料](store/README.md) · [隐私说明](store/privacy.md) · [Privacy policy](store/privacy.en.md) |
| 查旧文件 | [路径迁移对照](upgrade/migration-map.md) |

## 架构

以 [运行架构](architecture/overview.md) 和 [外部集成](architecture/integrations.md) 为起点。下列编号资料保留早期设计背景，实际行为以当前代码及同版本验收记录为准。

- [02 - Janus GPUI 重构：整体架构与边界](architecture/02-architecture.md)
- [03 - Janus GPUI 重构：传输层（L0）](architecture/03-transport.md)
- [04 - Janus GPUI 重构：协议层（L1）](architecture/04-protocol.md)
- [05 - Janus GPUI 重构：应用服务层（L2）](architecture/05-services.md)
- [06 - Janus GPUI 重构：UI 框架与主题](architecture/06-ui-framework.md)
- [27 · 旧 GH 协议库复用评估](architecture/27-legacy-protocol-library-reuse.md)
- [集成边界](architecture/integrations.md)
- [L0 传输会话](architecture/l0-sessions.md)
- [Janus 运行架构](architecture/overview.md)

## 资料维护

页面说明按操作与技术分开。早期 Remix 计划不替代当前 Tabler 规范。历史原型、PRD 和部分执行素材位于本地忽略目录 `docs/prd/`、`docs/design_prototype/`、`tasks/execution/`；它们不随克隆分发，不作为公开导航依赖。迁移机器前单独备份。
