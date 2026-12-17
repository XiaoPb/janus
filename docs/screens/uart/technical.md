# 串口：实现与验收

代码入口：[uart_picker.rs](../../../crates/janus-ui/src/pages/connect/uart_picker.rs)、[session_params.rs](../../../crates/janus-ui/src/pages/connect/session_params.rs)。

端口选择显示名与打开端口的系统标识分离；连接参数草稿不代表设备已应用配置。串口按字节流投递，业务分帧由协议处理。

## VT100 屏幕

[屏幕实现](../../../crates/janus-ui/src/pages/connect/terminal_screen.rs)维护有界字符网格。画布按实际字符格定位光标和选区，鼠标操作只修改选区或焦点。选区不随无关输出或仅移动光标的序列消失；覆盖选区、屏幕滚动、清屏或重排网格会清除选区，防止复制过期内容。

[原生输入适配](../../../crates/janus-ui/src/pages/connect/terminal_ime.rs)把 GPUI 的文本提交和控制键分开处理：可打印文字只走文本提交回调，Enter、退格和方向键继续走终端控制字节。候选窗口使用当前设备光标的逻辑坐标；预编辑和取消不进入串口、接收解析或录制路径。输入必须仍属于同一会话、连接代次和前台窗口。

## 回归检查

用虚拟串口对核对两字节、文本编码、改参后的回显以及断开时的任务回收。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
