# MQTT 连接与会话

## 入口与操作

选择 MQTT 3.1.1 或 5，以及 TCP、TLS、WS 或 WSS。WebSocket 填路径（通常 /mqtt），TLS/WSS 选择可信 PEM CA。连接后新建订阅，待 Broker 确认后发布。点击订阅可筛选气泡，颜色和别名可修改。

## 注意事项

EMQX 测试配置只填草稿，不自动连接。不要往公共 Broker 发敏感数据。接收格式只改变预览。MQTT 5 支持会话过期和高级订阅选项。

![MQTT 连接与消息界面](../images/mqtt.jpg)
