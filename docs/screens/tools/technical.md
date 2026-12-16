# 工具箱：实现与验收

代码入口：[catalog.rs](../../../crates/janus-ui/src/pages/tools/catalog.rs)、[jobs.rs](../../../crates/janus-ui/src/pages/tools/jobs.rs)。

目录负责工具路由，任务状态与工具页切换分离。模拟及本地运算结果不构成设备执行证据。

## 回归检查

对比同工具重复打开、不同工具切换与关闭分窗；同时核对结果仍属于原任务。

[页面用法](README.md) · [验证分层](../../guides/testing.md)

## GH3220 离线产测

- 生产和 Mock 共用 `factory` 工具 ID 和非固定标签；分离或停靠时保留同一个运行状态，切换标签不中断，关闭工具标签则取消并清除数据。
- [factory.rs](../../../crates/janus-tools/src/factory.rs) 声明 v1 JSON，两份文件分别选择，大小限制各 128 KiB。配对时严格核对 `model`、`protocol` 和 `firmware`；`synthetic: true` 必填。拒绝无效、超限与非合成夹具。
- 执行顺序由核心确定：准备 → 芯片初始化 → 芯片标识 → 底噪 → PPG Noise → LPCTR → 环境切换 → LPLCTR → 结束。仅运行计划选择的项目，且只要选择 LPLCTR 就需要环境确认；结束行是内存清理标记，不是设备动作。
- 错误导入会保留上一份数据供修正，但会阻止运行。换入有效的同类文件，或显式选择内置合成夹具，才能重新启用；导入另一类有效文件不会清除原问题。
- `FailAction` 决定阈值失败后是否继续；缺少夹具读数、通道数不匹配、断线模拟和超时产生错误，不会伪判通过。环境步骤必须手动确认。
- 页面仅显示选中文件的文件名，不渲染 JSON 或绝对路径。报告只驻内存，本工具不发起网络通信、使用设备传输、访问寄存器、执行 OTA 或写文件。合成声明由导入文件提供，不是来源认证，也不是实物结果。

最小计划 JSON：

```json
{
  "version": 1,
  "expected": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "fail_action": "stop",
  "environment_timeout_ms": 120000,
  "measurements": [{"item": "chip_init", "thresholds": [{"operator": "eq", "value": 1}], "timeout_ms": 1000}]
}
```

匹配的夹具 JSON：

```json
{
  "version": 1,
  "synthetic": true,
  "observed": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "readings": [{"item": "chip_init", "delay_ms": 120, "observation": {"kind": "values", "values": [1]}}]
}
```
