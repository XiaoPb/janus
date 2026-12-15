# MQTT：实现与验收

代码入口：[live_mqtt.rs](../../../crates/janus-ui/src/live_mqtt.rs)、[mqtt_workspace.rs](../../../crates/janus-services/src/mqtt_workspace.rs)。

MQTT 3.1.1 的订阅结果以 SUBACK 为准。QoS 0 发布请求返回不等于订阅端已收到。保留标志与连接的 TLS 设置互不替代。

## 回归检查

用独立客户端核对主题、方向、载荷以及证书不匹配时不降级。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
