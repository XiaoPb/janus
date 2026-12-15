# 自动化与 Lua：实现与验收

代码入口：[automation.rs](../../../crates/janus-ui/src/pages/tools/automation.rs)、[automation](../../../crates/janus-services/src/automation)。

工具引擎与会话桥分离。任务绑定本次连接代际，切页不改目标；同一会话的写任务互斥。Lua 使用独立可选 worker，普通定时发送不依赖它。见 [设计与时序](../../specs/37-automation-execution-plan.md)。

## 回归检查

检查脚本超时、预览无真实写入、取消后重连不复活、缺少 worker 时非脚本任务仍可用。

[页面用法](README.md) · [验证分层](../../guides/testing.md)

设备快捷菜单仅列出当前设备及有效 TX/RX 路由的已绑定项，打开条目不启动。工作区运行再次验证 SessionKey 和绑定；导入不认领设备。顶部同排保留目标、功能和运行/发送。新库直接导入内置命令和规则，默认示例各自安装到功能目录，由文件选择器直接打开；Lua 文件和已保存版本共用选择器，载入独立可编辑草稿。
