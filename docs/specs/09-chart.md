# 09 - Janus GPUI 重构：绘图方案

> 本文档定义 Janus GPUI 原生应用的图表实现策略：先用 gpui-kit `LineChart` 落地实时/历史曲线，L2 `PlotPipeline` 负责降采样与数据对齐；当性能不够时，再按 `docs/design-system/25-gpui-kit-chart-vs-argus.md` 切换到 Argus 自研核心。
> 前置阅读：[05-services.md](../architecture/05-services.md)、[06-ui-framework.md](../architecture/06-ui-framework.md)、`docs/design-system/19-combridge-plot.md`、`docs/design-system/25-gpui-kit-chart-vs-argus.md`。

---

## 1. 图表需求清单

Janus 绘图页需要同时支持实时数据可视化与历史数据回看：

| 需求 | 说明 | 优先级 |
|---|---|---|
| **实时波形** | 从串口/BLE 解析出的数值通道滚动显示 | 必需 |
| **历史曲线** | 加载 CSV 文件后按时间轴回放或静态回看 | 必需 |
| **多通道叠加** | 单图最多 4 条 series，多 pane 垂直堆叠 | 必需 |
| **固定 Y 轴** | 支持用户锁定 Y 范围，避免自动缩放干扰读数 | 必需 |
| **自动缩放** | 首次加载或重置时自动适配数据范围 | 必需 |
| **缩放/平移** | 鼠标滚轮缩放 X 轴，拖拽平移时间窗口 | 必需 |
| **Tooltip** | 悬停显示该时间点的各通道精确值 | 必需 |
| **导出** | 导出当前窗口为 PNG/CSV 切片 | 必需 |
| **高吞吐适配** | >1 kHz 原始点需降采样后显示，不丢帧 | 高 |
| **多图平铺** | 一屏 4-6 个小图同时刷新 | 中 |

---

## 2. 推荐先用 gpui-kit LineChart

### 2.1 选型理由

- **声明式 API**：适合快速落地 Janus 的实时/历史两种模式。
- **主题集成**：自动消费 `cx.theme().chart_1..chart_5`，与 Janus 主题系统一致。
- **无额外许可证风险**：gpui-kit 为 Apache-2.0，避免过早引入 Argus 的 AGPL 约束。
- **组件丰富**：支持 `LineChart` / `AreaChart` / `BarChart` / `RadarChart` 等，未来扩展产测图表成本低。

### 2.2 典型 API 用法

```rust
use gpui_kit::component::chart::LineChart;
use gpui_kit::component::chart::LineSeries;

LineChart::new()
    .series(vec![
        LineSeries::new("PPG", points_a)
            .stroke(cx.theme().chart_1)
            .width(px(2.)),
        LineSeries::new("ACC_X", points_b)
            .stroke(cx.theme().chart_2)
            .width(px(1.5))
            .dashed(),
    ])
    .x_axis(true)
    .y_axis(true)
    .grid(true)
    .y_domain(0., 100.)      // 固定 Y 轴
    .interactive(true)       // 悬停十字线 + tooltip
    .tooltip(|x, values| format!("t={x:.3}\n{values:?}"))
```

> 注：gpui-kit 各版本 API 略有差异，实际字段名以项目依赖的 gpui-kit 文档为准。核心语义是：传入 `Vec<(f64, f64)>` 点集 + series 配置 + 坐标轴/交互开关。

### 2.3 性能边界

根据 `docs/design-system/25-gpui-kit-chart-vs-argus.md`：

- gpui-kit `LineChart` 适合 **千级到万级点** 的展示。
- 对 **几十万点以上** 或 **高频新增** 场景，需要在外部做降采样/窗口裁剪，否则每帧重绘会掉帧。
- 它**没有** Argus 的后台 tiny-skia 栅格化、纹理缓存、帧间平移优化、多线程绘制。

因此 Janus 的 L2 `PlotPipeline` 必须先把数据控制到 `LineChart` 能流畅渲染的量级。

---

## 3. L2 PlotPipeline 数据处理

### 3.1 总体数据流

```
L1 ProtocolFrame { timestamp, channel, value }
         │
         ▼
┌─────────────────┐
│ PlotPipeline    │  ring buffer 保留完整原始点
│ (L2 应用服务层)  │
└────────┬────────┘
         │
         ▼
┌─────────────────────┐
│ DownsamplePipeline  │  LTTB / Average / MaxMin
│ (按视图目标像素降采样)│
└────────┬────────────┘
         │
         ▼
   PlotView { x_range, series[], stats }
         │
         ▼
L3 UI 渲染 gpui-kit LineChart
```

### 3.2 核心结构

```rust
pub struct PlotPipeline {
    /// 每个 (device, channel) 的原始点 ring buffer
    buffers: HashMap<(DeviceId, String), RingBuffer<PlotPoint>>,
    /// 当前活跃订阅：哪些 UI 视图关心哪些 channel
    subscriptions: HashMap<PlotViewId, Vec<(DeviceId, String)>>,
    /// 降采样输出，按 view 缓存
    views: HashMap<PlotViewId, PlotView>,
}

pub struct PlotPoint {
    pub timestamp: f64,      // 秒级 Unix 时间或相对时间
    pub value: Option<f64>,  // None 表示缺数据
}

pub struct PlotView {
    pub view_id: PlotViewId,
    pub pane_id: PaneId,
    pub x_range: (f64, f64),
    pub series: Vec<PlotSeries>,
    pub stats: PaneStats,
}

pub struct PlotSeries {
    pub id: SeriesId,
    pub label: String,
    pub color: Hsla,
    pub points: Arc<Vec<(f64, Option<f64>)>>,
}
```

### 3.3 降采样策略

```rust
pub enum DownsampleStrategy {
    Lttb,    // Largest Triangle Three Buckets，保留曲线形状
    Average, // 均值桶，适合噪声信号
    MaxMin,  // 峰值包络，适合快速变化信号
}

pub struct DownsamplePipeline {
    target_width_px: u32,           // 当前 pane 宽度
    strategy: DownsampleStrategy,
    max_points: usize,              // 单 series 渲染上限（默认 20k）
}
```

- 实时流：按当前 pane 像素宽度做 LTTB 或均值桶，输出点数控制在 `target_width_px * 2` 以内。
- CSV 历史：按当前显示窗口聚合，窗口放大时逐步加载更多细节。
- 缺数据点 `None` 在 `LineChart` 中表现为断点，不连到前后值。

### 3.4 时序对齐

多通道数据到达时间可能不完全一致，L2 需要保证：

1. **统一时间基准**：所有 `timestamp` 转换为同一单调时钟（相对启动秒数或 Unix 秒）。
2. **窗口裁剪**：`x_range` 内各 series 按各自时间点独立渲染，不要求点对齐。
3. **X 轴生成**：CSV 无时间列时，L2 按行号生成 `0,1,2...` 作为 X。
4. **回放同步**：CSV 回放模式下，`CsvReplayService` 按时间戳列控制推送速度，协议层输出与真实设备一致的 `ProtocolFrame`。

---

## 4. 固定 Y 轴、自动缩放、多 Series 与 Tooltip

### 4.1 固定 Y 轴与自动缩放

| 模式 | 行为 | gpui-kit 用法 |
|---|---|---|
| **固定 Y 轴** | 用户手动设置 `y_min`/`y_max` | `.y_domain(y_min, y_max)` |
| **自动缩放** | L2 根据当前窗口内数据计算 min/max | 先计算再 `.y_domain(min, max)` |
| **跟随最新值** | live 模式下窗口随最新点滚动 | 更新 `x_range` 后重绘 |
| **手动缩放后停止跟随** | 用户操作后关闭 `following`，避免窗口乱跳 | L3 状态控制 |

```rust
impl PlotPage {
    fn apply_y_axis(&self, chart: &mut LineChart, pane: &ChartPane) {
        if pane.y_auto {
            let (min, max) = pane.current_stats.min_max_or_default();
            chart.y_domain(min, max);
        } else {
            chart.y_domain(pane.y_min.unwrap_or(0.), pane.y_max.unwrap_or(100.));
        }
    }
}
```

### 4.2 多 Series

- 每个 `ChartPane` 最多 4 条 `Series`，超过时 UI 提示并阻止添加。
- 颜色默认从 `cx.theme().chart_1..chart_5` 循环分配。
- 支持独立配置：线宽、虚线、填充透明度、可见性。

```rust
let series: Vec<LineSeries> = pane.series
    .iter()
    .filter(|s| s.visible)
    .map(|s| {
        LineSeries::new(&s.label, s.points.clone())
            .stroke(s.color)
            .width(px(s.line_width))
            .dashed(s.dashed)
            .fill(s.fill.unwrap_or(0.0))
    })
    .collect();
```

### 4.3 Tooltip

gpui-kit `LineChart` 开启 `interactive(true)` 后通常提供默认 tooltip。Janus 需要自定义为：

```
t = 12.345 s
PPG    1234.0
ACC_X  0.012
ACC_Y  -0.009
```

若默认 tooltip 不够灵活，可在 `LineChart` 外层监听鼠标位置，用 `Popover` 或自绘 `div` 实现。

---

## 5. 当 gpui-kit Chart 性能不够时：切换到 Argus 自研核心

### 5.1 切换判定条件

当满足以下任一条件时，考虑从 gpui-kit `LineChart` 切换到 Argus 自研核心：

| 场景 | 判定标准 |
|---|---|
| 高吞吐实时 | 单图原始点 > 5k 且已降采样仍掉帧 |
| 历史大数据 | CSV 加载 10 万点以上缩放/平移卡顿 |
| 长时间录制 | 连续录制数小时，窗口滚动不流畅 |
| 多图平铺 | 4-6 个小图同时刷新掉帧 |
| 专业示波器感 | 需要 hatch 缺口标记、纹理平移、navigator |

### 5.2 切换策略

参考 `docs/design-system/25-gpui-kit-chart-vs-argus.md` §5 的三种策略，Janus 采用 **先用 B，必要时切 C**：

- **策略 B（推荐）**：gpui-kit `LineChart` + L2 降采样。满足 80% 场景，开发快、无许可证风险。
- **策略 C（性能优先）**：保留 Argus 自研图表核心。仅在高性能需求明确时引入，注意 AGPL 许可证影响。

### 5.3 Argus 接入方式

1. **隔离 Argus 代码**：新建 `janus-argus-adapter` crate，把 Argus `charts/` 核心封装为 GPUI `Entity`。
2. **UI 层只做宿主**：工具栏、通道列表、状态栏仍用 gpui-kit 组件；绘图区用 Argus `TimePlot` 替换 `LineChart`。
3. **主题桥接**：把 gpui-kit `ThemeConfig` 的颜色映射到 Argus 的 `Look` 与 `Line` 配置。
4. **数据接口不变**：L2 仍输出 `PlotView`，adapter 负责把 `PlotView` 转成 Argus 需要的点集。
5. **许可证处理**：若引入 Argus 代码，新仓库整体许可证需兼容 AGPL；需在 README 与 LICENSE 中明确。

```rust
// 伪代码：Argus 绘图区封装
pub struct ArgusPlotHost {
    chart_host: ArgusChartHost,
}

impl ArgusPlotHost {
    pub fn update(&mut self, view: PlotView, cx: &mut Context<Self>) {
        for s in &view.series {
            self.chart_host.update_series(&s.id.0, s.points.clone(), cx);
        }
        self.chart_host.set_x_range(view.x_range.0, view.x_range.1, cx);
    }
}
```

---

## 6. 实时/历史两种模式的实现思路

### 6.1 实时模式

```
[串口/BLE] → ProtocolFrame → PlotPipeline → DownsamplePipeline → PlotView → LineChart
```

- **窗口跟随最新点**：默认 `time_window_secs = 10`，`x_range` 始终为 `[now - window, now]`。
- **用户缩放/平移后**：`following = false`，窗口不再自动滚动，直到用户点击“跟随”。
- **增量更新**：live 模式只追加/滑动窗口，L2 尽量增量输出，不重建整个 series。
- **统计值**：只在当前显示窗口内计算 Max/Min/Avg/Diff。

```rust
pub enum PlotMode {
    Live { window_secs: f64, following: bool },
    History { x_range: (f64, f64) },
}
```

### 6.2 历史模式

```
[CSV 文件] → CsvTransport → ProtocolFrame → PlotPipeline → DownsamplePipeline → PlotView → LineChart
```

- **CSV 作为虚拟 Transport**：`CsvReplayService` 把 CSV 行转成 `DataPacket`，协议层无需区分来源。
- **回放控制**：支持 Play/Pause/Stop、倍速播放、拖动进度条。
- **静态回看**：用户可暂停回放，用滚轮缩放/拖拽平移查看任意时段。
- **全量视图**：双击或点击“重置”恢复 `[t_min, t_max]`。

### 6.3 两种模式共享 UI

```rust
impl PlotPage {
    fn render_chart(&self, pane: &ChartPane, cx: &mut Context<Self>) -> impl IntoElement {
        let chart = LineChart::new()
            .series(self.build_series(pane))
            .x_domain(pane.x_range.0, pane.x_range.1)
            .interactive(true);

        match self.mode {
            PlotMode::Live { .. } => chart.appear(false), // live 不播入场动画
            PlotMode::History { .. } => chart.appear(true),
        }
    }
}
```

---

## 7. 导出功能

| 导出类型 | 实现方式 | 责任层 |
|---|---|---|
| **PNG 截图** | gpui-kit `LineChart` 提供 `capture` 则直接用；否则用 GPUI `window.paint` 自绘到纹理再保存 | L3 |
| **CSV 切片** | L2 从 ring buffer 读取当前 `x_range` 内的原始点，写入 CSV，可选附带统计行 | L2 |
| **数据复制** | L2 提供 `copy_visible_data(view_id)`，UI 写入剪贴板 | L2 + L3 |

---

## 8. 性能优化 checklist

- [ ] L2 降采样在后台任务执行，结果通过 channel 推给 UI。
- [ ] live 模式增量更新，避免每帧重建 `Vec`。
- [ ] UI 不可见或窗口最小化时，L2 降低推送频率。
- [ ] 单 series 渲染点数上限 20k，超出强制降采样。
- [ ] 多 pane 共享 `shared_x` 时只计算一次时间范围。
- [ ] CSV 大文件按块异步读取，每解析一块推送一次。
- [ ] 历史缩放时优先复用已降采样数据，避免重复计算。

---

## 9. 实现顺序建议

1. **MVP 阶段**：用 gpui-kit `LineChart` + L2 简单滚动窗口，实现单通道实时波形。
2. **多通道阶段**：支持最多 4 条 series、固定 Y 轴、自动缩放、tooltip。
3. **CSV 回放阶段**：接入 `CsvReplayService`，实现历史模式与播放控制。
4. **降采样阶段**：实现 LTTB/Average/MaxMin，控制单图点数。
5. **多 pane 阶段**：支持垂直堆叠多图、共享 X 轴、独立 Y 轴。
6. **导出阶段**：PNG 截图、CSV 切片。
7. **性能测试阶段**：用高吞吐模拟器压测，观察掉帧点。
8. **Argus 接入阶段**（必要时）：按 `docs/design-system/25-gpui-kit-chart-vs-argus.md` 引入 Argus 核心。

---

## 10. 关联文档

- [02-architecture.md](../architecture/02-architecture.md) L0/L1/L2/L3 架构与数据流
- [05-services.md](../architecture/05-services.md) L2 应用服务层：`PlotPipeline`、`CsvReplayService`、`AppService`
- [06-ui-framework.md](../architecture/06-ui-framework.md) UI 框架、主题与页面路由
- [07-icons-assets.md](07-icons-assets.md) 图标与资源
- [08-i18n.md](08-i18n.md) 多语言与界面文案
- `docs/design-system/19-combridge-plot.md` Janus 绘图模块详细设计
- `docs/design-system/25-gpui-kit-chart-vs-argus.md` gpui-kit Chart 与 Argus 自研图表对比
