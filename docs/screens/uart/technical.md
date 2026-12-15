# 串口：实现与验收

代码入口：[uart_picker.rs](../../../crates/janus-ui/src/pages/connect/uart_picker.rs)、[session_params.rs](../../../crates/janus-ui/src/pages/connect/session_params.rs)。

端口选择显示名与打开端口的系统标识分离；连接参数草稿不代表设备已应用配置。串口按字节流投递，业务分帧由协议处理。

## 回归检查

用虚拟串口对核对两字节、文本编码、改参后的回显以及断开时的任务回收。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
