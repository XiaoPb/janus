# Janus 底层实现与验收

> 历史阶段记录。文中的默认 Mock、仅本机 MQTT 和 TLS 测试桥均描述当时基线；当前统一会话和原生 TLS 记录见 [l0-sessions.md](../architecture/l0-sessions.md)。

本轮按 L0 传输、L1 解析、L2 服务递进，保持 L3 不直接访问设备或解析原始字节。默认运行仍为 Mock。串口、录制和 TCP 的已验收路径见 [UART 执行记录](21-uart-backend-execution.md)。

| 领域 | 已落地 | 尚未验收或未实现 |
| --- | --- | --- |
| BLE L0 | `ble-native` 可选能力：bluest 扫描、取消、服务发现、以服务与特征配对选择 GATT、通知、读写生命周期；Windows 编译，测试使用注入适配器，未启动真实扫描。 | AppService 绑定、真机连接/GATT 重连、AT 方言。关闭时释放本应用通知和句柄，不承诺 OS 的物理断链。 |
| MQTT L0 | 仅本机数字地址的 MQTT 3.1.1、精确主题、QoS 0 二进制收发、保留位、显式重连；主题随载荷一起返回。有限报文与队列，收到半帧后超时则关闭，避免错帧。 | 尚未配真实 Broker、外部网络、通配符、QoS 1/2、TLS、认证或持续保活；重连后需重新订阅。正式版应采用成熟客户端，不把本机预览扩作生产库。 |
| CSV L2 基础 | 按需逐行拉取，支持说明行、列映射、引号和缺值、数值秒时间轴或行号、倍速间隔、回退及可取消定位。验证 12 万数据行。 | 未接实时绘图工作区，无自动日期推断；定位按扫描而不是全文件索引，不承诺百万元素随机定位时延。 |
| RPC L1 | 对照旧 ComBridge 帧向量验证底层编解码、分片和恢复。每条有序流、每个绑定版本独立维护解码器；流结束、丢失或重绑后丢弃残帧。 | 未接设备协议绑定、设备型别命令或 OTA。不能据基础帧通过就宣称 GH3036/GH3220 兼容。 |
| L2 事件 | 可选定容量订阅；慢消费者溢出后丢弃积压并显式报告累计丢失，先恢复收取后读取权威状态；刷新期间再次失步需重试。 | 不是原子快照或按字节限流。旧 UI 仍读原订阅，未承诺端到端有界或高负载录制无损。 |

## 复测

```powershell
pwsh -NoProfile -File scripts/check-format.ps1
cargo test --workspace --locked --offline
cargo test --workspace --locked --offline --features janus-transports/ble-native
cargo clippy --workspace --all-targets --locked --offline --features janus-transports/ble-native -- -D warnings
```

BLE 的普通测试使用模拟适配器；MQTT/TCP 使用本机瞬时回环端点；CSV 使用临时文件。不要在脚本里默认扫描蓝牙、连接任何真实设备或外部服务。

## 后续验收顺序

1. **接入服务，先不做页面**：BLE 连接与取消、MQTT 会话/主题与协议分发、CSV 会话源；分开保留传输特有配置，不把 MQTT topic 或 BLE 特征信息压成裸字节。
2. **协议与过载**：协议注册版本和绑定生命周期进入 L2；录制和可丢弃绘图分别使用相应的队列策略。用自动测试证明断线尾部、重连及错误口径；高吞吐另做量测。
3. **真实端到端**：继续 COM9/COM10 与本机回环，真实 BLE 与外部 Broker 分开授权和验收；随后接正式 TCP/BLE/MQTT 与 CSV 页面。OTA、产测仅在指定设备与协议规范确认后上机。

## 本轮集成基线

本地分类提交：BLE `ecaa829`、`4a675ef`；MQTT `a7928fb`、`f9c349f`；CSV `8cf12af`、`5123b0a`；RPC `4d9380b`、`119bd73`；有界事件 `5a164f7`。最终 Windows 工作区启用 `ble-native` 测试 425 项通过、5 项需显式运行而未自动执行，严格 Clippy、格式检查通过。模拟慢写时，64 条通知全部按序送达；正在写或排队的请求关闭时收到错误，已经交给系统的操作不能撤回。共享下游旧队列仍无界。MQTT 订阅拒绝只影响当前订阅，原连接和已有订阅保留。

## 真实端点专项验证

- Windows 原生 BLE 扫描（`0cea485`）：Janus `NativeBle` 在约 10 秒内收到 237 条广播事件，去重后 15 个设备标识；未连接、配对、读取 GATT 或保存/输出设备名称与地址。随机设备地址可能影响标识计数。该测试显式忽略，默认测试不打开无线电。
- EMQX 的本机测试桥验证：连接 [EMQX 官方公共 Broker](https://www.emqx.com/zh/mqtt-dashboard) `broker.emqx.io:8883`，仅信任测试时指定的 CA 文件并验证主机名，未将 CA 安装到系统。两条 TLS 1.3 连接均通过 Janus MQTT 3.1.1 客户端的 CONNECT/SUBSCRIBE/PUBLISH/RECEIVE/DISCONNECT；使用本次随机的精确主题和 8 字节合成负载，QoS 0、非保留。Python 临时转发仅负责 TLS，生产 Janus 客户端仍不包含原生 TLS 或公共 Broker 配置。
- 真实端点仅用于这两个显式验证项；其余测试仍使用注入 BLE 后端、合成文件与本机回环。没有在本轮验收 BLE 真机连接、持续收发、生产 MQTT TLS、认证或 QoS 1/2。
