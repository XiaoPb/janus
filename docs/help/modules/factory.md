# GH3220 离线产测

## 入口与操作

1. 在工具箱打开 **GH3220 离线产测**。
2. 点**内置合成夹具**试用，或分别导入**计划**和**夹具**两份 JSON；不能用一份采集 CSV 或通信日志代替。
3. 核对文件名后点**运行**。流程按准备、芯片初始化、芯片标识、底噪、PPG Noise、LPCTR、环境切换、LPLCTR、结束的顺序执行，只运行计划中选中的检测项；只要有 LPLCTR 就需确认环境切换，也可取消。
4. 看表中的单项结果和通道原始值，最后看状态栏总判定。结束行表示清理本次离线状态，不是硬件操作。切换标签不会中断任务；关闭该工具标签会取消并清除数据。

## 输入文件与判定

每个文件不超过 128 KiB；两份 JSON 的 `version` 都是 1，`expected` 与 `observed` 中的 `model`、`protocol` 和 `firmware` 必须完全匹配。当前模型和协议只接受 `gh3220` / `gh-uprotocol`。夹具须明确写 `"synthetic": true`；这个标记不是来源认证。

- 计划的 `measurements` 指定 `chip_init`、`chip_uid`、`base_noise`、`ppg_noise`、`lpctr`、`lplctr` 中实际要执行的项。每项给 `timeout_ms` 与通道阈值，最多 64 个通道；`fail_action` 选 `stop` 或 `continue`。环境确认可以有单独的 `environment_timeout_ms`。
- `thresholds` 每个条目对应一个通道，支持 `lt`、`le`、`gt`、`ge`、`eq`、`ne`、含端点 `range` 和 `present`。阈值必须是有限数字（`present` 不填值），`range` 下限不得大于上限。
- 夹具的 `readings` 按检测项提供 `delay_ms` 与 `observation`。可用 `kind: values` 提供原始无符号 16 位整数，或用 `kind: disconnected` 演练断线。读数数量不匹配、缺失、超时及模拟断线会报错，不会判为通过。这里的门限完全由计划给出，不是设备校准值。

![GH3220 离线产测界面](../images/factory.jpg)

*内置合成夹具完成离线产测演练并显示 PASS；此结果不是硬件产测通过证明。*

## 最小示例

计划文件：

```json
{
  "version": 1,
  "expected": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "fail_action": "stop",
  "environment_timeout_ms": 120000,
  "measurements": [
    {"item": "chip_init", "thresholds": [{"operator": "eq", "value": 1}], "timeout_ms": 1000}
  ]
}
```

夹具文件：

```json
{
  "version": 1,
  "synthetic": true,
  "observed": {"model": "gh3220", "protocol": "gh-uprotocol", "firmware": "synthetic-1"},
  "readings": [
    {"item": "chip_init", "delay_ms": 120, "observation": {"kind": "values", "values": [1]}}
  ]
}
```

样例的芯片初始化项应通过。如果把夹具值换成 `0`，该项按计划应失败。若扩展到 LPLCTR，不确认环境切换就不会继续读取该项。

## 注意事项

**运行**无法点击时，先检查两个文件是否都已导入、芯片/协议/固件是否匹配、合成声明是否存在。导入错误会保留上一份显示，但会阻止运行；重新选同类的有效文件或切换至内置合成夹具，不要用另一类文件覆盖来绕过。报告只保留在内存，不自动保存或导出；本工具不连接设备、不访问寄存器、不刷写固件，不是工厂真机验收结果。
