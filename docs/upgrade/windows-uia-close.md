# Windows 窗口关闭与 UI Automation 回归检查

仅在隔离的 Windows 测试账户中操作新启动的测试窗口。保留辅助功能，不改日常配置。固定同一二进制、系统、DPI、主题和输入方式。每轮保存独立 stdout、stderr、PID、SHA256、退出码及事件时间。以下为待执行的对照实验，不是通过记录。

## 可见窗口对照

1. 用 PowerShell 启动一个测试实例。每次更换输出目录，普通组不传参数：
   ~~~powershell
   $out = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
   $exe = (Resolve-Path .\janus-ui.exe).Path
   Get-FileHash $exe
   $opt = @{} # 取景组改为 @{ArgumentList='--parity=settings-material-transparent'}
   $p = Start-Process -FilePath $exe @opt -PassThru -RedirectStandardError "$out\stderr.txt" -RedirectStandardOutput "$out\stdout.txt"
   $p.Id
   ~~~
2. 普通组手动打开外观页、选择透明并应用；取景组分别使用 settings-material-transparent、settings-material-mica、settings-material-mica-hc，确认 stderr 的 JANUS_PARITY ready=true 和实际 provider。固定 1024×720、100%，分别复查中文浅色和英文深色。不要加 --smoke-mock。
3. 对每种启动方式分别运行 A/B，每轮新进程，交替各 5 次。确认前台为该 PID，非目标窗口立即停止。
   - A：页面正常呈现后直接 Alt+F4；测试驱动不读取 UIA 树。
   - B：同一页面对该窗口执行一次完整的可访问树读取（包含元素矩形），记录请求起止；读取返回后下一操作立即 Alt+F4。不要增加延时，不对已关闭窗口查询。保留 UIA 客户端是否持续订阅的记录。
4. 关闭后在原 PowerShell 执行：
   ~~~powershell
   if ($p.WaitForExit(10000)) { $p.WaitForExit(); $p.ExitCode } else { 'timeout' }
   Get-Content "$out\stderr.txt"
   ~~~
   10 秒只用于识别退出超时。每轮需要退出码 0、无 panic、无卡死。超时停止批次，不强杀。任一失败保留现场，以同版本带符号构建和 RUST_BACKTRACE=full 复查，关联 WM_DESTROY 与 UIA 调用栈。

## 判读

旧批次 a69f6a4 在 zh-light/Mica 和 en-dark/Mica 高对比降级出现异常；ab9f8e3 在 dark/Transparent 也出现过。普通关闭一次成功不排除偶发失败。不要混用不同二进制作为 A/B 对照。

accesskit_windows 0.35.3 的 util.rs:380 在 ClientToScreen 失败时 unwrap；窗口失效时应由提供程序向 UIA 返回元素不可用，而非跨 FFI panic。无符号栈不足以确定具体调用者。仅 B 失败提示近期查询相关，不证明仅取景模式有问题。不得通过禁用辅助功能、忽略退出码或固定等待判通过。
