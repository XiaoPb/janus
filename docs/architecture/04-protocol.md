# 04 - Janus GPUI 重构：协议层（L1）

> 本文档描述 Janus GPUI 重构中的协议层（L1），面向实现者。L1 位于 `janus-core` 与 `janus-protocols` 中，负责把 L0 投递的原始字节解析为结构化帧，并把 UI 命令还原为发送字节。

---

## 1. L1 职责

协议层只负责一件事：解释字节。

- 定义统一的 `Protocol` trait，所有协议实现都遵循同一接口。
- 维护 `ProtocolRegistry`，支持协议的注册、查找、绑定、解绑。
- 实现多种协议：PlainText、GH3036、GH3220、LuaScriptProtocol、JsonProtocol。
- 把解析结果封装为 `Frame`，并通过 L2 EventBus 发布为 `AppEvent`，供 gpui-kit 界面订阅。
- 不直接操作串口/BLE/TCP，不持有 GPUI Entity，不管理 UI 状态。

---

## 2. Protocol trait

```rust
pub type ProtocolId = SmolStr;

#[async_trait]
pub trait Protocol: Send + Sync {
    fn id(&self) -> ProtocolId;
    fn name(&self) -> String;
    fn description(&self) -> Option<String>;

    /// 本协议可绑定到哪些 TransportKind
    fn supported_transports(&self) -> Vec<TransportKind>;

    /// 能力声明：通道、命令模板、特性标志
    fn capabilities(&self) -> Capabilities;

    /// 绑定到某个 transport 实例；协议可保存 sender 用于主动发送。
    fn bind(&mut self, transport_id: TransportId, sender: TransportSender);

    /// 解绑：清理状态机、停止定时任务、释放 sender。
    fn unbind(&mut self, transport_id: TransportId);

    /// 解析一帧或多帧。一个 DataPacket 可能包含多个应用帧，也可能不足一帧。
    fn parse(&mut self, packet: DataPacket) -> Vec<Frame>;

    /// 根据命令名和参数生成要发送的字节。
    fn build_command(
        &mut self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<Vec<u8>, ProtocolError>;
}
```

### 2.1 生命周期

```text
1. 注册：ProtocolRegistry::register(Box<dyn Protocol>)
2. 绑定：ProtocolRegistry::bind(protocol_id, transport_id, sender)
         └─> protocol.bind(...)
3. 运行：DeviceManager 收到 DataPacket 后调用 parse -> 产生 Frame -> 上送 L2
         TX 由 UI 调用 build_command -> TransportSender::send -> L0
4. 解绑：ProtocolRegistry::unbind(...)
         └─> protocol.unbind(...)
5. 注销：ProtocolRegistry::unregister(protocol_id)
         └─> 先强制解绑所有 transport
```

---

## 3. ProtocolRegistry

```rust
pub struct ProtocolRegistry {
    protocols: Arc<RwLock<HashMap<ProtocolId, Box<dyn Protocol>>>>,
    bindings: Arc<RwLock<HashMap<BindingKey, BindingState>>>,
}

struct BindingKey {
    protocol_id: ProtocolId,
    transport_id: TransportId,
}

struct BindingState {
    transport_id: TransportId,
    sender: TransportSender,
}

impl ProtocolRegistry {
    pub fn new() -> Self;
    pub fn register(&self, protocol: Box<dyn Protocol>) -> Result<(), RegistryError>;
    pub fn unregister(&self, id: &ProtocolId) -> Result<(), RegistryError>;
    pub fn list(&self) -> Vec<ProtocolDescriptor>;
    pub fn list_for_transport(&self, kind: TransportKind) -> Vec<ProtocolDescriptor>;
    pub fn bind(
        &self,
        protocol_id: &ProtocolId,
        transport_id: TransportId,
        sender: TransportSender,
    ) -> Result<BindingToken, RegistryError>;
    pub fn unbind(&self, token: BindingToken) -> Result<(), RegistryError>;
    pub fn binding_for_transport(&self, transport_id: &TransportId) -> Option<ProtocolId>;
}
```

- 注册发生在启动时或 Lua 脚本热加载后，仅表示“可用”。
- 绑定由 L2 在设备连接成功后根据用户选择触发，绑定后协议才进入运行态。
- `bind` 返回 `BindingToken`，解绑凭 token 进行，避免并发竞态。
- Registry 内部使用 `RwLock`；`parse` 调用持有 `&mut self`，每个 transport 对应独立协议实例，多设备并发互不阻塞。

---

## 4. Frame 模型

```rust
pub struct Frame {
    pub device_id: TransportId,
    pub timestamp: Instant,
    pub channel: String,
    pub value: Option<f64>,
    pub raw: Vec<u8>,
    pub direction: Direction,
    pub event: Option<FrameEvent>,
}

pub enum FrameEvent {
    Connected,
    Disconnected,
    Error { message: String },
    OtaProgress { percent: u8 },
    FactoryResult { plan_id: String, passed: bool },
}
```

### 4.1 设计要点

- `device_id` 即对应 Transport 的 id，L2 据此把帧路由到正确的设备视图。
- `timestamp` 沿用 `DataPacket` 的时间戳，保证全链路时间基准一致。
- `value = None` 表示缺数据或纯事件，图表层应显示缺口而不是插值为 0。
- `raw` 保留原始 payload，便于日志、调试、CSV 回放。
- `direction` 区分 RX/TX，设备页日志区按方向着色。
- 事件与数值可共存，例如 OTA 进度帧可 `value = Some(percent as f64)`。

---

## 5. 协议实现

### 5.1 PlainTextProtocol

最简透传协议，用于任意文本/十六进制串口数据。

```rust
pub struct PlainTextProtocol {
    mode: PlainTextMode,
    line_separator: Vec<u8>,
}

pub enum PlainTextMode {
    Text,
    Hex,
}
```

- `supported_transports`：返回所有 `TransportKind`。
- Text 模式按 `\r\n` / `\n` 分帧，每行生成一个 `channel = "text"` 的帧。
- Hex 模式把空格分隔的两位十六进制字符解析为字节，生成 `channel = "raw"` 的帧。
- 解析失败时生成 `channel = "parse_error"` 的事件帧。

### 5.2 GH3036 / GH3220

- 复用原 Janus 项目已实现的 Goodix 健康传感器状态机。
- 状态机实例按 `transport_id` 隔离，每个绑定对应一个解析器。
- `supported_transports`：Serial + BLE-Native。
- `capabilities` 返回通道列表、命令模板、特性标志（OTA、产测、实时绘图、原始日志）。

```rust
pub struct Gh3036Protocol {
    state: Gh30xxStateMachine,
    sender: Option<TransportSender>,
    transport_id: Option<TransportId>,
}

impl Protocol for Gh3036Protocol {
    fn id(&self) -> ProtocolId { "gh3036".into() }
    fn name(&self) -> String { "GH3036".into() }

    fn supported_transports(&self) -> Vec<TransportKind> {
        vec![TransportKind::Serial, TransportKind::BleNative]
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            channels: vec![
                ChannelInfo { name: "ppg".into(), unit: Some("nW".into()), kind: ChannelKind::Numeric, .. },
                ChannelInfo { name: "acc_x".into(), unit: Some("g".into()), kind: ChannelKind::Numeric, .. },
                ChannelInfo { name: "temp".into(), unit: Some("°C".into()), kind: ChannelKind::Numeric, .. },
            ],
            commands: vec![
                CommandTemplate { name: "start_sampling".into(), label: "开始采样".into(), .. },
                CommandTemplate { name: "stop_sampling".into(), label: "停止采样".into(), .. },
            ],
            flags: ProtocolFlags { supports_ota: true, supports_factory: true, supports_realtime_plot: true, supports_raw_log: true },
        }
    }

    fn bind(&mut self, transport_id: TransportId, sender: TransportSender) {
        self.transport_id = Some(transport_id);
        self.sender = Some(sender);
    }

    fn unbind(&mut self, _transport_id: TransportId) {
        self.state.reset();
        self.sender = None;
        self.transport_id = None;
    }

    fn parse(&mut self, packet: DataPacket) -> Vec<Frame> {
        self.state.feed(&packet.payload);
        self.state.drain_frames()
            .into_iter()
            .map(|f| Frame {
                device_id: self.transport_id.unwrap_or_default(),
                timestamp: packet.timestamp,
                channel: f.channel,
                value: f.value,
                raw: f.raw,
                direction: Direction::Rx,
                event: None,
            })
            .collect()
    }

    fn build_command(&mut self, name: &str, args: &serde_json::Value) -> Result<Vec<u8>, ProtocolError> {
        match name {
            "start_sampling" => self.state.build_start_cmd(args),
            "stop_sampling" => self.state.build_stop_cmd(),
            _ => Err(ProtocolError::UnknownCommand(name.into())),
        }
    }
}
```

GH3220 结构与 GH3036 相同，仅状态机帧头、通道列表不同。

### 5.3 LuaScriptProtocol

- 基于 `mlua` 提供脚本化协议扩展。
- 每个脚本拥有独立 Lua VM；沙箱禁用 `io`、`os`、`package`、`debug` 等危险库。
- 注入只读辅助函数：`hex_to_bytes`、`crc8`、`crc16_modbus`。
- 通过 `set_hook` 限制指令数，防止死循环。
- 脚本导出 `parse_hook(raw_bytes)` 与 `command_hook(name, args)`。
- 热加载：监听插件目录，保存后触发重载；语法错误时保留旧实例并提示。

```lua
function parse_hook(raw)
  local frames = {}
  if #raw < 12 then return frames end
  local ax = bytes_to_f32le(raw, 1)
  local ay = bytes_to_f32le(raw, 5)
  local az = bytes_to_f32le(raw, 9)
  return {
    { channel = "accel_x", value = ax },
    { channel = "accel_y", value = ay },
    { channel = "accel_z", value = az },
  }
end

function command_hook(name, args)
  if name == "set_range" then
    local map = { ["2g"] = 0, ["4g"] = 1, ["8g"] = 2, ["16g"] = 3 }
    return { 0x55, 0x01, map[args.range] or 0 }
  end
  return {}
end
```

### 5.4 JsonProtocol

- 面向通用传感器/AT 模块，通过 JSONPath 提取 channel 与 value。
- 每行 JSON 生成一个 `Frame`。
- 适合 MQTT、TCP 透传传感器，以及用户不想写 Lua 的简单 JSON 设备。

```rust
pub struct JsonProtocol {
    config: JsonProtocolConfig,
    sender: Option<TransportSender>,
}

pub struct JsonProtocolConfig {
    pub channel_path: String,
    pub value_path: String,
    pub timestamp_path: Option<String>,
    pub default_channel: String,
    pub allow_invalid_utf8: bool,
}
```

示例配置：

```yaml
id: json-env
name: JSON 环境传感器
supported_transports: [tcp]
capabilities:
  channels:
    - { name: temperature, unit: "°C", kind: numeric }
    - { name: humidity, unit: "%RH", kind: numeric }
json_config:
  channel_path: "$.type"
  value_path: "$.value"
  timestamp_path: "$.ts"
  default_channel: "unknown"
```

---

## 6. 发布 AppEvent 到 L2 EventBus

```text
L0 Transport ──DataPacket──▶ L1 Protocol ──Frame──▶ L2 DeviceManager
                                                         │
                                                         ▼
                                                   AppEvent::FrameReceived
                                                         │
                                                         ▼
                                                   EventBus ──▶ gpui-kit UI
```

- `DeviceManager` 把收到的 `Frame` 包装为 `AppEvent::FrameReceived { device_id, frame }`。
- `EventBus` 位于 `janus-services`，使用订阅者模式向 L3 分发事件。
- UI 组件通过 gpui-kit 的订阅机制监听 `FrameReceived`，更新图表、日志、状态。
- TX 方向：UI 调用 L2 CommandService，后者调用 `Protocol::build_command`，再通过 `TransportSender::send` 到达 L0。

---

## 7. 边界说明

| L1 不做 | 由谁负责 |
|---|---|
| 打开/关闭串口、BLE 扫描、MTU 协商 | L0 Transport |
| 维护 GPUI Entity、窗口状态、图表渲染 | L3 gpui-kit |
| 降采样、多图管理、CSV 回放逻辑 | L2 PlotPipeline / CsvReplayService |
| OTA/产测业务状态机 | L2 ToolRegistry |
| 用户配置持久化 | L2 SettingsStore |

L1 唯一拥有的状态是协议解析器状态机、命令模板、Lua VM。所有对外交互都通过 trait 边界完成。

---

## 8. 关联文档

- [02-architecture.md](02-architecture.md)：crate 分层与整体架构。
- [03-transport.md](03-transport.md)：L0 传输层，DataPacket 与 Transport trait 的详细设计。
- [05-services.md](05-services.md)：L2 服务层，DeviceManager、CommandService 与 EventBus。
- [11-migration.md](../upgrade/11-migration.md)：从 Tauri+React 到 GPUI+Rust 的迁移策略。
