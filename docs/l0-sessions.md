# L0 传输会话

串口、回环 TCP、BLE Native、回环 MQTT 3.1.1 共用 `janus_transports::session::Transport`。该 trait 也以 `janus_transports::SessionTransport` 导出。应用通过 `janus_services` 使用会话，UI 无需直接依赖 L0。

## 创建和发送

| 通道 | L0 会话构造 | 发送 | 接收边界 |
|---|---|---|---|
| 串口 | `Session::from(SerialTransport::new(config))` | `SendRequest::bytes(data)` | Stream |
| TCP | `Session::from(TcpTransport::new(addr)?)` | `SendRequest::bytes(data)` | Stream |
| BLE Native | `Session::from(BleTransport::new(backend, cfg))` | 默认使用配置中的 TX 特征值 | Notification |
| MQTT | `mqtt::session(addr, client_id, timeout)` | `SendRequest::topic(topic, data)` | Message |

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
