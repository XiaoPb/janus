# L0 传输会话

串口、TCP 客户端、BLE Native、MQTT 3.1.1（明文 TCP 或 TLS） 共用 `janus_transports::session::Transport`。该 trait 也以 `janus_transports::SessionTransport` 导出。应用通过 `janus_services` 使用会话，UI 无需直接依赖 L0。

## 创建和发送

| 通道 | L0 会话构造 | 发送 | 接收边界 |
|---|---|---|---|
| 串口 | `Session::from(SerialTransport::new(config))` | `SendRequest::bytes(data)` | Stream |
| TCP | `Session::from(TcpTransport::new(addr)?)` | `SendRequest::bytes(data)` | Stream |
| BLE Native | `Session::from(BleTransport::new(backend, cfg))` | 默认使用配置中的 TX 特征值 | Notification |
| MQTT 明文 TCP | `mqtt::session(addr, client_id, timeout)` | `SendRequest::topic(topic, data)` | Message |
| MQTT TLS | `mqtt::tls_session(host, port, client_id, ca, timeout)` | `SendRequest::topic(topic, data)` | Message |

在 GPUI 中，TCP 与 MQTT 使用后台执行器调用 `NetworkTarget::open()` 完成握手，再由 `AppService::attach_network()` 注册。使用 `request_disconnect(key)` 异步关闭。重新连接创建新的会话并需要重新订阅。TLS 只信任选定的 CA，并校验服务器名称。默认不会自动连接公共服务。

BLE 扫描使用 `janus_services::scan_ble(duration)`，异步返回按设备 ID 去重的广播结果。该路径与已有的 GATT 收发能力独立。

BLE 需要启用 `ble-native`。RX 和 TX 分别携带 GATT 路径，写入响应方式沿用连接配置。MQTT 只支持精确 Topic 和 QoS 0，发布请求可以设置 `retain`。不支持的路由和选项会被拒绝。

在 L0 对每个会话调用一次 `take_events()`，再调用 `open()`。连接请求立即返回，收到 `Opened` 后才能提交发送。收到 `Closed` 后，可在原会话上重新 `open()`，继续读取同一接收端。重连不会自动重发命令或恢复 MQTT 订阅。

- `send()` 和 `execute()` 返回请求编号，表示请求进入队列。
- 成功写入产生带编号的 `Data(Tx)`，失败或取消产生 `SendFailed`。MQTT 的 TX 表示本地写入完成，不代表远端确认。
- `execute(Control::Subscribe(topic))` 向 Broker 订阅，结果通过 `CommandCompleted` 返回。Broker 可以先发送保留消息，再发送 SUBACK。订阅被拒绝时连接仍可用。
- `Data(Rx)` 无请求编号。L0 使用 `Arc<[u8]>` 共享字节。对于 MQTT，每条消息独立解析，跨消息不拼接半行。
- `close()` 请求停止。继续消费数据和未决请求的结果，直到 `Closed`。致命错误通过 `Error` 报告，每个连接周期只产生一个 `Closed`。

## 服务层订阅

```rust
use janus_services::{AppEvent, AppEventKind, AppService, Control, EventFilter, SendRequest};
use std::time::Duration;

let mut app = AppService::new();
let raw = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
let key = app.connect_mqtt("127.0.0.1:1883".parse()?, "janus1", Duration::from_secs(2))?;
let app = app.into_background()?;
app.lock().unwrap().execute(key, Control::Subscribe("device/status".into()))?;
app.lock().unwrap().send_request(key, SendRequest::topic("device/cmd", b"ping".to_vec()))?;

while let Ok(AppEvent::Transport { session, sequence, event }) = raw.recv() {
    println!("{session:?} #{sequence} {event:?}");
    if matches!(event, janus_services::TransportEvent::Closed { .. }) {
        break;
    }
}
```

服务层的串口、TCP 和 MQTT 连接函数等待握手完成，应在允许阻塞的上下文使用。BLE 可通过 `begin_ble` 在后台准备连接，随后 `attach_ble`。MQTT 显式重连会推进 epoch，旧键立即无效。失败后通过 `session_key(id)` 取得新的键再重试。序号从 1 开始，只在同一 SessionKey 内比较。

一个 AppService 只选一种驱动方式。无界面运行可用 `into_background()`。GPUI 等待 `wakeups().recv_async()` 后调用 `dispatch_ready()`，每个会话每批最多处理 32 个事件，有积压时再次唤醒。旧嵌入程序可以手动调用 `pump()`。旧 MQTT 的 `mqtt_submit/mqtt_poll` 使用兼容队列，新代码直接消费事件。不要让多个驱动同时竞争同一唤醒信号。

## 背压与录制

每个会话最多有 32 个待完成请求，另为关闭预留位置。L0 的 128 项事件队列满时对生产者施加背压。持续消费这一队列，业务广播由 EventBus 完成。原始 `subscribe` 使用无界队列，慢速视图宜使用 `subscribe_bounded`，收到 `Lagged` 后重新获取快照。

录制仍使用独立有界写入线程。单包上限为 64 KiB，超过限制或录制队列满时状态变为 `Failed`。MQTT 录制在原有文件旁增加 `mqtt.tsv`，按消息写入毫秒、方向、字节数、retain 和转义后的 Topic，包括空消息。原始 v1 回放仍按字节索引读取，不会自动恢复 Topic。停止录制后等待 `RecordingStatus::Finished` 再读取文件。

## 2026-12-14 本机验证

以下记录来自 Windows 上的实际运行，测试基线为 `d0c7fa6` 加本次改动。BLE 的设备数量随广播时间、距离和广播地址变化。

| 路径 | 结果 |
|---|---|
| COM9 ↔ COM10 | 虚拟串口对两轮打开、收发及关闭成功，COM9 累计发 62 B、收 70 B，COM10 累计发 70 B、收 62 B。服务层串口收发与录制测试通过。 |
| BLE 扫描 | 服务层扫描 10 秒得到 18 个去重 ID，其中 12 个有名称，18 个有 RSSI。另一次底层扫描收到 250 次广播、15 个去重 ID。未连接外设。 |
| TCP | 应用服务本机回显返回相同的 8 字节载荷。隐藏窗口调用实际 TCP 页面连接及发送逻辑，通过日志核对 RX。 |
| MQTT | 使用指定 PEM 连接 broker.emqx.io:8883，订阅收到 SUBACK，发布后核对独立 RX 的 Topic、8 字节随机载荷和 retain=false。原生 TLS 传输测试也独立核对了 RX。 |

全工作区完成格式检查、严格 Clippy 和编译。常规测试 464 项通过，默认忽略的 10 项另行执行并全部通过。隐藏窗口的 `--smoke-hardware` 绘制四个通信页面，其中仅 TCP 执行了页面收发。其他通道的实测经过服务层或传输层。

复测时需确保串口对可独占使用、蓝牙开启且附近有广播设备，并允许向公共 Broker 发布随机测试数据。以下命令会访问上述设备和网络。

```powershell
$env:JANUS_TEST_PAIR = "COM9:COM10"
$env:JANUS_EMQX_CA = "F:\Downloads\broker.emqx.io-ca.crt"
$env:JANUS_TEST_EMQX = "1"
cargo test --locked -p janus-transports -p janus-services --all-features -- --ignored --test-threads=1 --nocapture
```

## R6 实时界面边界

硬件模式复用原有 R6 设备页、参数表单、会话标签和收发终端。UI 通过 AppService 获取按 SessionKey（包括 epoch）隔离的状态、收发计数及事件；旧会话的延迟事件不会写入新标签。切换页面不启动扫描、连接或订阅。模拟场景仅在显式指定 Mock 模式时使用，不显示为真机结果。

| 页面 | 当前硬件模式 | 暂不可用 |
|---|---|---|
| 串口 | 枚举、连接和收发，沿用现有实机终端 | 以已验收的串口能力为准 |
| BLE | 手动扫描；会话按特征切换发送、筛选记录；协议绑定独立选择 RX/TX | 主动读取任意特征、未实现的传感协议 |
| TCP | IPv4、IPv6 或主机名的客户端收发；默认填入系统路由选出的本机地址；独立本机回显入口 | TCP 监听 |
| MQTT | 原生 TLS（默认）或显式明文 TCP，精确主题 QoS 0，可保留发布 | QoS 1/2、账户认证及通配主题 |

BLE / TCP / MQTT 页中未接入的录制、循环发送和运行期参数热更新不提供模拟成功反馈。前文的实机结果是历史验收；常规回归只跑离线和本机回环，不自动触发蓝牙扫描、占用串口或访问公共 Broker。

本轮 R6 回归（ee40f78）：工作区 468 项通过、10 项忽略，严格 Clippy 通过。Windows 隐藏窗口遍历 8 个硬件模式页面并完成 TCP 本机回显；显式 Mock 模式覆盖 78 个场景。另以正常窗口检查主页、串口、BLE、MQTT、设备协议及工具箱。未重复执行外部设备或公共 Broker 专项测试。

## GH3220 专项与扫描列表

- 手动扫描后用 GPUI Kit List 展示设备；点击或方向键选择不会发起连接。仅显式点击连接才连接所选设备。正式模式不检查 GH 广播名；专用 GH 真机脚本才按唯一广播名筛选，并要求 Notify 0003 和 Write 0004 同服务且能力匹配。地址仅用于显示，可能随广播轮换；bluest 0.7 未公开原始 watcher BluetoothAddress；Windows 兼容回退不依赖 Debug 格式，也不假定 ID 永远遵循某种编码，仅接受系统 DeviceId 的明确本机和对端地址对，其他情况显示不可用，内部仍以原生句柄区分设备。
- 2026-12-14 隐藏 Windows 真机入口 b91a6fc：5 秒内收到 31 个通知（5754 B），30 个数据封包和 1 个固件版本响应，CRC 和长度错误均为零。只发送一次 GET_VER(FW)（6 B），主动断开并观察到 Closed。封包统计不代表样本有效性或高负载无损。
- 真机专项需单独授权、专用环境变量 JANUS_TEST_GH3220=GH3220_Nordic 和 --smoke-gh3220，不纳入日常测试。调试版 --ble-list-demo 仅展示 90 条合成行，不代表扫描或真机验收。

## 正式连接与测试门禁审查（2026-12-15）

- 串口：正式路径按系统端口枚举及所选设备工作，两套 GH 协议的命令不依赖端口号。COM9/COM10 只用于显式运行的串口、GH µProtocol、GH RPC 和简单协议的验收用例。
- BLE：按原生 ID 区分会话，不按广播名限制。在「扫描与连接」可填写 Notify/Indicate（RX）或 Write（TX）特征 UUID，接受 4/8 位短 UUID 或完整 UUID。手填值会验证特征属性和唯一性，两项都指定时允许跨服务；找不到或有歧义时不回退。留空时，连接页提供初始收发特征，连接后可手动切换。
- BLE 会话在明确连接设备时尝试订阅可用的 Notify/Indicate 特征。收发记录显示实际 UUID，默认展示全部记录，可用「记录 UUID」筛选而不改变订阅；同一特征 UUID 出现在不同服务时，以服务 UUID 区分。「发送到」仅切换当前终端发送目标，不自动发送、不重连，也不修改协议绑定。会话「参数」的手填值仍只用于下次连接。
- BLE 协议绑定在当前会话实际可用的特征中独立选择 RX 和 TX。协议解析、匹配响应只使用所选 RX，协议命令使用所选 TX；终端仍可独立查看和收发其他特征。
- TCP：正式客户端接受 IPv4、IPv6 和主机名，端口须有效；新建时使用系统路由选出的本机地址（不是网关），无可用地址时留空，可手动修改；不自动连接。回显入口独立。监听是未实现功能，并非测试白名单。
- MQTT：TLS 失败不得降级，测试 CA 环境变量不进入普通页面；明文 TCP 要用户主动选。Client ID 按 MQTT UTF-8 字段校验，不额外限制为 23 个 ASCII 字母数字，具体 Broker 的命名策略仍可能拒绝。支持显式保留发布；清除 Broker 保留消息需要再次确认。认证、QoS 1/2 和通配订阅未实现。
- 协议：已实现命令按当前会话、协议版本、路由及返回格式校验；不按测试设备名、端口或测试环境变量决定是否可用。没有可核对的线协议或返回语义的命令不得伪造成功；未接入实链路的循环发送、运行期参数热更新等功能不伪装为可用。
- 普通启动忽略残留的测试模式设置，不进入 Mock。模拟、材质探针及真机专项只能由显式参数触发。串口虚拟对、TCP/MQTT 非回环用例均通过；网络用例只连接本机指定网卡地址上的临时测试服务。BLE 使用 GATT 路由回归，没有新增真机实测，MQTT 未访问公共 Broker。
