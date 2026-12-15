# 主页：实现与验收

代码入口：[home.rs](../../../crates/janus-ui/src/pages/home.rs)、[mod.rs](../../../crates/janus-ui/src/pages/mod.rs)。

快捷入口用可用内容宽度、语言和字号决定 12 栏布局的跨度；Route 负责切页，不承担设备 I/O。

## 回归检查

切换语言和主侧栏宽度，验证入口仍指向同一模块。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
