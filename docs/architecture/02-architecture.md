# 02 - Janus GPUI 重构：整体架构与边界

> 目标：定义 Janus GPUI 版本的 L0-L3 分层、crate 边界、依赖规则、数据流，以及发布订阅模型。
> 本档是后续 03/04/05/06 号文档的总纲。

> 串口、TCP、BLE Native 和 MQTT 的现行收发、订阅与兼容约定见 [L0 传输会话](l0-sessions.md)。下文保留原始架构规划。

## 1. 分层总览

沿用 docs/design-system/13-combridge-framework.md 提出的四层架构，并映射到新仓库 crate：

| 层级 | crate | 职责 |
|---|---|---|
| L0 传输层 | `janus-core` + `janus-transports` | 统一 Transport trait、串口/BLE/TCP/CSV 回放、RingBuffer |
| L1 协议层 | `janus-protocols` | 帧解析、协议注册表、PlainText/GH3036/GH3220/Lua/JSON |
| L2 应用服务层 | `janus-services` | AppService、DeviceManager、EventBus、PlotPipeline、ToolRegistry、SettingsStore |
| L3 UI 层 | `janus-ui` | gpui-kit 组合实现界面、窗口、页面、图表 |

## 2. crate 边界

```text
janus-ui -> janus-services -> janus-protocols -> janus-core
                 -> janus-transports -> janus-core
janus-tools -> janus-services
janus-core -> （无内部依赖）
```

## 3. 依赖规则

| 依赖方向 | 是否允许 | 说明 |
|---|---|---|
| L3 → L2 | ✅ | UI 通过 AppService 与业务交互 |
| L3 → L1 | ❌ | UI 不直接构造/调用协议 |
| L3 → L0 | ❌ | UI 不直接操作串口/BLE |
| L2 → L1 | ✅ | AppService 使用 ProtocolRegistry |
| L2 → L0 | ✅ | DeviceManager 使用 Transport |
| L1 → L0 | ✅ | 协议解码后可通过 Transport 发送响应 |
| 下层 → 上层 | ❌ | 绝对禁止 |

## 4. 数据流示例

一次串口数据从设备到 UI 的完整流程：

```text
串口设备
   │
   ▼
SerialTransport (L0)
   │
   ▼ 原始字节
PlainTextProtocol (L1)
   │
   ▼ 解码事件 Frame / TextLine / PlotPoint
EventBus (L2)
   ├─► TerminalPage      显示文本
   ├─► PlotPipeline      提取数值
   ├─► Logger            写日志
   └─► FactoryTool       产测判断
```

## 5. 发布订阅与薄层订阅转接

### 5.1 为什么需要薄层？

旧仓库的状态流是：Tauri command → state → event → React。如果重构后让协议层直接回调 UI entity，会导致：
- L1 依赖 L3，违反分层；
- 协议单元测试需要构造 UI；
- 一个事件多个消费者难以扩展。

### 5.2 推荐：L2 EventBus 作为订阅转接层

在 `janus-services` 中实现轻量级 `EventBus`：

```rust
pub enum AppEvent {
    Connected { device_id: u64 },
    Disconnected { device_id: u64 },
    FrameReceived { device_id: u64, frame: Frame },
    TextLine { device_id: u64, line: String },
    PlotPoint { device_id: u64, channel: String, ts: f64, value: f64 },
    Error { device_id: u64, error: janus_core::Error },
}

pub struct EventBus {
    subscribers: Vec<(EventFilter, Box<dyn Fn(&AppEvent, &mut App) + Send>)>,
}

impl EventBus {
    pub fn publish(&self, event: AppEvent, cx: &mut App);
    pub fn subscribe<F>(&mut self, filter: EventFilter, callback: F)
    where F: Fn(&AppEvent, &mut App) + Send + 'static;
}
```

- **发布者**：L1 协议层解码后，调用 `event_bus.publish(event, cx)`；
- **订阅者**：L3 UI entity 在创建时订阅自己关心的 device_id / event 类型；
- **过滤**：避免每个 view 收到全局噪音；
- **多消费者**：同一事件可同时发给日志、绘图、终端、工具箱。

### 5.3 EventBus 与 GPUI entity 的衔接

GPUI 的 `Entity<T>` 是天然订阅目标。EventBus 保存回调闭包或 `WeakEntity<T>`：

```rust
pub fn subscribe_to_terminal(
    &self,
    device_id: u64,
    view: WeakEntity<TerminalPage>,
) {
    self.event_bus.subscribe(
        EventFilter::device(device_id).event_type::<TextLine>(),
        move |event, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.append_line(event.line.clone());
                    cx.notify();
                });
            }
        },
    );
}
```

UI view 收到事件后调用 `cx.notify()` 触发重绘。

### 5.4 同步还是异步？

- 默认同步分发：简单、时序清晰，适合中等吞吐；
- 如需跨线程，可把 EventBus 内部改为 `crossbeam-channel`，但对外 API 不变；
- 高吞吐原始字节流不经过 EventBus，直接走 RingBuffer → 协议解码 → 降采样。

## 6. 错误链

```text
janus_core::Error          通用 IO/超时/连接错误
janus_transports::Error    传输层具体错误
janus_protocols::Error     协议解析错误
janus_services::Error      业务逻辑错误
janus_ui::Error            UI 展示错误（极少）
```

每一层错误包含 `source: Option<Box<dyn std::error::Error>>`，形成链式错误。

## 7. SettingsStore 边界

- 位于 L2，负责持久化；
- 只保存用户偏好：语言、主题、窗口大小、最近连接、协议配置；
- 不保存运行时状态（连接句柄、临时缓存）；
- L3 通过 `AppService::settings()` 读取/写入。

## 8. 线程模型

| 职责 | 线程 |
|---|---|
| GPUI 渲染 | 主线程 |
| UI 事件处理 | 主线程 |
| 串口 I/O | 独立线程或 tokio task |
| BLE I/O | tokio runtime |
| 协议解码 | 传输线程或 tokio task |
| L2 业务逻辑 | GPUI App context |
| 后台任务（CSV/OTA/产测） | tokio spawn |

## 9. 关键边界清单

| 边界 | 规则 |
|---|---|
| UI 不直接打开串口 | 必须通过 DeviceManager → Transport |
| 协议不持有 UI | 只发布事件到 EventBus |
| 工具箱不直接连硬件 | 通过 AppService 申请 Device 句柄 |
| 设置不混运行时状态 | SettingsStore 只存可持久化配置 |
| 图表不做降采样 | PlotPipeline 在 L2 完成降采样 |

## 10. 关联文档

- [01-project-setup.md](../specs/01-project-setup.md) 目录布局
- [03-transport.md](03-transport.md) 传输层
- [04-protocol.md](04-protocol.md) 协议层
- [05-services.md](05-services.md) 服务层详细设计
- [11-migration.md](../upgrade/11-migration.md) 旧代码迁移
