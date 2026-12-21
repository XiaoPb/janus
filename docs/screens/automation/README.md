# 自动化与 Lua

设备入口保留当前会话，可选内置 AT 指令包并预览后发送一次。工具箱进入完整工作区：宽窗并排显示设备列表和编辑器，窄窗通过设备选择与运行总览切换。切换编辑对象不会移动或停止已运行任务。选定路由后配置定时发送、命令序列或自动回复。先检查编码、行尾、校验及次数。

Lua 先检查源码，再用离线输入预览 TX。实机运行按任务授权。详见 [自动化操作](../../guides/39-automation-user-guide.md) 与 [Lua API、限制和样例](../../guides/38-lua-automation-guide.md)。

[实现与验收](technical.md) · [页面地图](../README.md)

## 界面与操作图示

![设备自动化](../../help/images/automation.jpg)

*先选会话和任务，再配置参数。*

![定时发送的串口回环记录](../../help/images/automation-log.jpg)

*实际回环记录示例：PING/PONG。*

![自动回复配置](../../help/images/automation-reply.jpg)

*配置匹配规则和应答字节。*

![Lua 离线预览](../../help/images/lua.jpg)

*加载 preview-ping.lua，使用 PING 输入开展离线预览，不实际发送。*

![命令库与序列](images/automation-sequence.jpg)

*选择本地命令 PING 并核对格式及编码；图示为编辑状态，未执行序列。* · [English UI](images/automation-sequence-en.jpg)

更多步骤、示例与排查请见[应用帮助](../../help/modules/automation.md)。
