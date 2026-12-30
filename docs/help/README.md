# Janus 帮助

[English](en.md)

从左侧按模块查阅操作步骤；点击主窗口顶栏的帮助图标，或从「设置 → 关于与更新 → 打开帮助」进入，无需联网。图示随当前界面更新，展示 Windows 实际窗口及操作；绘图例使用示例 CSV。

## 按任务查找

| 想做什么 | 从哪里开始 |
| --- | --- |
| 验证收发是否通 | [串口与 VT100](modules/uart.md)、[BLE](modules/ble.md)、[TCP](modules/tcp.md)或 [MQTT](modules/mqtt.md) |
| 让网络客户端操作串口参数 | [RFC 2217](modules/rfc2217.md)。普通 TCP 只传输字节，不协商串口参数。 |
| 从收到的字节中提取数值 | [设备协议与记录](modules/protocols.md)。先对照数据类型、行结束符、分隔符或二进制字节序。 |
| 打开文件或实时波形并做测量 | [绘图与 CSV](modules/plot.md)。本地 CSV 图和实时协议图不需要反复切换页面。 |
| 对多个实时数据源搭建监控布局 | [在线仪表盘](modules/dashboard.md)。按字段添加卡片、配置分区、无效值过滤及布局模板。 |
| 复用测试步骤 | [自动化](modules/automation.md) 与 [Lua 指南](../guides/lua/zh-CN/README.md) |
| 核对设备固件或产测结果 | [固件升级](modules/ota.md)与 [GH3220 离线产测](modules/factory.md)；离线结果不代表真机通过。 |

本指南以随当前 Janus 版本附带的功能为准；安装与升级请参阅[关于、更新与反馈](modules/updates.md)。较早的安装包若没有顶栏帮助图标，仍可从「关于与更新」进入。

## 工作区

- [工作区与快捷键](modules/workspace.md)

## 设备连接

- [串口与 VT100](modules/uart.md)
- [蓝牙 BLE](modules/ble.md)
- [TCP 客户端与服务端](modules/tcp.md)
- [RTT](modules/rtt.md)
- [RFC 2217](modules/rfc2217.md)
- [MQTT 连接与消息](modules/mqtt.md)

## 协议与绘图

- [设备协议与记录](modules/protocols.md)
- [协议测试用例](modules/protocol-tests.md)
- [绘图与 CSV](modules/plot.md)
- [在线仪表盘](modules/dashboard.md)

## 自动化

- [定时、序列与回复](modules/automation.md)
- [Lua 使用指南](../guides/lua/zh-CN/README.md)
- [Lua API 参考](../guides/lua/zh-CN/api.md)

## 工具与升级

- [工具箱](modules/tools.md)
- [固件升级](modules/ota.md)
- [GH3220 离线产测](modules/factory.md)

## 设置与更新

- [设置与存储](modules/settings.md)
- [Janus MCP 工具参考](modules/mcp-tools.md)
- [关于、更新与反馈](modules/updates.md)
