# Janus Windows UI：可复核的离线验收

本页对照执行手册 T-01–06、T-09–12、T-17 和 ICON-01/02。它是测试范围说明，不是发布放行书。原型截图、模型测试、隐藏原生绘制、可见窗口交互分别记账，不能相互代替。

## 运行

在已合入测试与布局探针的仓库根目录使用 PowerShell、Python 3.11+ 和仓库固定 Rust 工具链。前置条件是离线依赖齐全、已解锁的构建输出目录。不要在多条活跃分支间复用同一个正在改写的二进制。以下命令不执行全工作区测试，不改变系统缩放、主题、剪贴板或全局键鼠。

~~~powershell
$ErrorActionPreference = 'Stop'
$env:JANUS_BACKEND = 'mock'
git rev-parse HEAD
git status --short
cargo metadata --locked --offline --no-deps --format-version 1 | Out-Null
if ($LASTEXITCODE) { throw 'workspace metadata' }
python -B tests/check_tabler_icons.py
if ($LASTEXITCODE) { throw 'icon integrity' }
python -B tests/test_native_ui_gate.py
if ($LASTEXITCODE) { throw 'gate parser' }
python -B tests/mock_ui_gate.py
if ($LASTEXITCODE) { throw 'UI contracts' }
cargo build -p janus-ui --bin janus-ui --locked --offline
if ($LASTEXITCODE) { throw 'desktop binary' }
$cases = 0..10 | ForEach-Object { '--require'; "Tools:tool=$_" }
$file = Join-Path ([IO.Path]::GetTempPath()) ("janus-ui-{0}.json" -f [guid]::NewGuid())
python -B tests/native_ui_gate.py --variants --require Protocols:binding @cases --output $file
if ($LASTEXITCODE) { throw 'native matrix' }
$file
~~~

- UI 测试只放行明确列名的 20 项库内 Mock 测试和 4 项集成测试；缺项、改名、忽略、零匹配都失败。运行前复核改动过的测试。不要移除 --exact、运行 --ignored 或把 workspace 测试当成相同门禁；宿主枚举及硬件打开不属于 UI 验收。
- 原生入口是 janus-ui.exe --smoke-mock；可通过 --binary 指定来自已知构建的冻结副本。默认读 CARGO_TARGET_DIR 或 target 下的 debug 二进制。每个进程独立设置 Mock、窗口内容尺寸和语言主题，使用临时工作目录。报告只存测量、场景 ID 和二进制 SHA-256，不保存完整 stderr，不覆盖现有文件。另记 Git 提交与未提交修改；二进制哈希本身不能证明其源码提交。
- --variants 在每种内容尺寸下各启动简中浅/深、英文浅/深四个进程，校验应用回报的语言和主题。每进程展开与紧凑两档，共 24 个组合。工具索引和协议绑定由 --require 逐项要求，后续可继续加案例。总数只用于交叉核对；重复页面、对称性丢失、绘图文档不足 3 个、漏掉任何必需状态均失败。--baseline 仅用于没有探针的旧基线，绝非布局证据。
- 默认门禁比较 GPUI 实测内容坐标。每个入口都要有布局记录；用实测 dpi_scale 把偏差换算成物理像素，容差 1 px。记录 viewport_w/h 而不冒充真实客户区已调整大小。targetDpiObserved 只代表比例匹配，viewportMatches 只代表视口匹配。严验示例：在已满足条件的环境执行 python -B tests/native_ui_gate.py --variants --require-native 1024x720。仅该尺寸，视口和系统比例须同时匹配，否则返回非零；另外两档分别为 880x560 / 100%、1280x800 / 150%。报告仍可作为不匹配的诊断证据，判定还须保留退出码。
- 每次提交留存命令、真实环境、退出码、缺失条件和未覆盖行为。测试解析器中的合成日志只验证门禁能否拒绝坏数据，不能算第二档真实 DPI。

## 证据矩阵

| 编号 | 已有自动断言 / 观察 | 放行前还须独立验证 |
| --- | --- | --- |
| T-01 / T-02 | 锁定清单、测试逐名通过、Mock 进程退出、回报计数一致 | 全工程格式、静态检查和后端分开登记；不运行宿主设备测试 |
| T-03 | 九模块图标，双语固定入口，重名区分，组内往返 20 轮，失效选择回到入口；全路由两档绘制 | 真实新增、关闭末页、Ctrl+F4 保护、拖动边界及焦点恢复 |
| T-04 | 入口和首项高 34、中心 72、分隔 96、侧栏 220/56；工作区以侧栏右侧 +8 为起点，右/下留 8；正文底与 32 高状态区（含 1 底框）共边；恢复自定义宽度 | 四角 R10 和单分隔线实拍、真实多 DPI 与跨屏、长名称和字体极值、屏幕阅读器、键盘顺序、提示关闭、高对比、遮挡、发送区和热区 |
| T-05 | HEX 全 256 字节及非法输入、会话隔离、模拟组字判定、断线重连、冻结日志；四类设备的收发与记录面板 | 真实输入法与按键长按、行尾组合、失焦/弹窗误发、错误定位、实际字节传输 |
| T-06 | 设置草稿、诊断字段白名单；首类与其余七类绘制 | 应用/放弃跨页、重启恢复、更新语义；复制只测替身，不操作系统剪贴板 |
| T-09–12 | CSV 预览事务、偏移、可见槽位、回放时间约束、原样统计、版本竞争；多图文档绘制 | 手册全部文件向量、单位切换、拖拽测量、极值保真、内存及吞吐专项 |
| T-17 | 任务安全取消、工具样本及回放门槛；完整命令额外校验 11 个工具索引、协议绑定页 | 任务互斥全路径、离线回放状态、防误触及中断后恢复 |
| ICON-01/02 | SHA-256、许可、路径白名单，语义 ID、显式色优先与父控件前景继承，GPUI 实际栅格化 16/17/18/20 逻辑像素 × 100/125/150/200% 的非空透明遮罩（不是系统 DPI 测试） | 屏幕像素、焦点环、禁用态、主题对比度与原生无障碍名称 |

出现阻塞时按测试编号记录环境、内容大小、系统 DPI、实际视口、语言、主题、侧栏、复现步骤和预期/实测差异。只保留合成数据；隐藏绘制不证明界面可读，事件逻辑测试也不证明辅助技术体验。
