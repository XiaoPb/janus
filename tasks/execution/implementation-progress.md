# Janus R6 · Windows Mock 原生 UI 实施记录

- 工作分支：work/janus-ui-r6；基线源代码快照：8db87c88561f。它仅用于把任务开始前已有的源代码和资源隔离到实现分支，与随后实现提交分开。
- 原工作树 HEAD 与开始时一致：True；纳入源代码快照的原文件内容发生变化数：0。没有推送远端。该检查不覆盖任务开始后用户自行修改的任意其他文件。
- 运行方式：仅以 JANUS_BACKEND=mock 执行，启动时没有真实串口、BLE、TCP、MQTT、MCP、OTA 或产测接入，也无真实写盘录制。

## 可验证结果

| 检查 | 退出码 | 测试通过数 | 原生路线绘制数 |
|---|---:|---:|---:|
| check | 0 | 0 | 0 |
| smoke | 0 | 0 | 54 |
| test | 0 | 151 | 0 |
| icons | 0 | 0 | 0 |
| diff | 0 | 0 | 0 |

测试数字为 Rust 测试输出中的通过数总和；0 表示没有运行此类测试，不代表所有功能已验收。隐藏窗口可验证挂载和渲染，不替代 R5.4 的 115 个交互场景、真实输入、读屏、高 DPI、长时间性能或真机验收。CSV 预览允许由明确选择的本地 UTF-8 文件进入，1 MiB 为本次预览限制，不代表正式导入吞吐。协议编解码预览和记录流程均使用离线／模拟语义。

## 本次实现范围与下阶段门槛

| 工作包 | 已提交的原生 UI 行为 | 不等于已验收或后续实现 |
|---|---|---|
| U0 / UI-01–03 | 修复 workspace 与入口；九模块同壳，固定 Tab、活动实例与窄侧栏；本地 Remix 字节注册表。 | 54 次隐藏绘制不是手工像素对照、DPI 或读屏验收。产品品牌仍用自有图标。 |
| UI-04–06 / UI-11 / UI-14 | Windows 选择文件经后台有限读取；可预览、取消，打开多个独立 CSV 标签，选列、分图、逐线偏移与原始点窗口统计；Native 拖拽平移、Shift 区间测量、CSV 回放及可见解码 Mock 曲线。 | 预览限 UTF-8／1 MiB；真实信号与大文件预算尚未接入；导出示例不写文件。 |
| UI-07–09 | 四介质的 Mock 发现、过滤、固定入口与独立实例；虚拟滚动、单行/多行、配置和双格式故障流程。设置中部分录制、显示偏好只预填新会话。 | 不连接设备、不写录制文件。IME 与按键规则有逻辑测试，未做真实窗口端到端输入；其余偏好不是所有都跨模块接入。 |
| UI-10 / CT-01 / PR-01–03 | 原生协议目录、带范围的 Mock 绑定、UTF-8/HEX 解码与命令字节预览；纯内存协议测试。 | 仅 plain-text v1 实现；不是真实例绑定或发送服务。 |
| UI-12–13 | 八类设置与进程内草稿，工具及队列、受限模拟回放。 | 无原生设置落盘、在线更新或设备任务。诊断摘要仅在用户点击后交给系统剪贴板；自动验证不访问剪贴板。 |
| UI-15–16 | 全工作区编译/测试、隐藏 Mock 鼠标前置绘制、活动状态与失败的模型测试、Remix 源与哈希。 | 逐项 115 场景、真实键鼠端到端、屏幕阅读器、真实 DPI/窗口下逐像素走查没有完成；U7 不在此记录中标为全部关闭。 |

### 启动与复测

~~~powershell
$env:JANUS_BACKEND = "mock"
cargo run --locked --offline -p janus-ui --bin janus-ui
cargo run --locked --offline -p janus-ui --bin janus-ui -- --smoke-mock
cargo check --workspace --all-targets --locked --offline
cargo test --workspace --locked --offline
python -B tests/check_tabler_icons.py
~~~

首条启动命令显示可操作窗口；第二条只用于隐藏验证。不要对本 UI 分支设置 hardware；预览版本明确拒绝该模式。

## 本分支提交（不含本记录）

~~~text
ee213b7 fix(ui): restore locked workspace and single GPUI application entry point
c174d8c feat(core): distinguish session epochs, decoded routes and CSV source revisions
66e1bab feat(protocols): register versioned offline codecs and validate strict text frames
877408c feat(ui): add offline protocol binding and codec previews
ac8bdb9 feat(services): expose pure facade for protocol previews and source identities
9780997 chore(icons): vendor verified Remix v4.9.1 selection and offline checks
e4b036e feat(ui): expose typed offline GPUI icon adapter and smoke tests
2ba3acc feat(ui): add deterministic tab cycling, responsive rail state and hidden Mock smoke startup
fac110d feat(services): read bounded user-selected local CSV previews
d847147 fix(ui): use GPUI button disable API on protocol forms
6db832d feat(ui): model isolated mock transport sessions and dual recording with deterministic fault tests
7bb038d feat(ui): render native device entry, scoped terminals and dual-format mock recording
7fe18de feat(settings): isolate preference drafts, validate and retain failed changes
4f7d6a9 feat(settings): render eight native preference categories and staged actions
9a4dac6 feat(tools): test conversions, safe mock cancellation and read-only replay gates
c897bb3 feat(tools): wire native local tools, mock queue and guarded replay navigation
05fb958 fix(ui): bind GPUI render contexts with call-site lifetimes
16447ab feat(plot): stage bounded CSV snapshots and exact shifted window queries
2d78bb0 feat(plot): connect GPUI picker, transactional CSV, shifted multi-chart canvas and scoped mock stream
a793800 feat(ui): compose nine native modules, fixed tabs and per-instance navigation in offline Janus
8ab9362 feat(ui): add searchable discovery, virtualized session logs and expandable GPUI textareas
677d0f0 test(ui): surface retryable mock transfer failures and reject signed HEX
a22d5e5 fix(settings): keep native preference builders out of one debug stack frame
9f471bf test(ui): draw all Mock workspaces in both rail modes offscreen
46fd298 fix(plot): reset picked CSV draft and auto-detect its time axis independently of demo
b6bbaec feat(plot): replay timed CSV with pause, looping, speed and session isolation
ef6d8e8 feat(ui): snapshot recording and terminal preferences for new Mock sessions
1e189d9 test(ui): render Mock sessions, recorder panels and every settings category
0c0829a feat(plot): keep multiple independently owned native CSV tabs
dda412a test(ui): draw multiple CSV tabs and a live Mock chart in both rail modes
37c8045 feat(plot): add native chart panning and shift-drag window measurement
f2aad1f feat(settings): let users copy the redacted diagnostic summary
~~~
