# 06 - Janus GPUI 重构：UI 框架与主题

> 本文档定义 Janus GPUI 原生应用 L3 UI 层的整体框架：窗口结构、布局组合、Arke 风格主题映射、组件选型，以及页面路由/Tab 切换机制。
> 与 `docs/design-system/24-gpui-kit-arke-style-mapping.md` 互补：那边侧重视觉风格映射，这边侧重组架落地。

---

## 1. L3 职责边界

L3 是 Janus 的 UI 层，负责把 L2 `AppService` 输出的业务状态渲染为 GPUI 视图。其职责严格限定在：

| 职责 | 说明 | 不负责的边界 |
|---|---|---|
| 窗口管理 | 主窗口创建、标题栏、尺寸/位置持久化、多窗口（如设置弹窗） | 不直接操作串口/BLE/文件 |
| 页面/路由 | 按导航/Tab 切换页面，维护当前活动页面 | 不直接解析协议或管理 Transport |
| 布局 | 主窗口骨架、分栏、响应式尺寸、面板拖拽 | 不做数据降采样/聚合（L2 负责） |
| 主题 | 加载 `ThemeConfig`、切换浅色/深色、强调色生成 | 不读取用户壁纸（只读取用户设置的颜色/色相） |
| 组件组合 | 用 gpui-kit 组件拼装页面，保持 Arke 风格 | 不混用 arke-ui/Argus 代码（避免 AGPL） |

> 所有业务数据必须来自 L2 的 `AppService`/`ViewModel`。L3 只订阅、不生产。

---

## 2. 主窗口结构

Janus 主窗口采用 Arke 式五段布局：

```
┌─────────────────────────────────────────────────────────────┐
│ TitleBar（标题/搜索/设置/窗口按钮）                           │
├──────────┬──────────────────────────────────────────────────┤
│          │ TabBar（活动页面标签，可关闭/拖拽）                 │
│ Sidebar  ├──────────────────────────────────────────────────┤
│ 导航     │                                                  │
│          │ Workspace（当前页面内容）                          │
│          │                                                  │
├──────────┴──────────────────────────────────────────────────┤
│ StatusBar（连接状态/传输速率/版本/语言/主题切换）               │
└─────────────────────────────────────────────────────────────┘
```

### 2.1 各区域说明

| 区域 | gpui-kit 组件/组合 | 职责 |
|---|---|---|
| **TitleBar** | `TitleBar` + 自定义 `div` | 放置应用标题、全局搜索入口、设置按钮、账户/关于菜单、Windows 自绘窗口按钮 |
| **Sidebar** | `Sidebar` + `SidebarGroup` + `SidebarMenu` + `SidebarMenuItem` | 一级导航：连接、终端、绘图、工具箱、设置；支持图标、折叠、嵌套、active 状态 |
| **Resizable** | `h_resizable` + `resizable_panel` | 让侧边栏宽度可拖拽调整，持久化用户偏好 |
| **Workspace** | `div().flex_col()` / `Card` / `Panel` | 当前页面内容容器，内部用 GPUI flex 布局 |
| **TabBar** | `TabBar` + `Tab` | 同一页面内的多设备 Tab（如多个串口连接、多个绘图组）；支持关闭、固定、拖拽排序 |
| **StatusBar** | `StatusBar` | 显示连接状态、TX/RX 速率、当前设备、版本号、语言/主题切换入口 |

### 2.2 推荐的顶层 Rust 组合

```rust
use gpui_kit::component::{
    TitleBar, StatusBar,
    sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem},
    tabs::{TabBar, Tab},
    resizable::{h_resizable, resizable_panel},
};

div()
    .size_full()
    .flex_col()
    // 1. 标题栏
    .child(TitleBar::new().child(title_bar_content(cx)))
    // 2. 主工作区
    .child(
        h_resizable("main-split")
            .child(resizable_panel().size(px(rail_width)).child(sidebar_view(cx)))
            .child(
                div()
                    .flex_col()
                    .size_full()
                    // 3. Tab 条（可选，按页面显示）
                    .child(tab_bar_view(cx))
                    // 4. 页面内容
                    .child(workspace_view(cx))
            )
    )
    // 5. 状态栏
    .child(StatusBar::new().child(status_bar_content(cx)))
```

### 2.3 行为细节

- **TitleBar**：使用 `TitleBar::window_options()` 让窗口支持拖拽；Windows 下如需完全自绘，可在右侧放置 `IconButton` 实现最小化/最大化/关闭。
- **Sidebar 宽度**：展开默认按当前语言、实际字体和最宽菜单项测量，另计图标、边距与标题区避让。手动拖动范围为当前最小宽度到其两倍；折叠为 56 px 图标栏，本次运行中再次展开恢复拖宽值。收起按钮始终靠近侧栏右缘。
- **TabBar**：只在需要多实例的页面出现（如连接页显示多个串口/BLE 连接、绘图页显示多个 ChartGroup）。单例页面（设置、工具箱）不显示 TabBar。
- **StatusBar**：左侧显示连接状态与设备名，中间显示实时 TX/RX 字节数，右侧显示主题/语言/版本。

---

## 3. gpui-kit 组件映射表

### 3.1 旧 React 页面 → 新 GPUI 结构

| 旧 Tauri+React 页面/组件 | gpui-kit 组件/组合 | 说明 |
|---|---|---|
| 顶部标题栏（Electron 式） | `TitleBar` + 自定义子元素 | 标题 + 搜索 + 设置 |
| 左侧导航抽屉 | `Sidebar` + `SidebarMenuItem` | 带图标的一级导航 |
| 主内容区 | `div().flex_col()` / `Card` / `Panel` | 页面级 flex 布局 |
| 设备列表（串口/BLE） | `Tree` / `List` | BLE GATT 服务树用 `Tree` |
| 连接按钮 | `Button::new(...).primary().small()` | |
| 发送输入框 | `Input` + `InputState` | prefix 图标 + suffix 发送按钮 |
| 发送按钮 | `Button` | |
| 周期发送开关 | `Switch` | |
| 协议/编码选择 | `Select` / `Combobox` | |
| 终端/日志文本 | `Scrollable` + 自定义 `TextRun` | 高性能终端用 GPUI 自绘文本 + `TextRun` |
| 数据包表格 | `DataTable` + `TableDelegate` | 产测结果/日志表格 |
| 命令模板列表 | `List` / `Command` | |
| 绘图区 | `LineChart` / 自研 Argus 核心 | 大数据量时接 Argus |
| 设置表单 | `Form` + `Switch`/`Select`/`Input` | |
| 命令面板 | `Command` | 全局快捷键 `Ctrl+K` 唤起 |
| 消息弹窗 | `Dialog` / `AlertDialog` / `Sheet` | |
| 工具栏按钮 | `Button::ghost().icon(...)` / `Toggle` | |
| 状态栏 | `StatusBar` | |

### 3.2 通用旧组件 → gpui-kit 组件

| 旧 React 组件 | gpui-kit 组件 | 备注 |
|---|---|---|
| `<Button variant="primary">` | `Button::new(...).primary()` | |
| `<Input />` | `Input` + `InputState` | 支持 prefix/suffix/验证 |
| `<Select />` | `Select` / `Combobox` | 含搜索用 `Combobox` |
| `<Switch />` | `Switch` | |
| `<Slider />` | `Slider` | |
| `<Dialog />` | `Dialog` / `AlertDialog` | |
| `<Tabs />` | `TabBar` + `Tab` | |
| `<Table />` | `DataTable` + `TableDelegate` | |
| `<Tree />` | `Tree` | |
| `<Tooltip />` | `Tooltip` | |
| `<Popover />` | `Popover` | |
| `<Chart />` | `LineChart` / `AreaChart` | |
| `<Badge />` | `Badge` | |
| `<Avatar />` | `Avatar` | |
| `<Skeleton />` | `Skeleton` | |

---

## 4. 主题加载方式

Janus 主题基于 gpui-kit 的 `ThemeConfig`，配置保存在：

```
assets/themes/
├── janus-light.json
└── janus-dark.json
```

### 4.1 主题文件结构

```json
{
  "name": "Janus-light",
  "mode": "light",
  "colors": {
    "background": "#f8f9fb",
    "foreground": "#18181b",
    "muted": "#f1f3f5",
    "muted_foreground": "#71717a",
    "surface": "#ffffff",
    "surface_foreground": "#18181b",
    "primary": "#2563eb",
    "primary_foreground": "#ffffff",
    "primary_hover": "#1d4ed8",
    "primary_active": "#1e40af",
    "secondary": "#f4f4f5",
    "secondary_foreground": "#18181b",
    "accent": "#2563eb",
    "accent_foreground": "#ffffff",
    "destructive": "#dc2626",
    "destructive_foreground": "#ffffff",
    "border": "#e4e4e7",
    "ring": "#2563eb",
    "input": "#ffffff",
    "input_foreground": "#18181b",
    "sidebar": "#f8f9fb",
    "sidebar_foreground": "#18181b",
    "sidebar_accent": "#e0e7ff",
    "chart_1": "#2563eb",
    "chart_2": "#16a34a",
    "chart_3": "#ea580c",
    "chart_4": "#9333ea",
    "chart_5": "#0891b2"
  },
  "radius": 6,
  "radius_lg": 8,
  "font": {
    "size": 14
  }
}
```

深色版对应调整背景/文字/边框值。

### 4.2 加载流程

```rust
pub fn init_theme(cx: &mut App) {
    let light = load_theme("assets/themes/janus-light.json");
    let dark = load_theme("assets/themes/janus-dark.json");

    ThemeRegistry::global_mut(cx).register(light.clone());
    ThemeRegistry::global_mut(cx).register(dark.clone());

    let mode = SettingsStore::global(cx).theme_mode();
    let config = match mode {
        ThemeMode::Light => light,
        ThemeMode::Dark => dark,
    };
    Theme::update(cx, |theme| theme.apply_config(&config));
}
```

### 4.3 运行时切换

用户切换浅色/深色或强调色时，调用：

```rust
Theme::update(cx, |theme| {
    theme.apply_config(&new_config);
});
```

> 强调色生成：gpui-kit 没有内置 OKLCH 强调色算法。Janus 在 L2 提供一个独立的 `accent_generator`（只复刻 OKLCH 公开数学公式，不引用 Arke 代码），输出 `primary`/`primary_hover`/`primary_active`/`accent`/`ring`，再写入 `ThemeConfig`。

---

## 5. Arke 风格关键 Token 映射

Janus 视觉目标：Arke 的 Windows 原生感 + 清爽科技风。关键 token 映射如下：

| 视觉维度 | gpui-kit Token | Arke 语义/建议值 | 说明 |
|---|---|---|---|
| **窗口背景** | `background` | `wash/background` → `#f8f9fb`（浅）/ `#09090b`（深） | 最底层背景 |
| **主文字** | `foreground` | `text()` → `#18181b`（浅）/ `#fafafa`（深） | 标题、正文 |
| **次要文字** | `muted_foreground` | `text_muted()` → `#71717a`（浅）/ `#a1a1aa`（深） | 时间戳、占位符 |
| **强调色** | `primary` / `accent` | 用户选择色相的 OKLCH 主色 | 按钮、选中、焦点环 |
| **强调悬停** | `primary_hover` | OKLCH 计算出的 hover 色 | |
| **强调按下** | `primary_active` | OKLCH 计算出的 active 色 | |
| **面板/卡片背景** | `surface` | `surface()` → `#ffffff`（浅）/ `#18181b`（深） | 内容区、卡片 |
| **次按钮/悬停** | `secondary` | `wash()` | 工具栏背景 |
| **危险/断开** | `destructive` | `signal_bad()` | 删除、错误、离线 |
| **边框/分隔线** | `border` | `divider()` → `#e4e4e7`（浅）/ `#27272a`（深） | 细线、表头分隔 |
| **焦点环** | `ring` | `accent()` | 输入框、按钮焦点 |
| **阴影** | 自定义 `shadow_sm/md/lg` | Arke 细微投影 | 弹窗、浮动面板 |
| **圆角** | `radius` / `radius_lg` | 默认 6，弹窗 8 | 卡片 6、按钮 6、输入框 6 |
| **图表色** | `chart_1..chart_5` | 主题色板循环 | 多通道曲线颜色 |

### 5.1 阴影 Token 建议

| 名称 | 浅色模式 | 深色模式 | 用途 |
|---|---|---|---|
| `shadow_sm` | `0 1px 2px rgba(0,0,0,0.05)` | `0 1px 2px rgba(0,0,0,0.2)` | 按钮、卡片 |
| `shadow_md` | `0 4px 6px rgba(0,0,0,0.07)` | `0 4px 6px rgba(0,0,0,0.25)` | 下拉、浮层 |
| `shadow_lg` | `0 10px 15px rgba(0,0,0,0.1)` | `0 10px 15px rgba(0,0,0,0.3)` | 弹窗、命令面板 |

### 5.2 圆角 Token 建议

| 元素 | 圆角值 | 说明 |
|---|---|---|
| 按钮 | 6 px | 标准按钮 |
| 输入框 | 6 px | 输入/选择框 |
| 卡片/面板 | 8 px | 内容卡片 |
| 弹窗 | 10 px | 大半径 |
| Tab 标签 | 6 px | folder 风格 |
| Sidebar 项 | 6 px | active 背景 |
| 图标按钮 | 6 px | 小型按钮 |

---

## 6. 页面路由与 Tab 切换机制

### 6.1 全局导航：Sidebar

Sidebar 控制一级页面切换。Janus 一级页面固定为：

| 路由 Key | 页面 | 是否多 Tab |
|---|---|---|
| `connect` | 连接页 | 是（每个连接一个 Tab） |
| `terminal` | 终端页 | 是（每个连接一个 Tab） |
| `plot` | 绘图页 | 是（每个 ChartGroup 一个 Tab） |
| `tools` | 工具箱页 | 否 |
| `settings` | 设置页 | 否 |

Sidebar 点击切换 `active_route`；若目标页面支持多 Tab，则显示对应 TabBar。

### 6.2 局部 Tab：TabBar

TabBar 只出现在支持多实例的页面内：

```rust
pub struct PageState {
    pub route: Route,
    pub tabs: Vec<TabItem>,
    pub active_tab: usize,
}

pub struct TabItem {
    pub id: String,
    pub icon: IconName,
    pub label: String,
    pub closable: bool,
    pub pinned: bool,
}
```

- 点击 Sidebar 项时，若该路由无 Tab，直接显示页面；若有 Tab，默认激活最近一个。
- 用户可通过工具栏按钮新建 Tab（如“新建连接”、“新建绘图组”）。
- Tab 支持关闭、固定、拖拽排序；关闭最后一个可选返回空状态或保留一个默认 Tab。

### 6.3 Workspace 渲染

```rust
fn workspace_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
    match self.route {
        Route::Connect => connect_page(cx),
        Route::Terminal => terminal_page(cx, self.active_tab_id()),
        Route::Plot => plot_page(cx, self.active_tab_id()),
        Route::Tools => tools_page(cx),
        Route::Settings => settings_page(cx),
    }
}
```

### 6.4 空状态

当某路由下没有 Tab 时，Workspace 显示空状态：

- 连接页：提示“选择设备并连接”。
- 终端页：提示“先建立连接”。
- 绘图页：提示“创建新的绘图组或打开 CSV”。

空状态使用 `Card` + `Icon` + `Button` 组合实现。

---

## 7. 实现顺序建议

1. **搭建主窗口骨架**：TitleBar + Sidebar + Resizable + Workspace + StatusBar。
2. **加载主题文件**：`assets/themes/janus-light.json` / `janus-dark.json`，实现 `theme::init()`。
3. **实现 Sidebar 路由切换**：先点亮 5 个一级页面入口。
4. **实现空状态页面**：每个页面一个默认欢迎视图。
5. **逐个迁移页面**：连接页 → 终端页 → 绘图页 → 工具箱 → 设置。
6. **补 Tab 机制**：为连接/终端/绘图页添加多实例 TabBar。
7. ** polishing**：微调动效、阴影、圆角、焦点环，逼近 Arke 视觉。

---

## 8. 关联文档

- [02-architecture.md](02-architecture.md) L0/L1/L2/L3 架构与数据流
- [05-services.md](05-services.md) L2 应用服务层与 ViewModel 输出
- [07-icons-assets.md](../specs/07-icons-assets.md) 图标、字体与应用图标资源
- [08-i18n.md](../specs/08-i18n.md) 多语言与界面文案
- [09-chart.md](../specs/09-chart.md) 绘图方案：gpui-kit Chart、降采样与 Argus 接入
