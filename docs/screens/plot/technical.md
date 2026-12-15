# 绘图：实现与验收

代码入口：[workspace.rs](../../../crates/janus-ui/src/pages/plot/workspace.rs)、[memory.rs](../../../crates/janus-ui/src/pages/plot/memory.rs)。

文件导入和协议订阅共享绘图交互，但数据源生命周期不同。统计针对可见数据；区分缓存帧数和累计接收数。窗口还原规则见 [分窗设计](../../specs/35-plot-detach.md)。

## 回归检查

测试全零列、缺列、重复表头、帧号回绕、缩放和分窗再合并。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
