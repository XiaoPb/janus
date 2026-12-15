# TCP 客户端：实现与验收

代码入口：[tcp_address.rs](../../../crates/janus-ui/src/tcp_address.rs)、[form.rs](../../../crates/janus-ui/src/pages/connect/form.rs)。

地址草稿与已建立会话分离。TCP 是连续流，不以一次 read 为消息边界；连接重建后不得继承旧残帧。

## 回归检查

本机分别送两段半帧及一段多帧，检查解析结果、断开和重新连接。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
