# 45 · J-Link 官方软件 RTT 兼容后端

## 设计和使用边界

Windows x64 USB Direct 先用 probe-rs。锁定 probe-rs 0.32 / nusb 0.2.9 的 JLinkFactory::open_error 打包后丢失嵌套 IO 类型，因此只识别 `taking control over USB device` 的两个明确 incompatible-driver 报错，要求唯一健康 SEGGER 节点 service=jlink、manufacturer=Segger、原 claim 释放和明确本地操作。一般 USB 错误、权限/忙、未知或其他驱动、target attach、地址和运行中异常不 fallback。metadata-only Read channels 保持 probe-rs，不启动可能消耗 Up 的 DLL。

已评估原厂 x64 Software 9.80.0.0（不是探针型号）。自动发现系统 Program Files/SEGGER，以及 HKLM/HKCU 的 64/32 位官方 SEGGER InstallPath 和准确 J-Link/SEGGER 卸载登记 InstallLocation（仅路径字段，不执行卸载命令）；登记只提供候选，唯一且安全验证通过的机器当前官方安装优先，重复物理文件按身份去重，其余冲突拒绝。允许官方登记的受保护本地固定磁盘自定义目录（含非系统盘），不扫全盘；准确 PE/版本资源、缓存 Authenticode 信任和叶证书指纹、动态实际 SHA256、受保护目录 ACL/NTFS identity 锁，两进程独立复验；拒绝网络、reparse、签名/版本不匹配、重复歧义候选、DLL .local 重定向/已载入同名模块。DLL 搜索仅 System32；实际 mapped file identity 在调用导出函数前检查。官方登记的自定义目录同样无需配置，但不开放任意手填路径；注册表登记本身不授予信任。父子进程及 mapped file guard 均核对实际物理文件身份，日志仅记录来源类别，不记录原始注册表值或实际安装路径。缓存信任不代表实时吊销验证。

同应用独立进程、匿名 pipe same-image parent 核验、probe 唯一跨进程占用；严格单请求序号/状态、选定 RTT 通道和 16KiB chunk。Open 前后禁自动升级、非停止 attach、禁重启，target attach 前校验 host/probe firmware 匹配；禁止 reset/halt/go/flash/unlock 和自动点击厂商安全弹窗。目标已停止则拒绝、不会擅自 resume。Close ACK+STOP/IsOpen=false+正常退出才能确认关闭，不确认则隔离旧 probe；不重放未确认写入。取消时不提交晚到的 Open、已提交不能回撤，晚到结果立即关闭。仅 core0、显式手动/ELF 地址，Auto 速率保守1000kHz；Auto/Quick 不走此后端。

## 许可和参考

独立实现不随包提供任何 SEGGER DLL、驱动、SDK 头文件或许可材料。用户自行安装官方 Software Pack 并遵守其许可。原厂安装 EULA 210702 包含原厂/授权 OEM 本机评估条款，SDK FAQ 有单独许可/再分发约束；没有收到原厂针对独立 wrapper 的正式书面背书，不能以开源包装库许可证代替 SDK 授权。参考 [probe-rs setup](https://probe.rs/docs/getting-started/probe-setup/#segger-j-link), [SEGGER SDK FAQ](https://www.segger.com/products/debug-probes/j-link/tools/j-link-sdk/), [command strings](https://kb.segger.com/J-Link_Command_Strings), [J-Run](https://blog.segger.com/j-run-automating-performance-tests/), [firmware](https://kb.segger.com/J-Link_-_Firmware)。

## 实测

用户授权已知 nRF54L15 实物台架与原厂 Software 9.80。独立 GUI 固定 DLL 测试版已实际接收、PING→PONG、断开再连接，正式独立 Worker 使用同一安全序列、实际 DLL、管道和关闭确认，在明确授权 WinUSB 台架做实物验收（仅测试入口允许 WinUSB 直接用 DLL，正式 fallback 仍只准精确原厂驱动）。加固后再两轮 Open+目录884/489ms、PONG、3Up/2Down、00/FF binary、跨连接 seq 连续 tick +40ms、明确关闭。断开期间历史环溢出不等于零丢包。标准目录动态 SHA/签名/版本/锁保护真实成功；本机观察到 V7.94i/V980 与官方 HKLM 安装记录，非系统盘自定义目录逻辑由测试夹具覆盖，不代表另外安装到非系统盘的真机验收。旧硬件 V9.60/GR5525 未实测，需现场验收。原 probe-rs/Bridge不变，其他软件版本及非Windows原厂DLL不支持。用户真实 AXF/MAP 对照完全一致；私有路径、固件、探针序列号不进仓库。匿名 fixture 测试不等同于物理旧探针验收。

## English

Independent Windows x64 installed-only software 9.80 backend; probe-rs first, strict incompatible USB claim and exact driver identity, signed and runtime-identity-pinned file, same-image isolated Worker and bounded typed IPC. No driver/firmware changes or reset/halt/go, no unknown installation and no metadata-only background reader. The authorized local physical fixture passed native read/write and reconnect, not the user's older V9.60 hardware. No SEGGER files are redistributed and no vendor endorsement is asserted. Existing probe-rs and Bridge remain available. ELF/AXF resolves and displays the actual address without leaking paths.
