# 13 - Janus GPUI 重构：主题设计与命名

> 历史视觉参考。实现与验收以 [17 · 主题系统执行计划](17-theme-system-execution.md) 为准，特别是 JSON、五种材质、系统回退和阶段顺序。

> 本档为 Janus 设计多组 Windows 风格的主题，包括浅色、深色、玻璃/云母/亚克力质感，以及对应的命名规范和颜色参考。
> 主题实现基于 gpui-kit `ThemeConfig` JSON，参考 Arke 两层模型但避免引入 AGPL 代码。

---

## 1. 设计目标

- 原生 Windows 质感：Mica 云母、Acrylic 亚克力、Smoke 烟雾、Solid 纯色；
- 多风格可选：办公干净、深色专业、玻璃现代、工业工具感；
- 浅色/深色成对出现，切换时语义 token 不变；
- 命名统一、易识别，方便在设置面板用 tile 展示。

---

## 2. 材质定义

参考 [Windows Fluent Design Materials](https://learn.microsoft.com/zh-cn/windows/apps/design/signature-experiences/materials) 的四种材质：

| 材质 | 英文 | 特点 | 用途 |
|---|---|---|---|
| 纯色 | Solid | 不透明、低性能开销 | 默认主题、老旧设备兼容 |
| 云母 | Mica | 从桌面壁纸取色、轻微染色、静态 | 窗口背景、标题栏 |
| 亚克力 | Acrylic | 高斯模糊 + 噪点、半透明毛玻璃 | 侧边栏、弹出菜单、Flyout |
| 烟雾 | Smoke | 半透明黑色遮罩 | 对话框、模态浮层 |

Janus 主题配置里用 `material` 字段标记材质，但 GPUI 目前对真实 Mica/Acrylic 的支持取决于平台和 gpui-kit 版本。若 GPU/平台不支持，则回退到纯色 + 半透明 alpha 模拟。

---

## 3. 主题命名规范

格式：`<风格名> <Light|Dark>`

示例：
- `Fluent Light`
- `Fluent Dark`
- `Mica Light`
- `Mica Dark`

文件命名：

```text
assets/themes/
├── fluent-light.json
├── fluent-dark.json
├── mica-light.json
├── mica-dark.json
├── acrylic-light.json
├── acrylic-dark.json
├── industrial-light.json
├── industrial-dark.json
├── graphite-light.json
├── graphite-dark.json
├── ocean-light.json
├── ocean-dark.json
└── midnight.json
```

---

## 4. 主题列表

### 4.1 Fluent（办公默认）

最像 Windows 11 文件资源管理器的干净风格。

| 字段 | Fluent Light | Fluent Dark |
|---|---|---|
| 材质 | Solid（可切 Mica） | Solid（可切 Mica） |
| ground | `#f3f3f3` | `#202020` |
| surface | `#fbfbfb` | `#1a1a1a` |
| panel | `#ffffff` | `#262626` |
| ink | `#1b1b1b` | `#ececec` |
| muted | 0.78 alpha | 0.72 alpha |
| line | 0.10 alpha | 0.12 alpha |
| accent | `#0078d4` | `#4cc2ff` |
| danger | `#c4314b` | `#f07a8c` |
| success | `#107c10` | `#6ccb5f` |

适合：默认主题、普通用户、长时间办公。

### 4.2 Mica（云母质感）

Windows 11 标志性云母材质，背景轻微染桌面色。

| 字段 | Mica Light | Mica Dark |
|---|---|---|
| 材质 | Mica | Mica |
| ground | `#f3f3f3` @ 0.92 | `#202020` @ 0.88 |
| surface | `#fbfbfb` @ 0.96 | `#1a1a1a` @ 0.92 |
| panel | `#ffffff` @ 0.95 | `#262626` @ 0.90 |
| ink | `#1b1b1b` | `#ececec` |
| accent | `#0067c0` | `#4cc2ff` |

特点：窗口背景会带一点 wallpaper 色调；活动/非活动窗口有轻微明度变化。

### 4.3 Acrylic（亚克力/毛玻璃）

高斯模糊 + 半透明，侧边栏和弹出菜单常用。

| 字段 | Acrylic Light | Acrylic Dark |
|---|---|---|
| 材质 | Acrylic | Acrylic |
| ground | `#fbfbfb` @ 0.82 | `#1a1a1a` @ 0.78 |
| surface | `#ffffff` @ 0.72 | `#262626` @ 0.68 |
| panel | `#ffffff` @ 0.64 | `#2d2d2d` @ 0.60 |
| ink | `#1b1b1b` | `#ececec` |
| accent | `#0078d4` | `#4cc2ff` |
| blur_radius | 24px | 24px |
| noise | 0.03 | 0.03 |

适合：工具类侧边栏、Settings 弹窗、Command Palette。
注意：性能开销高于 Mica，旧设备可回退 Solid。

### 4.4 Industrial（工业工具感）

深色为主，高对比，适合工厂/产测/暗房环境。

| 字段 | Industrial Light | Industrial Dark |
|---|---|---|
| 材质 | Solid | Solid |
| ground | `#e8e8e8` | `#0d0d0f` |
| surface | `#f2f2f2` | `#151619` |
| panel | `#ffffff` | `#1e2025` |
| ink | `#0a0a0a` | `#d9dce2` |
| accent | `#e87722` | `#ff9e42` |
| danger | `#c4314b` | `#ff5f73` |
| success | `#107c10` | `#3cdc3c` |

特点：强调色用橙（警示/操作），文本对比度拉高，按钮更硬朗。

### 4.5 Graphite（石墨灰）

比 Fluent Dark 更冷的灰调，类似 Visual Studio 深色主题。

| 字段 | Graphite Light | Graphite Dark |
|---|---|---|
| 材质 | Solid | Solid |
| ground | `#e5e7eb` | `#1e1e1e` |
| surface | `#f3f4f6` | `#252526` |
| panel | `#ffffff` | `#2d2d30` |
| ink | `#1f2937` | `#cccccc` |
| accent | `#007acc` | `#007acc` |
| danger | `#c4314b` | `#f48771` |

适合：开发者、长时间盯屏、低饱和偏好。

### 4.6 Ocean（海洋蓝）

浅色偏蓝、深色偏青，给人冷静、科技、医疗感。

| 字段 | Ocean Light | Ocean Dark |
|---|---|---|
| 材质 | Solid | Solid |
| ground | `#f0f4f8` | `#0a1628` |
| surface | `#ffffff` | `#111e32` |
| panel | `#ffffff` | `#1a2b45` |
| ink | `#102a43` | `#d6e3f0` |
| accent | `#0b69a3` | `#48a9fe` |
| danger | `#c4314b` | `#ff7a8a` |

适合：医疗、实验室、需要低刺激的阅读场景。

### 4.7 Midnight（午夜纯黑）

OLED 友好，纯黑底 + 霓虹强调色。

| 字段 | Midnight |
|---|---|
| 材质 | Solid |
| ground | `#000000` |
| surface | `#0a0a0a` |
| panel | `#141414` |
| ink | `#e6e6e6` |
| muted | 0.70 alpha |
| accent | `#00d4ff` |
| danger | `#ff2e63` |
| success | `#00e676` |

适合：OLED 屏幕、夜间使用、追求高对比的用户。

---

## 5. 主题切换与可设置项

参考 Arke 的设置项，Janus 外观配置应包含以下字段：

```rust
pub enum ThemeMode {
    System,  // 跟随系统（默认）
    Light,
    Dark,
}

pub enum DarkShade {
    Black,  // 近黑
    Gray,   // 深灰
}

pub enum Material {
    Solid,
    Mica,
    MicaAlt,
    Acrylic,
}

pub enum AccentSource {
    ThemeDefault,      // 使用当前主题自带 accent
    WindowsAccent,     // 读取 Windows 系统强调色
    Custom(String),    // 用户自定义 HEX
}

pub enum Tint {
    None,
    Accent,    // 强调色色相
    Paper,     // 纸面色框架
    Custom(String),
}

pub enum Density {
    Compact,
    Default,
    Comfortable,
}

pub struct AppearanceSettings {
    pub theme_mode: ThemeMode,          // 系统/浅色/深色
    pub light_theme: String,            // 浅色主题 id
    pub dark_theme: String,             // 深色主题 id
    pub dark_shade: DarkShade,          // 深色底是近黑还是深灰
    pub material: Material,             // Solid / Mica / MicaAlt / Acrylic
    pub accent_source: AccentSource,    // 强调色来源
    pub custom_accent: Option<String>,  // 自定义 HEX
    pub tint: Tint,                     // 框架染色
    pub custom_tint: Option<String>,    // 自定义 tint HEX
    pub ui_scale: f32,                  // 全局缩放，默认 1.0
    pub density: Density,               // 紧凑/默认/宽松
    pub font_family: String,            // UI 字体
    pub mono_font_family: String,       // 等宽字体
    pub font_size: f32,                 // 基准字号
    pub sidebar_width: f32,             // 侧边栏宽度，默认 248
    pub sidebar_collapsed: bool,        // 是否折叠成 rail
    pub background_image: Option<String>, // 自定义背景图（可选）
    pub reduce_motion: bool,            // 减少动画
    pub always_show_scrollbars: bool,   // 滚动条常驻
}
```

### 与 Arke 的对应关系

| Arke 设置项 | Janus 设置项 | 说明 |
|---|---|---|
| `ThemeMode` | `theme_mode` | 完全一致 |
| `Accent`（arke/windows/#rrggbb） | `accent_source` + `custom_accent` | 多一种「主题默认」 |
| `Tint`（none/accent/paper/#rrggbb） | `tint` + `custom_tint` | 完全一致 |
| `DarkShade` | `dark_shade` | 深色底黑/灰 |
| `Material` | `material` | Mica / MicaAlt / Acrylic / Solid |
| `ui_scale` | `ui_scale` | 全局缩放 |
| `density` | `density` | 控件间距密度 |
| `font` | `font_family` / `mono_font_family` / `font_size` | 字体配置 |
| `sidebar_*` | `sidebar_width` / `sidebar_collapsed` | 侧边栏状态 |
| `background_image` | `background_image` | 自定义背景图 |
| — | `reduce_motion` | 减少动画 |
| — | `always_show_scrollbars` | 滚动条常驻 |

### 主题切换规则

- `ThemeMode::System`：根据 Windows 当前模式切换 `light_theme` / `dark_theme`；
- `ThemeMode::Light`：固定 `light_theme`；
- `ThemeMode::Dark`：固定 `dark_theme`；
- `dark_shade` 影响深色主题底层 palette 选择（Black 或 Gray）；
- `material` 影响窗口背景材质，不支持的 GPU 回退 Solid；
- `accent_source` 为 `ThemeDefault` 时，使用主题 JSON 中的 `accent_default`；
- `accent_source` 为 `WindowsAccent` 时，读取系统强调色；
- `accent_source` 为 `Custom` 时，使用 `custom_accent` HEX；
- `tint` 为 `Accent` 时，用最终 accent 色相给框架背景染色；
- `tint` 为 `Paper` 时，框架直接画成纸面色；
- 切换任何外观设置时，重新生成 `ThemeConfig` 并 `window.refresh()`。

---

## 6. gpui-kit ThemeConfig 映射示例

以 `fluent-light.json` 为例：

```json
{
  "name": "Fluent Light",
  "id": "fluent-light",
  "appearance": "light",
  "material": "solid",
  "colors": {
    "background": "#f3f3f3",
    "surface": "#fbfbfb",
    "panel": "#ffffff",
    "foreground": "#1b1b1b",
    "foreground.muted": "rgba(27,27,27,0.78)",
    "foreground.subtle": "rgba(27,27,27,0.63)",
    "foreground.disabled": "rgba(27,27,27,0.36)",
    "border": "rgba(27,27,27,0.10)",
    "border.strong": "rgba(27,27,27,0.22)",
    "accent_default": "#0078d4",
    "accent": "#0078d4",
    "accent.foreground": "#ffffff",
    "accent.wash": "rgba(0,120,212,0.12)",
    "accent.border": "rgba(0,120,212,0.40)",
    "danger": "#c4314b",
    "danger.background": "#fde7e9",
    "success": "#107c10",
    "success.background": "#e6f4ea",
    "warning": "#9c5f00",
    "warning.background": "#fff4e5",
    "shadow": "rgba(0,0,0,0.08)"
  },
  "font": {
    "family": ".SystemUIFont",
    "size": 14,
    "weight": "400"
  },
  "mono_font": {
    "family": "Consolas",
    "size": 13
  },
  "radius": {
    "sm": 4,
    "md": 6,
    "lg": 8,
    "xl": 12
  },
  "shadows": {
    "sm": "0 1px 2px rgba(0,0,0,0.06)",
    "md": "0 4px 8px rgba(0,0,0,0.08)",
    "lg": "0 8px 16px rgba(0,0,0,0.12)"
  }
}
```

> 注：具体字段名需以 gpui-kit 0.12.0 的 `ThemeConfig` 序列化结构为准，上表为示意。

---

## 7. 设置面板主题选择器

建议 UI 这样组织：

```text
外观
├── 模式：系统 / 浅色 / 深色
├── 浅色主题：Fluent Light / Mica Light / Acrylic Light / ...
├── 深色主题：Fluent Dark / Mica Dark / Industrial Dark / ...
├── 深色底调：Black / Gray
├── 材质：Solid / Mica / Mica Alt / Acrylic
├── 强调色来源：主题默认 / Windows 强调色 / 自定义 HEX
│   └── 自定义 HEX 色盘（仅自定义时启用）
├── 框架染色：无 / 强调色 / 纸面色 / 自定义 HEX
│   └── 自定义 HEX 色盘（仅自定义时启用）
├── 全局缩放：80% / 90% / 100% / 110% / 125% / 150%
├── 界面密度：紧凑 / 默认 / 宽松
├── 字体
│   ├── UI 字体
│   ├── 等宽字体
│   └── 基准字号
├── 侧边栏
│   ├── 宽度（滑块，默认 248）
│   └── 默认折叠
├── 背景图（可选）
├── 减少动画
└── 滚动条常驻
```

用 tile 网格展示每套主题的缩略图：

| tile 内容 |
|---|---|
| 小色板（ground/surface/accent/ink） |
| 主题名 |
| 材质标签（Solid / Mica / Acrylic） |

### 多主题色实现方式

1. 主题 JSON 中保留 `accent_default` 字段；
2. 加载时根据 `AccentSource` 替换 `colors.accent`；
3. 所有派生色（`accent.foreground`、`accent.wash`、`accent.border`）由程序根据最终 accent 重新计算；
4. Windows 强调色读取通过 Windows API（`DwmGetColorizationColor` 或注册表）；
5. 自定义 HEX 实时预览，确认后写入 `SettingsStore`；
6. `tint` 影响 `background` / `surface` 的色相偏移，明度保持原主题；
7. `ui_scale` 影响所有尺寸 token 的读取，gpui-kit 的 `rem()` 或自定义 `scaled_px` 中乘以该系数；
8. `density` 影响控件间距、行高、侧边栏 rail 宽度。

---

## 8. 向后兼容

- 主题 JSON 增加 `version` 字段，当前 `1`；
- 未知字段忽略；
- 缺失字段回退到 `fluent-light` 默认值；
- 用户自定义主题可放 `~/.config/janus/themes/`。

---

## 9. 关联文档

- [06-ui-framework.md](../architecture/06-ui-framework.md) UI 框架与主题加载
- [08-i18n.md](08-i18n.md) 多语言
- [12-build-packaging.md](../upgrade/12-build-packaging.md) 打包与资源嵌入
- `docs/design-system/01-theme-colors.md` — Arke 两层颜色模型参考
