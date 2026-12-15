# 03 - Janus GPUI 重构：传输层（L0）

> 本文档描述 Janus GPUI 重构中最底层的传输层（L0），面向实现者。L0 位于 `janus-core` 与 `janus-transports` 中，向上为 L1 协议层和 L2 DeviceManager 提供统一的字节流抽象。

---

## 1. L0 职责

传输层只关心一个字：字节。

- 提供统一的 `Transport` trait，屏蔽串口、BLE、TCP、CSV 回放等介质的差异。
- 负责设备扫描、连接建立、连接生命周期、优雅关闭。
- 为每个 Transport 实例维护独立的 `RingBuffer`，解耦 I/O 线程与协议解码线程。
- 通过事件通道把状态、错误、断线等通知到 L2 DeviceManager。
- 不解释协议、不持久化数据、不直接更新 GPUI 界面。

---

## 2. Transport trait

### 2.1 核心 trait

```rust
pub type TransportId = Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransportKind {
    Serial,
    BleNative,
    BleAt,
    Tcp,
    CsvReplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Closed,
    Opening,
    Open,
    Closing,
}

#[async_trait]
pub trait Transport: Send + Sync {
    fn id(&self) -> TransportId;
    fn kind(&self) -> TransportKind;
    fn state(&self) -> ConnectionState;

    /// 应用配置；必须在 Closed 状态下调用，否则返回 AlreadyOpen。
    fn configure(&mut self, config: TransportConfig) -> Result<(), TransportError>;

    /// 建立物理/逻辑连接。内部先切换到 Opening，成功后再到 Open。
    async fn open(&mut self) -> Result<(), TransportError>;

    /// 优雅关闭；内部先切换到 Closing，再到 Closed。
    async fn close(&mut self) -> Result<(), TransportError>;

    /// 发送原始字节；要求状态为 Open。
    async fn send(&mut self, data: &[u8]) -> Result<(), TransportError>;

    /// 订阅接收到的原始数据包。多次订阅返回独立 receiver。
    fn subscribe(&self) -> mpsc::UnboundedReceiver<DataPacket>;

    /// 订阅状态与生命周期事件（连接、断开、错误等）。
    fn subscribe_events(&self) -> mpsc::UnboundedReceiver<TransportEvent>;

    /// 当前 RX/TX 统计，供状态栏展示。
    fn stats(&self) -> TransportStats;
}
```

### 2.2 错误类型

```rust
#[derive(Debug, Clone, thiserror::Error)]
pub enum TransportError {
    #[error("transport already open")]
    AlreadyOpen,
    #[error("transport not open")]
    NotOpen,
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("open failed: {0}")]
    OpenFailed(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("send timeout")]
    SendTimeout,
    #[error("disconnected")]
    Disconnected,
    #[error("unsupported operation for {kind}")]
    Unsupported { kind: TransportKind },
    #[error("scan cancelled")]
    ScanCancelled,
    #[error("other: {0}")]
    Other(String),
}
```

### 2.3 配置与数据包

```rust
#[derive(Clone, Debug)]
pub enum TransportConfig {
    Serial(SerialConfig),
    BleNative(BleConfig),
    BleAt(BleAtConfig),
    Tcp(TcpConfig),
    CsvReplay(CsvReplayConfig),
}

#[derive(Clone, Debug)]
pub struct DataPacket {
    pub timestamp: Instant,
    pub payload: Vec<u8>,
    pub meta: PacketMeta,
}

#[derive(Clone, Debug)]
pub struct PacketMeta {
    pub direction: Direction,
    pub kind: TransportKind,
    pub interface: String,
    pub rssi_dbm: Option<i16>,
    pub mtu: Option<u16>,
    pub sequence: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Rx,
    Tx,
}
```

---

## 3. 各 Transport 实现

### 3.1 SerialTransport

- 依赖 `serialport` crate 枚举端口、打开、配置、读写。
- RX/TX 各用一个 `tokio::task`；Windows 下 `serialport` 是 blocking 的，可结合 `spawn_blocking` 与 channel。
- 扫描端口调用 `serialport::available_ports()`，结果不缓存磁盘。
- 打开失败原因通常包括：端口不存在、被占用、权限不足、参数不支持。

```rust
pub struct SerialTransport {
    id: TransportId,
    config: SerialConfig,
    state: ConnectionState,
    port: Option<Box<dyn SerialPort>>,
    tx_sender: mpsc::UnboundedSender<DataPacket>,
    event_sender: mpsc::UnboundedSender<TransportEvent>,
    stats: Arc<Mutex<TransportStats>>,
    rx_handle: Option<JoinHandle<()>>,
    tx_handle: Option<JoinHandle<()>>,
}
```

### 3.2 BleTransport

- 双模式：
  - **Native BLE**：基于 `bluest` 使用主机自带蓝牙适配器，负责扫描、连接、GATT 服务发现、notify 订阅。
  - **AT-BLE**：基于串口 + AT 命令，把串口作为控制面，数据面仍是字节；RX 由 `SerialTransport` 提供。
- 扫描返回增量 `Stream<DeviceInfo>`，UI 可实时刷新 RSSI 列表，用户可随时取消。
- 写特征值走 `send()`，优先写入第一个可写特征，多可写特征时通过配置指定 UUID。
- MTU/PHY/连接参数若平台不支持，返回 `TransportError::Unsupported`。

### 3.3 TcpTransport

- 基于 `tokio::net::TcpStream::connect`，带 `connect_timeout`。
- RX/TX 用 `tokio::io::split`，模型与串口一致。
- keepalive 通过 `socket2` 设置 SO_KEEPALIVE。
- 默认不内置自动重连；重连策略由 L2 DeviceManager 根据事件决策。

### 3.4 CsvReplayTransport

- 虚拟 Transport，把 CSV 文件当作只读字节源。
- `open()` 读取 CSV 头并定位列；`send()` 仅用于控制（如 PAUSE / RESUME / REWIND）。
- 按时间戳或匀速推送 `DataPacket`，使上层 L1 协议无需区分真实设备与回放。
- 支持列映射、播放速度、循环播放、暂停/继续。

---

## 4. RingBuffer

### 4.1 定位

`RingBuffer` 放在 `janus-core` 中，为每个 Transport 实例隔离缓存。它的作用是：

- 解耦 I/O 线程（写）与协议解码线程（读）。
- 提供连续字节视图，减少协议解析时的拷贝。
- 支持多生产者、单消费者，并定义溢出策略。

### 4.2 结构

```rust
pub struct RingBuffer {
    buf: Box<[u8]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    capacity: usize,
    overflow_policy: OverflowPolicy,
}

pub enum OverflowPolicy {
    DropOldest,
    DropNewest,
    Error,
}
```

### 4.3 核心操作

```rust
impl RingBuffer {
    pub fn new(capacity: usize, policy: OverflowPolicy) -> Self;

    /// 写入数据；空间不足时按 overflow_policy 处理。
    pub fn write(&self, data: &[u8]) -> Result<usize, TransportError>;

    /// 返回当前可读的连续字节切片（不移动 tail）。
    pub fn readable_slice(&self) -> (&[u8], &[u8]);

    /// 消费 N 字节。
    pub fn consume(&self, n: usize);
}
```

### 4.4 与 Protocol 的协作

- L2 为每个 Transport 创建一个 `Arc<RingBuffer>`。
- RX 任务把 `DataPacket.payload` 写入 RingBuffer。
- 协议解析器在独立任务中读取 `readable_slice`，尝试解析帧后 `consume(n)`。
- 文本行等无需字节流重组的协议，可直接订阅 `DataPacket` 而不用 RingBuffer。

---

## 5. 设备扫描

### 5.1 Scanner trait

```rust
#[async_trait]
pub trait Scanner: Send + Sync {
    fn kind(&self) -> TransportKind;

    /// 开始扫描，返回可取消的 Stream。
    async fn start(&self) -> Result<ScanStream, TransportError>;

    /// 取消当前扫描。
    fn stop(&self) -> Result<(), TransportError>;

    /// 最近一次快照，用于 UI 初始渲染。
    fn last_snapshot(&self) -> Vec<DeviceInfo>;
}

pub struct DeviceInfo {
    pub id: String,
    pub name: Option<String>,
    pub kind: TransportKind,
    pub rssi: Option<i16>,
    pub metadata: HashMap<String, String>,
}
```

### 5.2 ScannerRegistry

```rust
pub struct ScannerRegistry {
    scanners: HashMap<TransportKind, Arc<dyn Scanner>>,
}

impl ScannerRegistry {
    pub fn register(&mut self, scanner: Arc<dyn Scanner>);
    pub async fn scan(&self, kind: TransportKind) -> Option<ScanStream>;
    pub fn supported_kinds(&self) -> Vec<TransportKind>;
}
```

- 串口扫描通常一次完成，UI 每秒刷新即可。
- BLE 扫描长时间运行，取消通过 oneshot 触发 `tokio::select` 退出。
- 扫描不持有 Transport 实例，也不建立连接。

---

## 6. 连接生命周期与错误处理

### 6.1 状态机

```text
        ┌─────────┐
        │ Closed  │
        └────┬────┘
             │ open()
             ▼
        ┌─────────┐
        │ Opening │
        └────┬────┘
       success│
             ▼
        ┌─────────┐      error / disconnect
        │  Open   │──────────────────────────┐
        └────┬────┘                          │
             │ close()                        │
             ▼                                │
        ┌─────────┐                           │
        │ Closing │                           │
        └────┬────┘                           │
             │                                │
             ▼                                │
        ┌─────────┐◄──────────────────────────┘
        │ Closed  │
        └─────────┘
```

### 6.2 事件类型

```rust
pub enum TransportEvent {
    StateChanged { id: TransportId, state: ConnectionState },
    Connected { id: TransportId },
    Disconnected { id: TransportId },
    Error { id: TransportId, error: TransportError },
    BleServicesDiscovered { id: TransportId, services: Vec<Uuid> },
    ReplayFinished { id: TransportId },
}
```

### 6.3 错误处理原则

- `open()` 失败时状态回到 Closed，错误透传给 L2。
- RX/TX 任务出错时发送 `TransportEvent::Error` 并退出，触发断开流程。
- 所有错误类型实现 `Clone + Debug + Display`，便于 UI 展示和日志记录。
- BLE 平台差异返回 `Unsupported`；CSV 列错误返回 `InvalidConfig`。

---

## 7. 与 L2 DeviceManager 的关系

```text
┌─────────────────┐     ┌──────────────────┐     ┌────────────────┐
│   L0 Transport  │────▶│  DataPacket      │────▶│ L1 Protocol    │
│                 │     │  TransportEvent  │────▶│ L2 DeviceManager│
└─────────────────┘     └──────────────────┘     └────────────────┘
         ▲                                              │
         └──────────── TransportSender / send() ◀────────┘
```

- DeviceManager 负责创建 Transport 实例、管理连接策略、聚合事件。
- DeviceManager 订阅每个 Transport 的 `subscribe_events()`，并据此更新 `DeviceView.state`。
- 协议层解析后的 AppEvent 再由 DeviceManager 发布到全局 EventBus，供 gpui-kit 界面订阅。
- L0 不感知 UI；所有与 gpui-kit 的交互都通过 L2 完成。

---

## 8. 边界说明

| L0 不做 | 由谁负责 |
|---|---|
| 协议解析 | L1 Protocol |
| 数据持久化/录制 | L2 DataLogger |
| 直接更新 GPUI Entity | L2 / L3 |
| 命令模板解释 | L2 CommandService |
| 自动重连策略 | L2 DeviceManager |
| 全局共享缓冲区 | 每个实例独立 RingBuffer |

---

## 9. 关联文档

- [02-architecture.md](02-architecture.md)：crate 分层与整体架构。
- [05-services.md](05-services.md)：L2 服务层，DeviceManager 与 EventBus 的详细设计。
- [11-migration.md](../upgrade/11-migration.md)：从 Tauri+React 到 GPUI+Rust 的迁移策略。
