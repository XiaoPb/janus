# MQTT

填写 Broker、端口和客户端 ID；TLS 模式选择 PEM CA。连接后订阅精确主题，确认订阅结果，再向目标主题发布。

区分自己发布的 TX 与经 Broker 返回的 RX。验证时用隔离测试主题，不要把设备报文发往公共主题。

[实现与验收](technical.md) · [页面地图](../README.md)
