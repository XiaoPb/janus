# 版本升级与验收

## 升级前后

1. 确认 [更新通道](../specs/36-updates-and-feedback.md)、当前版本、系统与架构。保留配置和原始数据，不在升级中迁移或覆盖采集文件。
2. 核对 [打包说明](../../scripts/packaging/README.md) 和 [桌面流程](../../.github/workflows/desktop.yml)。安装版与便携版分别核验，Lua Worker 要与主应用配套。
3. 重启后检查存储根目录、语言、主题与原有文件；用本机回显、离线导入与脚本预览验证核心流程。失败时保留原始日志和旧安装包，按版本记录异常。
4. 记录格式：版本与提交 / 平台与打包类型 / 操作与预期 / 实测 / 未测范围 / 脱敏证据。不要把某平台的编译通过视为三平台实测。

这里是桌面应用升级；设备固件另见 [OTA](../screens/ota/README.md)。

## 当前本地验收基线

Windows 本地正式程序 v0.1.0-30c0425，本机开发签名有效；不是新的 GitHub Release。

| 项目 | 已核对的范围 |
|---|---|
| UART VT100 | 80×24 独立只读显示。Windows 中英文原生 Mock 通过；COM6 以 115200、8N1 被动接收 GH3220 日志，截图时 RX 8,080 B、TX 0 B，随后释放串口。 |
| 串口自动化 | COM9/10 虚拟回环服务实测命令序列、分片 ACK、规则匹配及无回显；不代表全部硬件通过。 |
| 内存与 TCP | Windows 隐藏 Debug GUI 工作集中位数约 89.1 MiB（未连接）和 90.2 MiB（两路空闲）；不是可见 Release 的内存数据。慢接收端验证异步队列会拒绝超限；写入超时不代表对端未收到。 |
| 关于与更新 | 核心组件默认折叠，列出构建使用的版本；GPUI Kit 测试驱动仅用于显式启用的隔离调试构建。 |
| 绘图导入 | 单入口选择 CSV/TXT/所有文件，Windows 已实点；macOS/Linux 原生对话框尚未验收。 |

## 历史基线和检查单

早期任务、实现边界和审查结论按原阶段保留，不是当前缺陷清单。另有 [UI 验收场景表](16-ui-parity-scenes.csv)。

- [11 - Janus GPUI 重构：旧代码迁移清单](11-migration.md)
- [12 - Janus GPUI 重构：构建与打包](12-build-packaging.md)
- [Janus Windows UI：可复核的离线验收](14-ui-acceptance.md)
- [Janus 原生 UI 第二轮交接](15-ui-implementation.md)
- [Janus R5.4 视觉对齐与独立验收队列](16-ui-parity-queue.md)
- [18 · 工作区顶部工具栏：跨页面验收清单](18-toolbar-layout-audit.md)
- [19 · GPUI Kit 表单、选择控件审查与改造任务](19-native-form-controls.md)
- [Janus · GPUI Kit 组件审查](20-gpui-kit-component-audit.md)
- [首轮真实 UART：实施与验收](21-uart-backend-execution.md)
- [Janus 底层实现与验收](22-backend-implementation.md)
- [Windows / macOS / Linux 桌面验收](34-cross-platform-desktop.md)
- [Janus R6 · Windows Mock 原生 UI 实施记录](history/implementation-progress.md)
- [Janus v3 实施计划](history/plan.md)
- [Janus v3 验收清单](history/todo.md)
- [文档迁移对照](migration-map.md)
- [Windows 原生材质实验验收（默认关闭）](windows-material-probe.md)
- [Windows 窗口关闭与 UI Automation 回归检查](windows-uia-close.md)

- [GitHub 发布签名与校验 / GitHub release signatures](release-signatures.md)

- [v0.6.8 · 代理 Modbus 写入与模拟器 / Agent Modbus writes and simulator](47-agent-modbus-write-simulator.md)
