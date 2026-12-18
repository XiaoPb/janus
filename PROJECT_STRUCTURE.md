# Janus 项目地图

从 [应用入口](README.md) 了解用法，从 [文档索引](docs/README.md) 查专题。以下路径相对仓库根目录。

| 需要改什么 | 从哪里看 | 边界 |
|---|---|---|
| 编译与依赖 | [工作区](Cargo.toml)、[工具链](rust-toolchain.toml) | 默认成员是 janus-ui，不等于全工作区测试 |
| 公共类型与基础逻辑 | [janus-core](crates/janus-core/src) | 不依赖页面 |
| 打开设备、流读写 | [janus-transports](crates/janus-transports/src) | UART、BLE、TCP、MQTT；一次读取不一定是一帧 |
| 解析和命令 | [janus-protocols](crates/janus-protocols/src) | schema 与适配器配套；[旧库来源](docs/architecture/27-legacy-protocol-library-reuse.md) |
| 会话、记录与绘图 | [janus-services](crates/janus-services/src) | AppService、事件、CSV、波形处理和自动化桥接 |
| 工具引擎 | [janus-tools](crates/janus-tools/src)、[Lua](crates/janus-automation-lua/src) | 回环、升级、自动化与可选脚本执行 |
| 页面与交互 | [janus-ui](crates/janus-ui/src)、[页面地图](docs/screens/README.md) | GPUI Kit、窗口、样式、页面状态 |
| 发布 | [桌面流程](.github/workflows/desktop.yml)、[打包](scripts/packaging/README.md) | 原生依赖、产物与验收按平台区分 |

跨模块说明写在 [docs](docs/README.md)。模块许可证和资源声明随原件维护；[开发边界](AGENTS.md) 保留在根目录。
