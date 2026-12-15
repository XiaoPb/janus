# 01 - Janus GPUI 重构：项目启动与目录布局

> 本档回答三个问题：
> 1. 新建项目还是原地重构？
> 2. 目录框架怎么布局？
> 3. 迁移旧代码的初始策略。
> 默认采用 **gpui-kit 风格路线**，但目录结构也兼容后续切到 arke-ui。

---

## 1. 推荐：新建仓库

旧仓库 `E:\Code\CPP\combridge-rust` 是 Tauri 2 + React，包含：
- `package.json` / `vite.config.ts` / `src/`（React 前端）
- `src-tauri/Cargo.toml` + `src-tauri/src/`（Tauri Rust 后端）
- `libs/`（协议库）

原地改造成 GPUI 会留下大量 React/Tauri 包袱，容易变成「废墟上的重建」。

### 新仓库方案

```text
E:\Code\Rust\janus       # 新仓库
E:\Code\CPP\combridge-rust        # 旧仓库保留，作为参考源
```

### 优势

| 优势 | 说明 |
|---|---|
| 干净起点 | 无 Tauri/React 包袱 |
| 正确分层 | 从第一天按 L0/L1/L2/L3 拆分 crate |
| 并行运行 | 旧 app 继续维护，新 app 逐步替换 |
| 容易回滚 | 新 app 不成熟不影响旧 app 发布 |
| 许可证清晰 | 新仓库可独立选择 Apache-2.0 / AGPL |

---

## 2. 新仓库目录布局

```text
janus/
├── Cargo.toml                    # workspace 定义
├── README.md
├── LICENSE                       # Apache-2.0 或 AGPL
├── rust-toolchain.toml           # 固定 Rust 版本（建议 1.100.0）
├── .gitignore
├── assets/
│   ├── icons/                    # 应用图标、侧边栏图标、工具图标
│   ├── fonts/                    # 等宽字体、CJK 字体
│   └── themes/
│       ├── janus-light.json  # gpui-kit ThemeConfig
│       └── janus-dark.json
├── crates/
│   ├── janus-core/                  # L0：传输抽象、错误、缓冲、时间
│   ├── janus-transports/            # L0 实现：serial / ble / tcp / csv
│   ├── janus-protocols/             # L1：协议注册表、plain_text、lua、gh3036、gh3220、json
│   ├── janus-services/              # L2：AppService、DeviceManager、EventBus、PlotPipeline、SettingsStore
│   ├── janus-tools/                 # 工具箱插件：ota、factory、loopback、buffer、batch
│   └── janus-ui/                    # L3：GPUI 入口、主题、窗口、页面、图表
├── locales/                      # 多语言文件（rust-i18n）
│   ├── en.yml                    # 英文
│   ├── zh-CN.yml                 # 简体中文
│   └── ui.yml                    # 覆盖 gpui-component 组件翻译
├── docs/                         # 项目内部文档
├── scripts/                      # 构建/打包脚本
│   ├── build.ps1
│   └── package.ps1
└── tests/
    ├── integration/              # 集成测试
    └── fixtures/                 # 测试 CSV / 协议样本
```

### crate 依赖规则

```text
janus-ui           → janus-services, janus-protocols, janus-transports, janus-core, gpui-kit
janus-tools        → janus-services, janus-protocols, janus-core
janus-services     → janus-protocols, janus-transports, janus-core
janus-protocols    → janus-core
janus-transports   → janus-core
janus-core         → （无内部依赖）
```

**原则：依赖只向下，UI 不直接依赖传输层。**

---

## 3. workspace Cargo.toml 示例

```toml
[workspace]
resolver = "3"
members = [
    "crates/janus-core",
    "crates/janus-transports",
    "crates/janus-protocols",
    "crates/janus-services",
    "crates/janus-tools",
    "crates/janus-ui",
]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.100.0"
license = "Apache-2.0"  # 或 AGPL，见 03-license.md
authors = ["Your Name"]

[workspace.dependencies]
gpui-kit = "0.12.0"
serialport = "4"
bluest = "0.7"
tokio = { version = "1", features = ["rt-multi-thread", "sync", "time"] }
serde = { version = "1", features = ["derive", "rc"] }
serde_json = "1"
chrono = "0.4"
mlua = { version = "0.9", features = ["lua54", "vendored", "send"] }
rust-i18n = "4.2"
```

---

## 4. 旧代码吸收策略

### 可直接搬运

| 旧仓库路径 | 新位置 |
|---|---|
| `src-tauri/src/device/serial/*.rs` | `janus-transports/src/serial.rs` |
| `src-tauri/src/device/ble/ble_manager.rs` | `janus-transports/src/ble.rs` |
| `src-tauri/src/protocol/lua_engine.rs` | `janus-protocols/src/lua/engine.rs` |
| `src-tauri/src/service/event_bus.rs` | `janus-services/src/event_bus.rs` |
| `src-tauri/src/gh3036/*.rs` | `janus-protocols/src/gh3036.rs` |
| `src-tauri/src/gh3220/*.rs` | `janus-protocols/src/gh3220/` |
| `src-tauri/src/ota/protocol/goodix/*.rs` | `janus-tools/src/ota.rs` |
| `src-tauri/src/factory/*.rs` | `janus-tools/src/factory.rs` |
| `libs/gh-uprotocol` | `crates/gh-uprotocol` 或并入 `janus-protocols` |
| `libs/protocol_rust` | `crates/protocol-rust` 或并入 `janus-protocols` |
| `src/locales/*.json` | `locales/*.yml`（转换格式） |

### 必须重写

| 旧仓库部分 | 新实现 |
|---|---|
| `src/` React 组件 | GPUI view |
| `src-tauri/src/commands/*.rs` | `janus-services` API |
| `src-tauri/src/state/app_state.rs` | GPUI entity + SettingsStore |
| antd 表单/表格 | gpui-kit Form/DataTable |
| echarts/recharts | gpui-kit Chart 或 Argus 核心 |

---

## 5. 迁移顺序

```text
Phase 1: janus-core
Phase 2: janus-transports（先串口或 BLE 跑通一个）
Phase 3: janus-protocols（plain_text + 一个现有协议）
Phase 4: janus-services
Phase 5: janus-ui 骨架（窗口/Sidebar/Tabs/StatusBar）
Phase 6: janus-ui 页面（连接 → 终端 → 绘图 → 设置）
Phase 7: janus-tools
Phase 8: 打磨（主题、图标、多语言、图表性能、打包）
```

---

## 6. 与旧仓库的关系

- 旧仓库 `combridge-rust` 继续维护；
- 新仓库 `janus` 从 `0.1.0` 开始；
- 新仓库稳定后，再决定替代旧仓库的时机。

---

## 7. 关联文档

- [02-architecture.md](../architecture/02-architecture.md) 架构边界
- [07-icons-assets.md](07-icons-assets.md) 图标资源
- [08-i18n.md](08-i18n.md) 多语言
- [11-migration.md](../upgrade/11-migration.md) 详细迁移清单
- `docs/design-system/26-janus-restructure-plan.md` — 重构方式总览
