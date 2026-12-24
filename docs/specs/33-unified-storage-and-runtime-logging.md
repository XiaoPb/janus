# Janus 统一存储与应用日志

## 路径契约

“设置 → 存储”用系统选择框选择一个根目录；选择只更新草稿，直到应用或保存；留空或使用旧默认值 `data` 时取[各平台的默认根目录](../upgrade/34-cross-platform-desktop.md)，不取启动工作目录。

| 内容 | 固定相对目录 |
| --- | --- |
| 协议 CSV | `data/<功能>/` |
| 收发记录 | `log/<uart、ble、tcp、mqtt>/` |
| 应用诊断 | `log/app/` |

存储设置展示三个只读派生目录，各自提供“打开”。屏幕上不显示运行日志正文。沿用原配置的 `path` 字段，显式选择的目录按原值作为根目录；旧版直接写在自选根目录下的 CSV 不移动、不删除，只有新录制使用 `data`。原先通过 `Documents/...` 保存的旧相对路径仍解析到用户主目录；不允许相对路径逃逸。已启动的录制沿用开始时的路径，切换根目录只影响下一次录制。手动另存保留文件选择功能。

BLE 收发记录的 `.ble.tsv` 依次为 `ms`、`direction`、`length`、`service`、`characteristic`、`data`。前五列不变；新 `data` 列保存完整连续大写 HEX，每字节两位、无空格，零字节载荷保留空字段。此文件属于用户主动开启的设备录制，与不包含载荷的运行日志分开。

## 应用日志实现

使用 Rust 标准库实现小型、仅接受明确分类事件的文件 sink，沿用 Jiff 时间戳；不接管第三方全局日志，以免把依赖的网络、设备或原始错误上下文带到文件中。与协议 CSV、收发记录使用不同写入器。窗口线程只投递事件；独立工作线程建目录、写入和轮转。独立日志槽的归属标记带本次运行标识，分段内容包含本地时间与 UTC 偏移，诊断编号为进程和单调序号。

- 默认 `Info`；可从 `Off`、`Error`、`Warn`、`Info`、`Debug`、`Trace` 选择。使用现有的“仅本次应用”或“保存并应用”语义；持久保存后重启继续使用。配置和目录切换不需要连接设备。
- 记录电脑本地时间（带 UTC 偏移）、等级、事件类型，以及必要的固定类别。覆盖启动/退出、设置、连接开关、传输异常、收发录制失败、协议 CSV 启动失败，以及 Debug 的页面导航和 Trace 的窗口就绪；非正常退出的 panic 仅尽力记录静态标记。
- 不写入原始串口、BLE、MQTT 载荷、主题、凭据、设备地址、文件路径和未过滤的错误消息；不记录所有数据帧。日志只写本地，不上传。
- 独立保留 64 个 WARN/ERROR 槽位及 192 个低级别槽位，按 8:1 调度。按级别统计队列和写盘丢失，恢复、空闲和正常退出时尽力汇总。存储目录有代次隔离。新版直接在 `log/app/` 使用 janus-NN-NN.log 和每槽 janus-NN.owner 标记锁，最多八个归属验证且受独占锁保护的槽，每槽四个 1 MiB 日志段；仅在标记和段头匹配、目录/文件安全、槽未被占用时复用，预定文件名出现未知冲突时跳过该槽。绝不递归删除或删除旧版文件，旧 diagnostics-v1 与既有单层日志均不迁移或覆盖。路径复用录制的本地与非重解析点校验；遇到不安全、不可写或全部占用时显式失败。
- Mock、截图、烟测等专用入口不写用户应用日志。

## 跨平台打开日志目录

- Windows：先用 [ShellExecuteEx](https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw) 与解析后的文件夹项；系统默认文件管理器可能是第三方。若其失败，使用 Windows 的 [SHOpenFolderAndSelectItems](https://learn.microsoft.com/windows/win32/api/shlobj_core/nf-shlobj_core-shopenfolderandselectitems) 显示一个直接子项（优先最近的日志文件；空目录时在上一级选中该目录）。如果 Shell 转发失败，先通过 `AssocQueryStringW` 查询当前注册的绝对文件管理器程序，Arke 优先走[官方 v1 WM_COPYDATA API](https://github.com/Koimsurai/Arke/blob/main/docs/integration.md)请求已有窗口的新标签；Windows 拒绝请求时保持原打开回退；其他关联程序接收一个目录参数（不执行注册表命令行，也不提权）；再尝试机器级 Folder 类或定位直接子项，不弹文件选择框。此机器上 `opener 0.9.0` 对同一路径也返回错误 5；直接调用已注册的 Arke 则能打开。不写注册表，也不直接启动 explorer.exe。
- macOS：用系统 `/usr/bin/open` 处理目录；同类原生调用是 [NSWorkspace](https://developer.apple.com/documentation/appkit/nsworkspace)。Linux 桌面使用 [xdg-open](https://portland.freedesktop.org/doc/xdg-open.html)，缺少时尝试 `gio open`；沙箱发行版可接入 [OpenDirectory portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.OpenURI.html)。
- 创建目录、初始化桌面接口、交给处理器和进程退出分别保留诊断阶段。默认 Info 可见 `Warn open_folder_failed`，记录平台、阶段、错误类型与系统数值错误码；不写目录路径、设备数据或原始错误输出。Debug 构建设置 `JANUS_DEBUG_FOLDERS=1` 还可在 stderr 查看同一条脱敏诊断。

## 实施与验收

1. 先统一根目录解析，分别回归协议 CSV 和收发写入路径、程序从其他工作目录启动、旧设置兼容、进行中录制不受影响。
2. 接入结构化运行日志与等级设置。测试默认/过滤/禁用、分段轮转、故障与根目录切换；核对不写真实载荷。
3. 通过工作区回归、Clippy、原生 Windows 设置页窄窗和宽窗烟测，再发布 Release。实体设备和对外网络不属于本轮验收。
