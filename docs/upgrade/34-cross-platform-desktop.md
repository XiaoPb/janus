# Windows / macOS / Linux 桌面验收

| 项目 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 默认存储根目录 | 可执行文件所在目录（保持现有便携行为） | `~/Library/Application Support/Janus` | `${XDG_DATA_HOME:-~/.local/share}/janus` |
| 偏好、协议与 MQTT 配置 | `%LOCALAPPDATA%/Janus` | `~/Library/Application Support/Janus` | `${XDG_CONFIG_HOME:-~/.config}/janus` |
| 选择存储根目录 | Windows 文件夹选择器 | GPUI 系统目录选择器 | GPUI 系统目录选择器，依赖桌面会话 |
| 打开目录 | 系统文件夹关联；Arke 回退用官方 v1 API 请求已有窗口的新 Tab，Windows 拒绝跨进程请求时保留原打开方式 | `/usr/bin/open` | `xdg-open`，工具不存在时用 `gio open` |
| 材质 | 原生 Mica/Mica Alt 按系统能力降级 | 保留纯色基线 | 保留纯色基线 |

所有平台都继续使用固定子目录 `data/<功能>/`、`log/<通道>/`、`log/app/`。不移动旧文件，不覆盖用户明确保存的绝对目录；XDG 环境变量仅采纳绝对路径。不写 macOS 应用包或 Linux 系统安装目录。Windows 若安装于不可写目录，请在设置中选择可写根目录，不要求管理员权限。

## 串口设备列表

三端使用同一 GPUI Kit Select 与 `serialport` 后端。选项显示端口名、可用的厂商和设备名，连接仍使用原始端口名。Windows 在 USB 元数据之外按端口名读取现有设备的驱动名称（包括虚拟串口）；不修改注册表。macOS/Linux 使用驱动或系统枚举提供的 USB 信息，无附加信息时只显示原始端口名。Windows 的 COM9 已验证，macOS/Linux 未完成实机验收。

## VT100 原生输入

三端分别在串口 VT100 里用系统中文输入法检查：等宽网格、候选框贴近实际光标、组字不产生 TX、确认后按选定编码只发送一次。Esc 取消、离开窗口和切换标签都不发送；再用回车和方向键检查控制字节。亮／暗外壳及窄窗分别检查下划线光标和跨行宽字符选区。Windows 可用 COM9/COM10 虚拟串口核对字节，不替代 macOS/Linux 原生输入法或物理串口验收。隐藏窗口的回调回放不等于系统输入法实测。

## 发布门槛

- CI 的 Windows、Ubuntu、macOS 分别编译并运行非交互测试。CI 通过不等于系统弹窗、文件关联、蓝牙、串口或原生材质已实测；当前本地仓库未配置远端，三平台工作流尚未有运行结果。
- 系统桌面实测：从设置选择含空格及中文的目录、取消、保存后重启、打开三个派生目录；校验文件管理器打开确切路径，不替换为选择对话框；验证目录不可写后保留原配置，运行日志脱敏。Arke 检查同一窗口标识及每个请求的新 Tab。
- 当前 Windows 桌面：Arke API 单独测试能开启新标签。自动启动的 Janus Release 令牌为低完整性（4096），同一桌面会话中的 Arke 和 Explorer 为中完整性（8192）；Janus 未提权。这能解释 Windows 按 UIPI 拒收 `WM_COPYDATA`（错误 5），但尚未证明三个 Shell 入口均出于这一原因。普通桌面启动并实测同窗新标签仍待完成。未改变安全设置、目录权限或系统关联。
- macOS 原生环境需要验证系统蓝牙权限与发布包声明、实机串口及签名/公证；Linux 在 X11 与 Wayland 各实测目录选择和打开，另外核对 BlueZ、设备访问权限及沙箱发行包的 Portal。不能把 WSL 或构建结果当成这些验收。
- Windows、macOS、Linux 各跑一次原生 UI 启动和本机 TCP/MQTT 回环；BLE/串口测试只使用明确指定的设备。发布目标、安装包、签名及实机测试，不纳入重复的只读监控。
