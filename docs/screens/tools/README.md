# 工具箱

在目录选择工具，工具在自己的标签中打开。再次选择同一工具定位已有标签。

本地转换、CRC、编解码与设备任务分开使用。详见 [固件升级](../ota/README.md) 和 [自动化](../automation/README.md)。

## GH3220 离线产测

在工具箱打开 **GH3220 离线产测**。选择 **内置合成夹具**，或分别导入计划 JSON 和夹具 JSON。两份输入的芯片、协议和固件标识匹配后，点击 **运行**。到环境切换步骤时，点击 **确认环境切换** 才继续；也可 **取消**。表格按固定验收顺序显示判定和通道原始值，最终结果在底部状态栏显示。

这里只执行合成夹具，不连接、配置或写入设备，不自动保存夹具或结果，不代表真机通过。

[实现与验收](technical.md) · [页面地图](../README.md)

## 界面与操作图示

![工具箱](../../help/images/tools.jpg)

*从工具箱打开各类独立工具。*

![HEX 转文本](../../help/images/tools-converter.jpg)

*样本 4A 61 6E 75 73 解码为 Janus。*

![离线产测演练](../../help/images/factory.jpg)

*内置合成夹具运行结果，仅表示离线判定，不是硬件验证。*

![CRC 校验](images/tools-crc.jpg)

*ASCII 123456789 的 CRC-16/MODBUS 为 0x4B37；低字节在前为 37 4B。* · [English UI](images/tools-crc-en.jpg)

![波特率计算](images/tools-baud.jpg)

*48 MHz，分频 417，过采样 1，目标 115200 baud；实际 115107.91 baud，偏差 -0.08%。* · [English UI](images/tools-baud-en.jpg)

![计时器](images/tools-timer.jpg)

*启动后计时递增，可暂停和清零。* · [English UI](images/tools-timer-en.jpg)

![文本编解码](images/tools-encoding.jpg)

*输入 Janus Device Debug，查看 HEX、Base64 和二进制。* · [English UI](images/tools-encoding-en.jpg)

更多步骤、示例与排查请见[应用帮助](../../help/modules/tools.md)。
