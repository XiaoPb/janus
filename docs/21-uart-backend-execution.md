# 首轮真实 UART：实施与验收

对照 [架构](02-architecture.md)、[传输](03-transport.md)、[协议](04-protocol.md)、[服务](05-services.md) 和 [旧项目迁移说明](11-migration.md)。本轮先验证串口到原生终端与实时绘图，不代表完整 UI 或后端验收。

## 边界与提交

| 层级 | 本地提交 | 改动 |
| --- | --- | --- |
| L0 | `488e9ec` | 保留 Janus 的 `Transport` 边界，修正过期订阅者影响发送事件的问题，补充虚拟串口用例。 |
| L1 | `fd97927` | 复用 Janus 的文本编解码器，按行解码并提取有限数值的 `key=value`，原始字节仍独立提供。 |
| L2 | `eea34c8` | 会话级处理原始帧、文本行与命名采样；协议负责解析，UI 不读串口、不解析原始字节。 |
| L3 | `378cfe3`、`4ae020a`、`8f177b3` | 显式接入真实串口；连接前只枚举，不自动打开设备；设备独立标签，工具栏和状态栏统一使用线上字节计数。 |

`combridge-rust` 作为串口网关和旧控件行为的只读参考，没有整目录复制，也没有引入 Tauri 命令、前端状态或组件。L0 负责传输，L1 负责协议；后续 TCP/BLE/MQTT 应复用层间契约，不应强行抹平各传输的配置差异。

## Windows 复测

默认仍为 Mock。先退出占用虚拟串口的程序，再以 PowerShell 显式启动测试模式：

```powershell
$env:JANUS_BACKEND = 'hardware'
cargo run --locked -p janus-ui
Remove-Item Env:JANUS_BACKEND
```

1. 启动应列出端口，已连接数为 0；测试只打开 COM9 和 COM10（115200、8N1）。
2. 从 COM9 依次发送 `temp=23.5`、`temp=24.75`、`temp=23.9`。COM10 显示三行；COM9 的 TX 与 COM10 的 RX 均为 31 B（含三个 LF），工具栏和底栏数值一致。
3. 在 COM10 会话下切到绘图，确认 `temp` 当前值 23.9、最小 23.5、最大 24.75。
4. 关闭两个会话标签，确认已连接数回到 0。退出应用后运行下列独占测试，验证端口可再次打开。

```powershell
$env:JANUS_TEST_PAIR = 'COM9:COM10'
cargo test --locked --offline -p janus-transports --lib virtual_pair -- --ignored --nocapture
cargo test --locked --offline -p janus-services --test uart_service_pair -- --ignored --nocapture
Remove-Item Env:JANUS_TEST_PAIR
```

基线 `8f177b3`：Windows 实窗截图另行复核通过；传输层通过双向文本与二进制、断开重连；服务层通过原始字节一致性及通道隔离。工作区 383 个常规用例通过、4 个显式用例默认跳过；格式、严格 Clippy、Tabler 资源与中英各 78 个 Mock 界面烟测通过。

## 下一步

- 先补断开时尾部事件、旧会话隔离、按会话/协议/通道保留数据，以及队列过载测试。不把一次三点回环当作高吞吐验证。
- 把真实服务接到正式串口终端和绘图页面，补齐多行终端、循环发送、原始二进制与文本双选实时落盘等原型能力。当前真实模式的连接表单与绘图仍是基础界面，绘图入口标签和串口类型说明仍需校正。
- 再以本机回环验证 TCP；BLE、MQTT 分开接入和验收。没有连接真实硬件、外部网络或 MQTT 服务。
