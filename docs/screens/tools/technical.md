# 工具箱：实现与验收

代码入口：[catalog.rs](../../../crates/janus-ui/src/pages/tools/catalog.rs)、[jobs.rs](../../../crates/janus-ui/src/pages/tools/jobs.rs)。

目录负责工具路由，任务状态与工具页切换分离。模拟及本地运算结果不构成设备执行证据。

## 回归检查

对比同工具重复打开、不同工具切换与关闭分窗；同时核对结果仍属于原任务。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
