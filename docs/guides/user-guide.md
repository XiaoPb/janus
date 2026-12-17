# 首次使用 Janus

## 不连设备也能看波形

进入 [绘图](../screens/plot/README.md)，点「打开 CSV」。系统选档器默认筛选 CSV，可切换 TXT 或所有文件；三档都按 CSV 内容解析本地 UTF-8 文件（最多 8 MiB）。若说明行被当成表头，在当前标签调整跳过行数并重载。检查列名和图例，再添加图表或手动选列。多个文件可分别打开，拖出标签对照，关闭独立窗口返回主窗口。

## 从会话到协议数据

1. 按设备选择 [串口](../screens/uart/README.md)、[蓝牙](../screens/ble/README.md)、[TCP](../screens/tcp/README.md) 或 [MQTT](../screens/mqtt/README.md)。先确认原始收发，避免把编码不匹配当成掉线。
2. 串口、蓝牙和 TCP 可从设备侧栏或 [设备协议](../screens/protocols/README.md) 绑定。普通数值行先按 [协议指南](protocol-usage.md) 试解；GH 设备按固件协议选择，不能仅凭相似帧头判断。
3. 绘图页选择协议数据源和功能。若没有曲线，依次核对 RX 计数、BLE 特征、帧格式、功能是否启用、所选列是否有有效数值。
4. 在 [设置](../screens/settings/README.md) 选择存储根目录。解析后的 CSV 在 `data/<功能>/`，原始收发记录在 `log/<类型>/`，诊断日志在 `log/app/`。切换目录后重新开始录制，旧文件不会迁移。

串口会话可在工具栏打开 [VT100 屏幕](../screens/uart/README.md)，查看含光标控制的输出。在屏幕内直接键入发送，回显由设备决定。此模式下隐藏发送框和仅对日志有效的控件；切回去可以继续查看文本或 HEX 日志，并恢复原发送草稿。

## 重复操作

单条循环直接使用会话发送区，切换标签不等于停止。多条命令、自动回复见 [自动化指南](39-automation-user-guide.md)。需要条件处理时先看 [Lua 脚本规则](38-lua-automation-guide.md)。升级前阅读 [固件检查步骤](../screens/ota/README.md)。
