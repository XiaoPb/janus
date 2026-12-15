# 集成边界

| 集成 | 入口 | 数据与失败处理 |
|---|---|---|
| 系统端点 | [传输层](../../crates/janus-transports/src) | 枚举不等于连接。区分权限、设备消失、对端拒绝与读写超时。 |
| GH 协议库 | [旧库复用记录](27-legacy-protocol-library-reuse.md) | 原库维护线格式，Janus 适配会话、样本及命令。协议选择错误时先核对固件，不凭包头切换。 |
| BLE 固件升级 | [OTA](../screens/ota/technical.md) | 通过已选 GATT 路由工作。阶段进度与重连后的版本验收分开。 |
| 可选 Lua 进程 | [脚本手册](../guides/38-lua-automation-guide.md) | 宿主绑定本次会话、授予读写权限并控制资源；预览不向传输层发送。缺 Worker 不影响基础自动化。 |
| 文件系统 | [存储规则](../specs/33-unified-storage-and-runtime-logging.md) | 目录选择、打开文件管理器和实际写入分别验证；检查应用日志与目标目录权限。 |
| 更新和反馈 | [更新来源](../specs/36-updates-and-feedback.md) | 更新从 GitHub Releases 查询；反馈材料由用户核对后提交，不将收发数据作为检查更新的参数。 |

[MCP 策略样例](../examples/mcp-policy.example.json) 是配置参考，不代表已启动 MCP 服务或已授予设备访问权。
