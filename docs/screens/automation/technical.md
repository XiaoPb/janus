# 自动化与 Lua：实现与验收

代码入口：[automation.rs](../../../crates/janus-ui/src/pages/tools/automation.rs)、[automation](../../../crates/janus-services/src/automation)。

工具引擎与会话桥分离。任务绑定本次连接代际，切页不改目标；同一会话的写任务互斥。Lua 使用独立可选 worker，普通定时发送不依赖它。见 [设计与时序](../../specs/37-automation-execution-plan.md)。

## 回归检查

检查脚本超时、预览无真实写入、取消后重连不复活、缺少 worker 时非脚本任务仍可用。

[页面用法](README.md) · [验证分层](../../guides/testing.md)

设备快捷动作必须重新验证连接代际、绑定与路由。公共 AT 指令无需绑定，但先预览再明确发送；已绑定的命令、定时、序列、回复只有路由唯一且有效才直接执行。否则保留准确的设备和项目进入工具箱编辑。Lua 沿用编辑器的显式授权。L3 草稿按根目录、会话和模式隔离；异步结果按原请求归属回写，不跟随选中的设备。宽窗 4/8 栏，窄窗用设备选择与运行总览。

验证分层：TCP 本机回环只验证客户端，BLE 和 MQTT 使用夹具，未验收公网或实体设备。Windows 桌面实测单独记录，不以夹具替代。详见 [多设备方案](../../specs/40-multi-device-automation-plan.md)。
