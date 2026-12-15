# 07 - Janus GPUI 重构：图标与资源方案

> 本档说明 Janus GPUI 版本的图标、字体、应用图标、主题资源如何组织，以及与旧 Tauri/React 版本的差异。

---

## 1. 现状盘点

旧仓库 `combridge-rust` 的图标/资源很少：

```text
public/
├── icon.png          # 应用图标
├── languages.svg     # 语言切换图标
├── tauri.svg         # Tauri logo
└── vite.svg          # Vite logo

src/assets/
└── react.svg         # React logo
```

这些大多是框架占位图标。真正业务相关的图标主要依赖前端组件库 **Ant Design Icons**（`@ant-design/icons`），通过 npm 引入。

多语言文件：

```text
src/locales/
├── en-US/
│   ├── ble.json
│   ├── common.json
│   ├── dashboard.json
│   ├── gh3036.json
│   ├── gh3220.json
│   ├── home.json
│   ├── ota.json
│   ├── protocol.json
│   ├── serial.json
│   ├── sidebar.json
│   ├── system.json
│   └── waveform.json
└── zh-CN/
    └── ...（同上）
```

---

## 2. GPUI 下的图标方案

GPUI / gpui-kit 不使用 npm 图标库，而是通过 `AssetSource` 加载 SVG 图标。

### 2.1 gpui-kit 内置图标

gpui-kit 默认包含 **101 个组件级图标**（来自 Lucide），通过 `IconName` 使用：

```rust
use gpui_kit::component::{Icon, IconName};

Icon::new(IconName::Search).small()
Icon::new(IconName::Settings)
Icon::new(IconName::Usb)
Icon::new(IconName::Bluetooth)
Icon::new(IconName::Trash2)
```

完整列表见 [gpui-kit Icon 文档](https://gpui-kit.com/versions/main/zh-CN/component/icon/)。

### 2.2 自定义 SVG 图标

Janus 需要的业务图标（如「串口」「波形」「OTA」「产测」）如果没有对应 `IconName`，可以：

1. 找 Lucide 近义图标替代（推荐，保持风格统一）；
2. 自备 SVG 文件，通过 `Icon::data()` 或自定义 `AssetSource` 加载。

#### 方式 A：直接嵌入 SVG 字节

```rust
use gpui_kit::component::Icon;

let icon = Icon::default().data(include_bytes!("../../assets/icons/serial-port.svg"));
```

#### 方式 B：自定义 AssetSource

```rust
use gpui_kit::assets::{Assets as DefaultAssets, icon_assets};
use std::borrow::Cow;

// 选择更多 Lucide 图标
icon_assets!(ExtraIcons, [Usb, Bluetooth, Activity, Settings]);

pub struct JanusAssets;

impl AssetSource for JanusAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        DefaultAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = DefaultAssets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
```

在 main 中注册：

```rust
gpui_kit::application()
    .with_assets(JanusAssets)
    .run(|cx| {
        gpui_kit::init(cx);
        // ...
    });
```

---

## 3. 推荐图标映射

旧菜单/页面 → gpui-kit `IconName`（或自定义 SVG）：

| 旧菜单（sidebar.json） | gpui-kit 图标 | 说明 |
|---|---|---|
| home | `IconName::Home` | |
| serial | `IconName::Usb` 或自定义 serial-port.svg | |
| ble | `IconName::Bluetooth` | |
| dashboard | `IconName::LayoutDashboard` | |
| gh3036 | 自定义 `chip.svg` | 专用协议芯片图标 |
| gh3220 | 自定义 `chip.svg` | |
| ota | `IconName::ArrowBigUpDash` 或 `Upload` | |
| protocol | `IconName::FileJson` 或 `Binary` | |
| waveform | `IconName::Activity` 或 `LineChart` | |
| system | `IconName::Settings` | |
| device | `IconName::Cpu` 或 `HardDrive` | |
| 语言切换 | `IconName::Languages` | 对应旧 languages.svg |
| 断开连接 | `IconName::Unplug` | |
| 清空 | `IconName::Eraser` | |
| 保存 | `IconName::Save` | |
| 导出 | `IconName::Download` | |
| 发送 | `IconName::Send` | |

---

## 4. 应用图标（窗口图标/任务栏图标）

旧仓库用 `public/icon.png`。新 GPUI 仓库建议：

```text
assets/icons/
├── app-icon.png          # 256x256 主图标
├── app-icon.ico          # Windows 可执行文件图标
├── app-icon.icns         # macOS 图标（如需跨平台）
└── tray-icon.png         # 系统托盘图标
```

GPUI 窗口图标通过 `WindowOptions` 或平台 API 设置：

```rust
WindowOptions {
    window_bounds: Some(...),
    titlebar: Some(TitleBar::title_bar_options()),
    ..Default::default()
}
```

具体平台打包图标在 [12-build-packaging.md](../upgrade/12-build-packaging.md) 详述。

---

## 5. 字体资源

### 5.1 需求

Janus 需要：
- 界面字体：系统默认 sans-serif（gpui-kit 默认 `.SystemUIFont`）；
- 终端/HEX 显示：等宽字体（monospace），建议 Consolas / Menlo / JetBrains Mono；
- CJK 支持：中文界面需确保系统有中文字体回退。

### 5.2 字体配置

gpui-kit 主题配置支持字体：

```json
{
  "font.family": ".SystemUIFont",
  "mono_font.family": "JetBrains Mono",
  "font.size": 14,
  "mono_font.size": 13
}
```

如果需要内嵌字体（例如 JetBrains Mono），放入 `assets/fonts/` 并通过 GPUI font system 注册。

```text
assets/fonts/
├── JetBrainsMono-Regular.ttf
└── JetBrainsMono-Bold.ttf
```

---

## 6. 主题资源

详见 [06-ui-framework.md](../architecture/06-ui-framework.md)。资源位置：

```text
assets/themes/
├── janus-light.json
└── janus-dark.json
```

内容格式为 gpui-kit `ThemeConfig` JSON，覆盖颜色 token、半径、字体、阴影。

---

## 7. 资源目录最终结构

```text
assets/
├── icons/
│   ├── app-icon.png
│   ├── app-icon.ico
│   ├── serial-port.svg        # 自定义业务图标
│   ├── chip.svg
│   └── ...
├── fonts/
│   └── JetBrainsMono-Regular.ttf
└── themes/
    ├── janus-light.json
    └── janus-dark.json
```

---

## 8. 旧资源迁移建议

| 旧资源 | 处理方式 |
|---|---|
| `public/icon.png` | 复制到 `assets/icons/app-icon.png`，并生成 `.ico` |
| `public/languages.svg` | 用 `IconName::Languages` 替代 |
| `public/tauri.svg` / `vite.svg` / `react.svg` | 丢弃 |
| Ant Design Icons | 用 gpui-kit `IconName` 或 Lucide 替代 |
| 自定义业务图标 | 转 SVG 放入 `assets/icons/`，通过 AssetSource 加载 |

---

## 9. 关联文档

- [06-ui-framework.md](../architecture/06-ui-framework.md) 主题与 UI 框架
- [08-i18n.md](08-i18n.md) 多语言
- [12-build-packaging.md](../upgrade/12-build-packaging.md) 打包与图标
