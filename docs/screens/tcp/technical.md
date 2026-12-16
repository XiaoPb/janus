# TCP：实现与验收

代码入口：[tcp_address.rs](../../../crates/janus-ui/src/tcp_address.rs)、[form.rs](../../../crates/janus-ui/src/pages/connect/form.rs)。

地址草稿与已建立会话分离。TCP 是连续流，不以一次 read 为消息边界；连接重建后不得继承旧残帧。

服务端 UI：[live_tcp_server.rs](../../../crates/janus-ui/src/live_tcp_server.rs)。监听 Tab 不是设备会话；已接受连接以真实 `SessionKey` 进入现有终端和连续流处理，没有广播路径。只绑定显式的单播地址，不接受通配、多播或广播。客户端远端端口可能每次变化，不是可持久化的自动化设备身份。

## 回归检查

用 `127.0.0.1:0` 启动监听，连接两个本地客户端，分别发送不同数据并确认各自 TAB；从任一客户端 TAB 发送，只应抵达对应客户端。断开一个连接应保留监听与另一连接，停止监听后不再接受连接，端口应释放。

本机分别送两段半帧及一段多帧，检查解析结果、断开和重新连接。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
