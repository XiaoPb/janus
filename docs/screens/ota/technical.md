# 固件升级：实现与验收

代码入口：[ota.rs](../../../crates/janus-ui/src/pages/tools/ota.rs)、[ota](../../../crates/janus-tools/src/ota)。

SMP 区分镜像上传、状态检查、激活与重启；Goodix 区分 FastService 和普通路径。升级期间由任务独占目标 GATT。见 [接入与验收](../../specs/32-ota-integration-plan.md)。

## 回归检查

离线测试损坏包、错误地址和取消。模拟 GATT 只验证交互；真机结果需另记版本和回包。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
