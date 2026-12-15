# 蓝牙 BLE：实现与验收

代码入口：[live_ble_terminal.rs](../../../crates/janus-ui/src/live_ble_terminal.rs)、[session_sidebar.rs](../../../crates/janus-ui/src/pages/connect/session_sidebar.rs)。

扫描由服务层管理；GATT 路由依赖服务和特征，不能以显示名称代替设备标识。通知分片先按路由隔离，再交协议解码。

## 回归检查

验证扫描时列表更新、不同 RX 的记录筛选和切换 TX 后的目标。离线夹具不证明真机可订阅。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
