# TCP：实现与验收

代码入口：[tcp_address.rs](../../../crates/janus-ui/src/tcp_address.rs)、[form.rs](../../../crates/janus-ui/src/pages/connect/form.rs)。

地址草稿与已建立会话分离。TCP 是连续流，不以一次 read 为消息边界；连接重建后不得继承旧残帧。

服务端 UI：[live_tcp_server.rs](../../../crates/janus-ui/src/live_tcp_server.rs)。监听 Tab 不是设备会话；已接受连接以真实 `SessionKey` 进入现有终端和连续流处理，没有广播路径。只绑定显式的单播地址，不接受通配、多播或广播。客户端远端端口可能每次变化，不是可持久化的自动化设备身份。

RFC 2217 客户端：[live_rfc2217.rs](../../../crates/janus-ui/src/live_rfc2217.rs) 独立保存草稿，`NetworkTarget::Rfc2217` 在后台解析地址并由 L0 握手；DNS 的多个地址只在尚未连通 TCP 时尝试，开始协商后失败即关闭。RFC 2217 不加密、也不验证端点身份。只有波特率、数据位、校验位与停止位均获得应答才建立会话。标准 TCP 终端只消费剥离 Telnet 控制帧后的字节，不回退到原始 TCP。此阶段不提供会话中重配置或流控选择，不为 RFC 2217 复用 Raw TCP 已保存的自动化设备身份。

## 回归检查

用 `127.0.0.1:0` 启动监听，连接两个本地客户端，分别发送不同数据并确认各自 TAB；从任一客户端 TAB 发送，只应抵达对应客户端。断开一个连接应保留监听与另一连接，停止监听后不再接受连接，端口应释放。

本机分别送两段半帧及一段多帧，检查解析结果、断开和重新连接。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
