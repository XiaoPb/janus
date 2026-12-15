# 10 - Janus GPUI 重构：工具箱

> 说明：Janus 从 Tauri + React 重构为 GPUI + Rust 原生应用后，小工具箱以 `janus-tools` crate 为载体，以插件化方式承载 OTA 升级、产测、回环测速、数据缓冲、脚本批处理等能力。
> 前置阅读：[02-architecture.md](../architecture/02-architecture.md)、[05-services.md](../architecture/05-services.md)。

---

## 1. `janus-tools` crate 职责

`janus-tools` 是 L2 应用服务层（AppService）的扩展 crate，负责把 Janus 原有的「小工具箱」能力从 Tauri 前端 + Rust 命令（command）模式，改为**纯 Rust 原生插件化**实现：

- 定义统一的 `ToolPlugin` trait；
- 提供 `ToolRegistry` 注册与发现机制；
- 实现所有内置工具插件（OTA、Factory、Loopback、Buffer、Batch）；
- 通过 `mpsc` 通道向 L3 UI 广播进度与结果；
- 所有工具只与 L2 服务交互，**不直接操作 transport**。

---

## 2. `ToolPlugin` trait

```rust
#[async_trait]
pub trait ToolPlugin: Send + Sync {
    /// 唯一标识，如 "ota"、"factory"、"loopback"、"buffer"、"batch"
    fn id(&self) -> ToolId;

    /// 显示名称
    fn name(&self) -> String;

    /// 图标标识（arke-ui / gpui-kit icon name）
    fn icon(&self) -> IconName;

    /// 分类，用于小工具箱分组
    fn category(&self) -> ToolCategory;

    /// 工具参数 JSON Schema（UI 动态生成表单）
    fn params_schema(&self) -> serde_json::Value;

    /// 校验参数
    fn validate(&self, params: &Value) -> Result<(), ToolError>;

    /// 加载/初始化插件：读配置、注册命令模板、预热资源
    async fn load(&self, ctx: &ToolContext) -> Result<(), ToolError>;

    /// 运行工具，返回 TaskHandle
    async fn run(
        &self,
        ctx: ToolContext,
        params: Value,
        progress: mpsc::Sender<ToolProgress>,
    ) -> Result<ToolResult, ToolError>;

    /// 停止/取消运行
    async fn stop(&self, handle: TaskHandle) -> Result<(), ToolError>;

    /// 返回插件级设置面板需要的 schema 与当前值
    fn settings(&self) -> Option<ToolSettings>;
}

pub struct ToolContext {
    pub app: Weak<AppService>,
    pub device_manager: Arc<DeviceManager>,
    pub settings: Arc<SettingsStore>,
    pub event_bus: Arc<EventBus>,
}

pub struct ToolProgress {
    pub handle: TaskHandle,
    pub percent: Option<u8>, // 0-100，None 表示无百分比进度
    pub message: String,
    pub detail: Option<Value>, // 结构化日志 / 中间数据
}

pub struct ToolResult {
    pub success: bool,
    pub message: String,
    pub artifacts: Vec<PathBuf>, // 产测 CSV / 数据缓冲文件 / PNG 截图等
    pub data: Option<Value>,     // 可绘图数据、统计结果等
}

pub struct ToolSettings {
    pub schema: serde_json::Value,
    pub current: serde_json::Value,
}

pub enum ToolCategory {
    Device,     // OTA、产测
    Network,    // 回环测速
    Data,       // 数据缓冲
    Automation, // 脚本批处理
}
```

---

## 3. 内置工具插件

### 3.1 OTA 升级

> 本节是早期构想（包括格式、插件接口和验证方式），实际接入与生产边界以 [OTA 接入与页面布局计划](32-ota-integration-plan.md) 为准。

- **职责**：把旧 Tauri 前端中的 OTA 流程下沉到 L2，支持 Nordic SMP、Goodix 等协议。
- **入口**：`OtaTool`。
- **关键参数**：
  - `firmware_path`：固件文件（`.zip` / `.bin` / `.hex`）。
  - `device_id`：目标设备。
  - `protocol`：`Auto` / `NordicSmp` / `Goodix`。
  - `verify_after`：升级后校验。
- **运行流程**：
  1. 预检：文件校验、设备在线、电量/MTU 检查。
  2. 分片发送固件，通过 `progress` 上报百分比。
  3. 校验并重启设备。
  4. 返回成功/失败与耗时。
- **依赖服务**：通过 `DeviceManager` 发起 OTA；通过 `EventBus` 发布 `ota_completed` 事件。

### 3.2 产测（Factory）

- **职责**：封装原有 `.ini` plan 产测流程。
- **入口**：`FactoryTestTool`。
- **关键参数**：
  - `plan_path`：`.ini` 测试计划。
  - `device_id`：目标设备。
  - `output_dir`：CSV 输出目录。
- **运行流程**：
  1. 解析 plan，得到测量项列表。
  2. 逐条通过 `DeviceManager` 发送命令并读取结果。
  3. 对比阈值或断言值，判定每项 pass/fail。
  4. 输出 `.csv` 结果文件。
- **产物**：`artifacts` 中包含 CSV 路径；`data` 中包含结构化结果，可进入绘图页做趋势分析。

### 3.3 回环测速（Loopback）

- **职责**：向对端发送固定长度包并等待回环，统计吞吐量、丢包率、延迟。
- **入口**：`LoopbackTesterTool`。
- **关键参数**：
  - `device_id`：目标设备。
  - `packet_size`：包长（默认 128）。
  - `packet_count`：包数（默认 1000，`0` 表示持续）。
  - `interval_ms`：发包间隔（默认 1 ms）。
  - `echo_command`：触发设备回环的命令模板名。
- **运行流程**：
  1. 通过 `DeviceManager` 发送 `echo_command`。
  2. 每个包带自增序列号与时间戳。
  3. 收到回包后匹配序列号，计算 RTT/2 作为单向延迟近似。
  4. 统计吞吐、丢包、延迟 min/max/avg。
- **产物**：`data` 中含 `latency_samples`，可交给 `PlotPipeline` 绘制延迟曲线。

### 3.4 数据缓冲（Buffer）

- **职责**：录制某设备的原始收发数据到带时间戳的文件，之后可作为虚拟 Transport 回放。
- **入口**：`BufferTool`（旧称 DataLogger）。
- **关键参数**：
  - `device_id`：真实/CSV 回放设备。
  - `output_dir`：输出目录。
  - `file_prefix`：文件名前缀。
  - `max_size_mb`：单文件上限，超过后滚动。
  - `max_duration_secs`：录制时长上限（`0` 表示不限制）。
- **文件格式**：
  ```
  # Janus DataLog
  # Device: GH3036 @ COM3
  # Start: 2026-12-12T16:14:58.123+08:00
  # Format: timestamp_ms,direction,hex
  1702364098123,TX,01020304
  1702364098124,RX,05060708
  ```
- **回放**：录制文件可被 `DataLogTransport` 读取，作为虚拟 Transport attach 到 `DeviceManager`，协议层无需改动即可解析。

### 3.5 脚本批处理（Batch）

- **职责**：按顺序执行一组命令模板，支持延迟、断言、循环，用于自动化测试或批量配置。
- **入口**：`BatchTool`（旧称 ScriptBatch）。
- **脚本格式示例**（YAML）：
  ```yaml
  name: GH3036_Init_Check
  steps:
    - delay: 500
    - send: start_sampling
      args: { rate: 1000 }
    - wait: 2000
    - assert_rx: "SAMPLE_OK"
    - loop:
        count: 10
        steps:
          - send: read_ppg
          - assert_rx_contains: "ppg"
    - send: stop_sampling
  ```
- **运行流程**：
  1. 解析 YAML 脚本。
  2. 通过 `DeviceManager` 逐条发送命令或订阅接收。
  3. 断言失败可配置「继续」或「停止」。
  4. 输出执行日志文件。

---

## 4. `ToolRegistry` 注册与 UI 动态生成

### 4.1 注册

```rust
pub struct ToolRegistry {
    tools: HashMap<ToolId, Arc<dyn ToolPlugin>>,
    tasks: HashMap<TaskHandle, RunningTask>,
}

pub struct RunningTask {
    pub tool_id: ToolId,
    pub start_time: Instant,
    pub cancel_token: CancellationToken,
    pub progress_tx: mpsc::Sender<ToolProgress>,
}

impl ToolRegistry {
    pub fn register(&mut self, tool: Arc<dyn ToolPlugin>) {
        self.tools.insert(tool.id(), tool);
    }

    pub fn list(&self) -> Vec<ToolDescriptor> { ... }

    pub async fn run(
        &mut self,
        tool_id: ToolId,
        params: Value,
        ctx: ToolContext,
    ) -> Result<(TaskHandle, mpsc::Receiver<ToolProgress>), ToolError> { ... }

    pub fn cancel(&mut self, handle: &TaskHandle) -> Result<(), ToolError> { ... }
}
```

### 4.2 内置插件注册

```rust
impl AppService {
    pub async fn register_builtin_tools(&self) {
        let registry = &mut self.tool_registry.write().await;
        registry.register(Arc::new(OtaTool::default()));
        registry.register(Arc::new(FactoryTestTool::default()));
        registry.register(Arc::new(LoopbackTesterTool::default()));
        registry.register(Arc::new(BufferTool::default()));
        registry.register(Arc::new(BatchTool::default()));
    }
}
```

### 4.3 UI 动态生成

L3 小工具箱页：

1. 启动时调用 `ToolRegistry::list()` 读取所有工具描述。
2. 按 `category` 分组显示卡片网格。
3. 点击卡片进入工具详情区。
4. 表单根据 `params_schema` 动态生成（文件选择、设备下拉、输入框、开关等）。
5. 点击「运行」后，UI 只订阅 `mpsc::Receiver<ToolProgress>` 更新进度条、日志与最终结果。

页面布局示意：

```
┌─────────────────────────────────────────────────────────────────┐
│  小工具箱                                                        │
├─────────────────────────────┬───────────────────────────────────┤
│  [设备] [网络] [数据] [自动化]  │  选中工具详情                      │
│                             │                                   │
│  ┌─────┐ ┌─────┐ ┌─────┐   │  OTA 升级                          │
│  │ OTA │ │产测 │ │测速 │   │  ─────────────────────────────    │
│  └─────┘ └─────┘ └─────┘   │  选择固件   [....zip]             │
│  ┌─────┐ ┌─────┐           │  选择设备   [GH3036 @ COM3 ▼]     │
│  │缓冲 │ │脚本 │           │  [开始升级]  ────────  45%         │
│  └─────┘ └─────┘           │                                   │
│                             │  日志：                            │
│                             │  > 连接设备... OK                  │
│                             │  > 发送 image...                   │
├─────────────────────────────┴───────────────────────────────────┤
│  任务队列                                                        │
│  [OTA] GH3036 @ COM3  45%  [取消]                                │
└─────────────────────────────────────────────────────────────────┘
```

---

## 5. 工具与 L2 服务的交互

### 5.1 与 `AppService`

- `AppService` 在启动时调用 `register_builtin_tools` 注册所有内置插件。
- `AppService` 暴露 `run_tool(tool_id, params)` 与 `cancel_tool(handle)` 给 L3 UI。
- `ToolPlugin::load` 与 `ToolPlugin::run` 通过 `ToolContext.app: Weak<AppService>` 获取全局服务，避免循环强引用。

### 5.2 与 `DeviceManager`

- 所有工具**禁止直接操作 transport**。
- 发送命令、OTA、订阅数据、attach/detach 设备均通过 `DeviceManager`。
- 示例：
  ```rust
  let device = ctx.device_manager.device(params.device_id).await?;
  let response = device.send_command("read_ppg", json!({})).await?;
  ```

### 5.3 与 `EventBus`

- 工具通过 `EventBus` 发布领域事件，例如 `ota_completed`、`factory_test_finished`、`loopback_result_ready`。
- 其他页面（如日志页、绘图页）可订阅这些事件做联动。
- 事件定义统一放在 `janus-core` 或 `janus-services` 的 `events` 模块。

### 5.4 与 `SettingsStore`

- `ToolPlugin::settings` 返回插件级设置 schema，用于「设置 → 工具」面板动态生成。
- 工具运行时可读取 `ToolContext.settings` 中的全局或插件专属配置。

---

## 6. 任务生命周期

```rust
// L3 UI
fn on_run_clicked(page: &mut ToolboxPage, tool_id: ToolId, params: Value, cx: &mut Context<Self>) {
    let service = self.app_service.clone();
    cx.spawn(async move {
        let (handle, mut progress_rx) = service.run_tool(tool_id, params).await?;
        while let Some(p) = progress_rx.recv().await {
            cx.update(|this| this.on_progress(p)).ok();
        }
        Ok::<(), Error>(())
    }).detach();
}

// L2 AppService
pub async fn run_tool(&self, tool_id: ToolId, params: Value) -> Result<(TaskHandle, Receiver<ToolProgress>), Error> {
    let ctx = ToolContext {
        app: Arc::downgrade(self),
        device_manager: self.device_manager.clone(),
        settings: self.settings.clone(),
        event_bus: self.event_bus.clone(),
    };
    self.tool_registry.run(tool_id, params, ctx).await
}
```

---

## 7. 边界与约束

1. **工具运行在 L2 后台任务**：所有 `ToolPlugin::run` 在 `tokio::spawn` 中执行，不阻塞 UI。
2. **UI 只订阅进度/结果**：L3 通过 `mpsc::Receiver<ToolProgress>` 更新界面。
3. **工具不能直接操作 transport**：所有发送/订阅/OTA 操作必须经过 `DeviceManager`。
4. **任务可取消**：每个运行任务持有 `CancellationToken`，用户点击取消时触发。
5. **参数由 schema 驱动**：UI 表单根据 `params_schema` 动态生成，新增工具无需改前端代码。
6. **结果数据可绘图**：回环测速、产测等工具的 `ToolResult.data` 可交给 `PlotPipeline`。
7. **错误隔离**：单个工具崩溃不影响 `AppService` 与其他工具。

---

## 8. 关联文档

- [02-architecture.md](../architecture/02-architecture.md) L0/L1/L2/L3 架构、数据流与边界
- [05-services.md](../architecture/05-services.md) AppService、DeviceManager、EventBus、SettingsStore 详细设计
- [11-migration.md](../upgrade/11-migration.md) 旧代码迁移策略：工具箱代码如何搬迁与重写
