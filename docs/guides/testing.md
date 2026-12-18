# 测试与验收

## 可重复的本机检查

从仓库根运行。只改某个 crate 时先用 `cargo test --locked -p janus-protocols` 这样的定向命令，再执行完整检查。

```sh
pwsh -NoProfile -File scripts/check-format.ps1
python -B tests/check_tabler_icons.py
python -B -m unittest discover -s tests -p 'test_*.py'
python -B -m unittest discover -s scripts/packaging -p 'test_*.py'
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
git diff --check
```

默认测试不等于所有特性组合；不要批量启用忽略的设备用例。需要桌面时，`cargo run -p janus-ui --locked -- --smoke-hardware` 渲染硬件页面并做本机 TCP 回显，不替代真实外设。模拟入口使用临时环境变量 JANUS_BACKEND=mock 配合 --smoke-mock，结束后还原环境。

| 范围 | 最小检查 | 通过依据 |
|---|---|---|
| 传输 | 本机回显、分包、断开重连 | 原始字节相同，旧会话不再收到新数据 |
| 协议 | 分片、错误帧、连续帧、缺列 | 可恢复且有效帧只解析一次；确认响应而非仅检查 TX |
| 绘图 | 导入有说明行的 CSV、换列、分窗后关闭 | 文件、列、缩放与来源不串页 |
| 自动化 | 离线预览、超时、取消与切页 | 预览无真实写入，重连不会恢复旧任务 |
| OTA | 固件解析、模拟 GATT、错误包与取消 | 模拟结果单列；真机升级后重连读取版本才算实证 |
| 桌面 | 中英文、缩放、深浅色、窄窗 | 截图记录可见区域与交互结果 |

实机与公网仅在明确指定目标后操作。记录提交号、平台、配置、步骤、预期、实测及跳过原因；证据脱敏后收录至 [验收目录](../upgrade/README.md)。

## GPUI Kit 调试界面夹具

仅调试构建，默认不编译驱动；正式包不提供驱动入口。该夹具只接受单独的
“--fixture-driver”、JANUS_BACKEND=mock 和 GPUI_KIT_DRIVER=stdin，不开放
Socket，不读取常用配置或日志，也不连接设备。

Windows PowerShell（在仓库根目录）：

```powershell
New-Item -Force -ItemType Directory target/stdio-fixture | Out-Null
$fixture = Join-Path (Resolve-Path target/stdio-fixture).Path janus-ui.exe
cargo rustc -p janus-ui --bin janus-ui --features fixture-driver --locked -- "--emit=link=$fixture"
python tests/gpui_driver_smoke.py
```

脚本由独立进程的 stdin 发送固定命令并验证 stdout JSON，验证 About 核心组件面板展开、折叠时的无障碍状态；不打开外链。GPUI Kit 驱动在 Windows 上不提供截图。

## 设备日志筛选

逐行对比普通、扩展、正则及多规则组合的结果。覆盖无效表达式保留原筛选、UTF-8/GBK 分包、ANSI 显示、HEX 字节、同 Tab 追加记录与暂停。对比界面和可见内容导出，并确保原始录制、会话计数不受影响。

Windows 原生验收至少覆盖 UART、BLE、TCP 和 MQTT。检查 Ctrl+F 只打开当前设备会话的查找窗口、不替代全局搜索、不拦截 VT100，关闭后换回 Tab 不重开，应用和点空白处不关闭，切换会话与分窗不串规则。macOS 用 ⌘F 验收。

## UART VT100 屏幕

UART 会话可切换独立交互屏幕，采用深色外观，行列数按视口尺寸调整且有上限，不保留滚动历史。显示支持 CR/LF、退格、Tab、常用 CSI 光标移动和擦除，以及基础／高亮前景 SGR 颜色与复位；不承诺完整 VT100 仿真。

验收时确认：进入后仅屏幕焦点内的明确键入沿当前 UART 会话发送，切换、来包和全局快捷键不会产生发送；返回旧视图时，原始日志、HEX、ANSI 和草稿仍可使用。屏幕不自动回复，也不接入 PTY、系统终端或剪贴板。
