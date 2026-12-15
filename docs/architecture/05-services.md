# 05 - Janus GPUI 重构：应用服务层（L2）

> 本档详细说明 `janus-services` 的设计，重点回答「发布订阅要不要薄层做订阅转接」：
> **要，L2 必须有一个 EventBus 作为订阅转接层**，把 L1 协议事件转发给 L3 UI、日志、绘图、工具箱等消费者。

## 1. L2 职责

`janus-services` 是业务中台，向上为 `janus-ui` 提供统一 API，向下协调 `janus-protocols` 和 `janus-transports`。

| 模块 | 职责 |
|---|---|
| `AppService` | 全局协调中心，持有 L1/L0 实例，暴露给 UI 的入口 |
| `DeviceManager` | 设备生命周期：扫描、连接、断开、句柄管理 |
| `EventBus` | **发布订阅转接层** |
| `PlotPipeline` | 数据队列、降采样、时序对齐、缓存 |
| `ToolRegistry` | 工具箱注册表 |
| `CsvReplayService` | CSV 回放服务 |
| `SettingsStore` | 持久化用户偏好 |
| `Logger` | 运行日志、数据日志 |

## 2. AppService 作为协调中心

```rust
pub struct AppService {
    device_manager: DeviceManager,
    protocol_registry: ProtocolRegistry,
    event_bus: EventBus,
    plot_pipeline: PlotPipeline,
    tool_registry: ToolRegistry,
    settings: SettingsStore,
    logger: Logger,
}
```

UI 只与 `AppService` 交互：

```rust
impl AppService {
    pub fn connect(&mut self, params: ConnectParams) -> Result<DeviceHandle>;
    pub fn disconnect(&mut self, device_id: u64);
    pub fn send(&mut self, device_id: u64, data: Vec<u8>);
    pub fn settings(&self) -> &SettingsStore;
    pub fn event_bus(&self) -> &EventBus;
    pub fn plot_pipeline(&self) -> &PlotPipeline;
}
```

## 3. DeviceManager

| 方法 | 说明 |
|---|---|
| `scan(transport_type)` | 扫描串口/BLE/TCP 设备 |
| `connect(params)` | 打开传输层，绑定协议，返回 device_id |
| `disconnect(device_id)` | 关闭传输，清理订阅 |
| `send(device_id, data)` | 通过指定设备发送数据 |
| `device(device_id)` | 获取设备运行时信息 |

DeviceManager 不直接给 UI 发事件，所有状态变化都通过 EventBus 发布。

## 4. EventBus：发布订阅转接层

### 4.1 位置与必要性

**EventBus 位于 `janus-services`，是 L2 的核心组件。**

为什么必须在 L2 做一层订阅转接？

| 问题 | 解决方案 |
|---|---|
| L1 协议层不能直接依赖 L3 UI | 协议只发布事件到 EventBus |
| UI 只需要关心自己订阅的设备 | EventFilter 按 device_id / event 类型过滤 |
| 一个事件需要多个消费者 | EventBus 同时分发给终端、日志、绘图、工具 |
| 单元测试协议不需要构造 UI | 测试用 mock subscriber 即可 |
| 未来换 UI 框架 | 只改 L3，L1/L2 不变 |

### 4.2 事件定义

```rust
#[derive(Clone, Debug)]
pub enum AppEvent {
    // 设备生命周期
    Connected { device_id: u64, transport: TransportType },
    Disconnected { device_id: u64, reason: DisconnectReason },

    // 原始/解码数据
    FrameReceived { device_id: u64, frame: Frame },
    TextLine { device_id: u64, line: String, direction: Direction },

    // 数值通道（给绘图）
    PlotPoint { device_id: u64, channel: String, ts: f64, value: f64 },

    // 错误与状态
    Error { device_id: u64, error: janus_core::Error },
    Status { device_id: u64, status: DeviceStatus },

    // 工具箱事件
    ToolProgress { tool_id: String, progress: f64 },
    ToolFinished { tool_id: String, result: ToolResult },
}
```

### 4.3 过滤与订阅 API

```rust
#[derive(Clone, Debug, Default)]
pub struct EventFilter {
    pub device_id: Option<u64>,
    pub event_type: Option<EventTypeId>,
}

impl EventFilter {
    pub fn device(id: u64) -> Self { ... }
    pub fn event_type<T: 'static>() -> Self { ... }
}

pub struct EventBus {
    subscribers: Vec<(EventFilter, Box<dyn Fn(&AppEvent, &mut App) + Send>)>,
}

impl EventBus {
    pub fn publish(&self, event: AppEvent, cx: &mut App) {
        for (filter, callback) in &self.subscribers {
            if filter.matches(&event) {
                callback(&event, cx);
            }
        }
    }

    pub fn subscribe<F>(&mut self, filter: EventFilter, callback: F)
    where
        F: Fn(&AppEvent, &mut App) + Send + 'static,
    {
        self.subscribers.push((filter, Box::new(callback)));
    }
}
```

### 4.4 与 GPUI Entity 的订阅示例

TerminalPage 订阅设备文本事件：

```rust
impl TerminalPage {
    pub fn new(device_id: u64, app_service: &mut AppService, cx: &mut Context<Self>) -> Self {
        let weak_view = cx.entity().downgrade();
        app_service.event_bus().subscribe(
            EventFilter::device(device_id).event_type::<TextLine>(),
            move |event, cx| {
                if let AppEvent::TextLine { line, direction, .. } = event {
                    if let Some(view) = weak_view.upgrade() {
                        view.update(cx, |view, cx| {
                            view.append_line(line.clone(), *direction);
                            cx.notify();
                        });
                    }
                }
            },
        );

        Self { device_id, lines: vec![] }
    }
}
```

### 4.5 同步 vs 异步分发

| 模式 | 适用场景 | 说明 |
|---|---|---|
| 同步分发 | 默认 | 简单、时序清晰，适合 Janus 这种中等吞吐工具 |
| crossbeam-channel | 跨线程消费 | EventBus 内部改 channel，对外 API 不变 |
| 高吞吐字节流 | 不走 EventBus | 直接 RingBuffer → 协议解码 → PlotPipeline 降采样 |

### 4.6 要不要更重的消息总线？

不需要。Janus 不是高并发消息系统，EventBus 保持轻量即可。避免引入 Kafka/RabbitMQ/Redis 等外部依赖。

## 5. PlotPipeline

| 阶段 | 职责 |
|---|---|
| 输入 | 接收 L1 解码后的 PlotPoint |
| 缓冲 | 按 channel 分 RingBuffer |
| 降采样 | LTTB 或最大最小值降采样，控制绘图点数量 |
| 时序对齐 | 多通道时间戳对齐 |
| 输出 | 向 UI 提供查询接口 |

```rust
pub struct PlotPipeline {
    channels: HashMap<String, PlotChannel>,
    downsampler: Downsampler,
    max_points: usize,
}

impl PlotPipeline {
    pub fn push(&mut self, point: PlotPoint);
    pub fn range(&self, channel: &str, start: f64, end: f64) -> &[PlotPoint];
    pub fn channels(&self) -> Vec<String>;
}
```

## 6. ToolRegistry

```rust
pub trait ToolPlugin: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> SharedString;
    fn run(&mut self, ctx: ToolContext, cx: &mut App) -> Result<ToolHandle>;
    fn stop(&mut self, handle: ToolHandle);
}

pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn ToolPlugin>>,
}
```

UI 从 ToolRegistry 读取可用工具列表，动态生成工具页面。

## 7. CsvReplayService

- 实现 `Transport` trait，把 CSV 文件当作一个「虚拟设备」；
- 支持按时间戳回放、加速/减速、循环回放；
- 复用 L1 协议解码，因此 CSV 数据可以是原始字节或已解析通道。

## 8. SettingsStore

```rust
pub struct SettingsStore {
    language: String,
    theme: ThemeMode,
    window_bounds: WindowBounds,
    recent_connections: Vec<ConnectionProfile>,
    protocol_configs: HashMap<String, ProtocolConfig>,
}
```

- 启动时从磁盘加载；
- 修改后延迟持久化；
- 只保存用户偏好，不保存运行时状态。

## 9. Logger

- 运行日志：tracing 输出到文件；
- 数据日志：把原始字节或解码帧写入 `.cblog` / `.csv`；
- 通过 EventBus 订阅所有事件实现。

## 10. 关联文档

- [02-architecture.md](02-architecture.md) 整体架构
- [03-transport.md](03-transport.md) 传输层
- [04-protocol.md](04-protocol.md) 协议层
- [06-ui-framework.md](06-ui-framework.md) UI 框架
- [09-chart.md](../specs/09-chart.md) 绘图方案
- [10-tools.md](../specs/10-tools.md) 工具箱
- [11-migration.md](../upgrade/11-migration.md) 旧代码迁移
