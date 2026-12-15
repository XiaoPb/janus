# 内置 AT 命令库与模拟回复库

进入「工具箱 → 自动化」，在「命令与序列」的文件下拉中选择对应的 `*-commands.json`。同一型号和版本的模拟回复在「自动回复」的 `*-rules.json` 中。Janus 在首次使用存储根目录时安装文件；已安装旧版默认文件的根目录会补装本批 AT 文件，不覆盖同名文件，也不会把不同套指令合并进一个库。

## 版本对照

| 设备 | 本库依据 | 文件前缀 | 发送行尾 |
|---|---|---|---|
| Espressif ESP8266 | [ESP-AT v2.2.0.0，ESP8266 手册](https://docs.espressif.com/projects/esp-at/en/release-v2.2.0.0_esp8266/AT_Command_Set/index.html) | `at-esp8266-esp-at-v2.2.0.0` | CRLF |
| Espressif ESP32 | [ESP-AT v4.1.0.0，ESP32 手册](https://docs.espressif.com/projects/esp-at/en/release-v4.1.0.0/esp32/AT_Command_Set/index.html) | `at-esp32-esp-at-v4.1.0.0` | CRLF |
| SIMCom SIM800 系列 | [SIM800 AT Command Manual V1.12，厂商下载页](https://www.simcom.com/product/SIM800.html)（[原厂手册镜像](https://www.makerfabs.com/desfile/files/SIM800_Series_AT_Command_Manual_V1.12.pdf)） | `at-sim800-v1.12` | CR |
| SIMCom SIM7500/SIM7600 | [SIM7500/SIM7600 AT Command Manual V3.00，厂商下载页](https://www.simcom.com/product/SIM7600.html)（[原厂手册 PDF 镜像](https://robu-prod-media.s3.ap-south-1.amazonaws.com/uploads/2022/04/SIM7500_SIM7600_Series_AT_Command_Manual_V3.00.pdf)） | `at-sim7600-v3.00` | CR |
| Quectel EC25/EC21 | [EC25/EC21 AT Commands Manual V1.3](https://quectel.com/content/uploads/2021/03/Quectel_EC25EC21_AT_Commands_Manual_V1.3.pdf) | `at-quectel-ec25-v1.3` | CR |
| Quectel BG96 | [BG96 AT Commands Manual V2.3](https://forums.quectel.com/uploads/short-url/klIw0FKb5pjsRCSRPgxpQRYGMbe.pdf) | `at-quectel-bg96-v2.3` | CR |

ESP-AT 表中用的是固件发行版；蜂窝模块表中用的是 AT 手册版本，不是设备上报的固件版本。用设备标识和版本查询核对型号、固件及分支后再选择库。同样的指令拼写也可能因型号、固件构建选项、SIM 或注册状态而返回不同结果。ESP8266 这套是 ESP-AT，不适用于旧版 NONOS-AT；也不把 ESP32-C3、ESP32-S2 等其他目标视为同一个型号。

## 使用方法

1. 连接设备，在「命令与序列」中选匹配的库。先用 `AT` 确认通信，再执行版本、串口、Wi-Fi 或蜂窝状态的诊断查询。命令已设好默认行尾；如果设备改过行尾参数，以设备设置为准。这里精选常用查询，不是厂商全部指令；不含发短信、拨号、重启、改网络配置或写入设备的命令。
2. 模拟时，用独立回环或测试串口作为模拟端，在「自动回复」选择同版本的规则文件，按需另存、绑定到测试会话并启用。所有内置规则默认关闭、无设备绑定。回复是固定的模拟值，不表示读到了真实固件、网络或 SIM 状态。规则按请求字节和对应行尾匹配，不替代完整的 AT 行协议解析；不要在连接真实模组的串口上启用这些模拟回复，也不要把不同版本的规则同时绑定到一个测试会话。
3. 默认原文件保存在 `<root>/scripts/commands/` 与 `<root>/scripts/rules/`；只选择不会写文件或运行。要修改并保存时，另存为当前工作库条目。详见 [自动化使用指南](39-automation-user-guide.md)。
