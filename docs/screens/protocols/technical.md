# 设备协议：实现与验收

代码入口：[schema_form.rs](../../../crates/janus-ui/src/pages/protocols/schema_form.rs)、[live.rs](../../../crates/janus-ui/src/pages/protocols/live.rs)。

声明负责字段与控件，适配器负责参数映射、分帧和回包匹配。GH3220 与 GH RPC 的掩码不可混用。见 [schema 规范](../../specs/28-command-workspace-schema.md)。

## 回归检查

分别覆盖无回包、拒绝、超时和读回；不能把写入请求成功当设备确认。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
