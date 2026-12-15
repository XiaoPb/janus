# Janus 原生 UI 第二轮交接

本轮仅交付 Windows / GPUI Kit 原生 UI、离线本地操作与 Mock 流程。需求仍以 R6 PRD 和 R5.4 场景为准。工作分支 `work/janus-ui-r6`，从 `b323b93` 续做。原工作树 HEAD 不变，开始时留存的 42 份已有源代码与资源哈希均未变；没有推送。

| 工作包 | 已实装、可体验 | 尚未放行 |
|---|---|---|
| UI-02/03 外壳 | 九模块固定首 Tab、活动实例切换、同高侧栏按钮、紧凑模式、主页最近项、键盘搜索与还焦、参数弹层 | 可见窗口的系统焦点与贴靠、真实跨屏 DPI、屏幕阅读器 |
| UI-04/05/06/14 绘图 | 正式模式可打开本地 UTF-8 CSV；支持选列、跳行、预览和多图。不同文件各有独立标签，同一文件重新打开时聚焦原标签；支持内联偏移、原始点统计、图例独显与排序、框选、滚轮、平移、测量和定位回放；原始时间 CSV 和移位 PNG 另存且不覆盖 | 绘图导入的上限为 8 MiB / 100,000 行 / 256 列 / 2,000,000 个单元格（任一先达到即拒绝），独立于轻量预览和回放限制；PNG 只含绘图区 |

打开 CSV 时，仅在文件前五个物理行中自动寻找表头。表头及数据通过校验后直接出图；无法识别时，在导入参数中手动填写跳过行数并重载。重载失败不替换原图。自动时间列不能作为有序秒坐标时，退回样本序号或显式配置的采样率，并保留原列；不猜测设备计数单位，手动指定的时间列仍严格校验。

默认按原始通道（CH、Ipd、Rawdata 的 0–3）、加速度（ACC X/Y/Z 或 X/Y/Z）、算法结果（ALGO、ALGO_RESULT 的 0–3）分图。匹配时列名转小写并移除短横线、下划线；全列没有有限非零值的通道默认不画，列仍可手动添加。空值保持缺口。

「打开数据源」中，打开 CSV 与协议设备列表分别放在独立卡片；Windows 文件对话框只注册 CSV 扩展名过滤器。协议来源按已绑定设备区分传输类型与设备名，具有已发布功能组的来源可多选打开，或用该行的「打开全部功能」打开全部可用组；没有功能组的来源只提供实际发布的数值字段。
| UI-07/08/09 调试 | 四类介质独立 Mock 会话；UART 参数、BLE 特征读写/通知选择、TCP 对端、MQTT 确认、会话独立历史与双格式记录状态 | 无真实连接和录制落盘；时钟为固定模拟；少部分错误或高级标签仍非全量双语；实际 IME 未验 |
| UI-10/11 协议 + 实时图 | 仅提交后的 Mock 绑定发布图源；端点、路由、版本、代际隔离；解绑/回退、试解、命令待答和超时状态 | 厂商协议及真实设备事件未接；离线命令不会发送 |
| UI-12/13 设置 + 工具 | 显式本地保存与启动恢复；中英文主控件、主题、关于脱敏摘要、工具转换、模拟任务、只读回放、可撤销离线 MCP 授权演示 | 无系统级 MCP 服务、真实设备任务或在线更新；真实目录预检、段校验和设备回放由后端阶段接入 |
| UI-15/16 验收 | 115 个原型 ID 的唯一性和模块计数校验；三档 GPUI 内容区、中英、明暗、两档侧栏；程序内原生键盘派发与焦点检查 | ID 清单不等于 115 个原生交互脚本；视觉、读屏、物理 DPI、性能未验。U7 不作正式发布放行 |

## 运行

~~~
$env:JANUS_BACKEND = 'mock'
cargo run --locked --offline -p janus-ui --bin janus-ui
~~~

## 复测

~~~
pwsh -NoProfile -File scripts/check-format.ps1
cargo check --workspace --all-targets --locked --offline
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
python -B tests/check_tabler_icons.py
python -B tests/test_native_ui_gate.py
$cases = 0..10 | ForEach-Object { '--require'; "Tools:tool=$_" }
python -B tests/native_ui_gate.py --variants --keyboard --require Protocols:binding @cases
~~~

离线测试默认跳过两项会枚举/打开宿主串口的测试。隐藏模式不读取本机用户偏好、不触发系统键鼠、设备访问、系统剪贴板、网络或录制写盘。尺寸矩阵内检查的边界来自 GPUI 实际布局，不将逻辑画布等同为 OS 窗口尺寸。对比度计算参考 [W3C WCAG 2.2 的不透明 sRGB 文本对比](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)，不是完整读屏或视觉无障碍认证。

## 第二轮实测

- 验证源码提交：`db2f405`；冻结二进制 SHA-256：`506dffe587a12196713dfe84a2f89e0814764f997dbfa88d6953a13b59c92aec`。
- 格式、全工作区编译、严格 Clippy、Remix 来源校验、门禁解析和 Git 空白检查均通过；Rust 测试 182 项通过，2 项宿主串口检查未执行。
- 12 组独立启动，每组 78 个隐藏视图，共 936 次绘制；216 组应用内键盘路线检查。窗口实测系统缩放均为 150%，其中三档尺寸都是 GPUI 内容区；没有声称在 100%／125%／200% 物理缩放通过。
- 工作包提交记录：`git log --reverse --oneline b323b93..HEAD`。原型交互验收证据的分级规则见 [验收说明](14-ui-acceptance.md)。
