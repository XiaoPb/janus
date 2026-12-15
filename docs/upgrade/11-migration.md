# 11 - Janus GPUI 重构：旧代码迁移清单

> 本档把旧仓库 `E:\Code\CPP\combridge-rust` 的文件一一映射到新仓库 `janus` 的 crate/目录，并说明迁移方式、重写策略、发布订阅转接、状态管理转换。

## 1. 迁移原则

1. **只搬纯 Rust 业务逻辑**：传输、协议、服务、工具；
2. **React/Tauri 相关全部重写**：前端组件、command 桥接、state；
3. **L0/L1/L2 先稳，L3 后快**：先保证数据能从设备走到 EventBus；
4. **发布订阅必须转接**：旧 command→state→event→React 流改为 L1→EventBus→L3；
5. **配置多语言资产继承**：JSON 转 YAML，key 规范化。

## 2. 目录更迭总表

### 2.1 顶层结构

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `package.json` | 删除 | Vite/React 依赖全部废弃 |
| `vite.config.ts` | 删除 | |
| `index.html` | 删除 | GPUI 不需要 HTML 入口 |
| `src/` | 删除 | React 源码全部重写为 `crates/janus-ui` |
| `src-tauri/Cargo.toml` | `Cargo.toml` | 重写为 workspace |
| `src-tauri/src/main.rs` | `crates/janus-ui/src/main.rs` | 重写为 GPUI 入口 |
| `src-tauri/src/lib.rs` | 拆分 | 业务逻辑移到各 crate |
| `src-tauri/src/commands/` | 删除 | 改为 `janus-services` API |
| `src-tauri/src/state/` | 删除 | 改为 GPUI entity + SettingsStore |
| `public/` | `assets/` | 只保留 `icon.png`，其余丢弃 |
| `src/assets/` | 删除 | |
| `src/locales/` | `locales/` | JSON 转 YAML |
| `libs/` | `crates/` | 协议库移入 |
| `docs/` | 保留 | 作为旧文档参考 |
| `scripts/` | `scripts/` | 改写为 GPUI 构建脚本 |

### 2.2 L0 传输层映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src-tauri/src/device/mod.rs` | `crates/janus-core/src/transport.rs` | 提取通用 trait |
| `src-tauri/src/device/cache.rs` | `crates/janus-core/src/buffer.rs` | 改为 RingBuffer |
| `src-tauri/src/device/device_manager.rs` | `crates/janus-services/src/device_manager.rs` | 上移 L2 |
| `src-tauri/src/device/serial/mod.rs` | `crates/janus-transports/src/serial.rs` | 搬运并适配 |
| `src-tauri/src/device/serial/serial_config.rs` | `crates/janus-core/src/serial.rs` 或内嵌 | 提取配置结构 |
| `src-tauri/src/device/serial/serial_manager.rs` | `crates/janus-transports/src/serial.rs` | 合并 |
| `src-tauri/src/device/serial/serial_port.rs` | `crates/janus-transports/src/serial.rs` | 合并 |
| `src-tauri/src/device/ble/mod.rs` | `crates/janus-transports/src/ble.rs` | 搬运并适配 |
| `src-tauri/src/device/ble/ble_manager.rs` | `crates/janus-transports/src/ble.rs` | 合并 |
| `src-tauri/src/device/ble/ble_traits.rs` | `crates/janus-core/src/transport.rs` | 泛化为 Transport trait |
| `src-tauri/src/device/ble/at_backend.rs` 等 | `crates/janus-transports/src/ble_at.rs` | 保留 AT 命令逻辑 |
| `src-tauri/src/device/ble/native/*.rs` | `crates/janus-transports/src/ble_native.rs` 或子模块 | 保留 native BLE 实现 |

### 2.3 L1 协议层映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src-tauri/src/protocol/mod.rs` | `crates/janus-protocols/src/lib.rs` | 重写为 Protocol trait + Registry |
| `src-tauri/src/protocol/lua_engine.rs` | `crates/janus-protocols/src/lua/engine.rs` | 搬运 |
| `src-tauri/src/protocol/script_loader.rs` | `crates/janus-protocols/src/lua/loader.rs` | 搬运 |
| `src-tauri/src/protocol/plugin_manager.rs` | `crates/janus-protocols/src/registry.rs` | 改为 ProtocolRegistry |
| `src-tauri/src/protocol/hook_executor.rs` | `crates/janus-protocols/src/hook.rs` | 保留钩子逻辑 |
| `src-tauri/src/gh3036/*.rs` | `crates/janus-protocols/src/gh3036.rs` | 合并为一个模块 |
| `src-tauri/src/gh3220/*.rs` | `crates/janus-protocols/src/gh3220/` | 按协议归档；沿用独立协议入口 |
| `src-tauri/src/waveform/*.rs` | `crates/janus-services/src/plot_pipeline.rs` | 波形缓冲上移 L2 |

### 2.4 L2 服务层映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src-tauri/src/service/mod.rs` | `crates/janus-services/src/lib.rs` | 重写 |
| `src-tauri/src/service/config.rs` | `crates/janus-services/src/settings_store.rs` | 改为 SettingsStore |
| `src-tauri/src/service/data_queue.rs` | `crates/janus-services/src/plot_pipeline.rs` | 并入 PlotPipeline |
| `src-tauri/src/service/event_bridge.rs` | `crates/janus-services/src/event_bus.rs` | 改为 EventBus |
| `src-tauri/src/service/event_bus.rs` | `crates/janus-services/src/event_bus.rs` | 搬运并适配 |
| `src-tauri/src/service/logger.rs` | `crates/janus-services/src/logger.rs` | 搬运 |
| `src-tauri/src/service/msgpack_handler.rs` | `crates/janus-protocols/src/msgpack.rs` | 下移 L1 |

### 2.5 L3 UI 层映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src/App.tsx` | `crates/janus-ui/src/app.rs` | 重写为 GPUI App model |
| `src/main.tsx` | `crates/janus-ui/src/main.rs` | 重写 |
| `src/pages/*.tsx` | `crates/janus-ui/src/pages/*.rs` | 逐一重写 |
| `src/components/*.tsx` | `crates/janus-ui/src/components/*.rs` | 用 gpui-kit 组件重写 |
| `src/store/*.ts` | 删除 | 改为 GPUI entity + SettingsStore |
| `src/hooks/*.ts` | 删除 | 改为 GPUI 订阅模式 |
| `src/router/*.ts` | 删除 | 改为 janus-ui 内部页面路由 |

### 2.6 工具箱映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src-tauri/src/ota/**/*.rs` | `crates/janus-tools/src/ota.rs` | 搬运并剥离 Tauri command |
| `src-tauri/src/factory/*.rs` | `crates/janus-tools/src/factory.rs` | 搬运 |
| `src-tauri/src/dashboard/*.rs` | `crates/janus-tools/src/dashboard.rs` 或并入 factory | 按需保留 |
| `src-tauri/src/update/*.rs` | `crates/janus-tools/src/ota.rs` | 合并到 OTA |

### 2.7 命令/状态/配置映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `src-tauri/src/commands/mod.rs` | 删除 | 无 Tauri command |
| `src-tauri/src/commands/serial.rs` | `crates/janus-services/src/device_manager.rs` | API 化 |
| `src-tauri/src/commands/ble.rs` | `crates/janus-services/src/device_manager.rs` | API 化 |
| `src-tauri/src/commands/ota.rs` | `crates/janus-tools/src/ota.rs` | API 化 |
| `src-tauri/src/commands/protocol.rs` | `crates/janus-protocols/src/registry.rs` | API 化 |
| `src-tauri/src/commands/waveform.rs` | `crates/janus-services/src/plot_pipeline.rs` | API 化 |
| `src-tauri/src/commands/preferences.rs` | `crates/janus-services/src/settings_store.rs` | API 化 |
| `src-tauri/src/commands/state.rs` | 删除 | 改为 GPUI Global |
| `src-tauri/src/commands/system.rs` | `crates/janus-services/src/system.rs` | 保留纯逻辑 |
| `src-tauri/src/state/app_state.rs` | `crates/janus-ui/src/app.rs` + `crates/janus-services/src/settings_store.rs` | 拆分 |
| `src-tauri/src/state/dispatcher.rs` | `crates/janus-services/src/event_bus.rs` | 改为 EventBus |
| `src-tauri/src/state/action.rs` | `crates/janus-services/src/event_bus.rs` | 事件化 |
| `src-tauri/src/state/persistence.rs` | `crates/janus-services/src/settings_store.rs` | 合并 |

### 2.8 协议库映射

| 旧路径 | 新路径 | 处理方式 |
|---|---|---|
| `libs/gh-uprotocol` | `crates/gh-uprotocol` | 保持独立或并入 janus-protocols |
| `libs/protocol_rust/rpc` | `crates/protocol-rust-rpc` | 保持独立 |
| `libs/protocol_rust/gh-rpc` | `crates/protocol-rust-gh-rpc` | 保持独立 |

## 3. 发布订阅迁移

### 旧流程

```text
Rust command 修改 state
        │
        ▼
Tauri event → frontend
        │
        ▼
React state / zustand
        │
        ▼
React component re-render
```

### 新流程

```text
L0 Transport 收到字节
        │
        ▼
L1 Protocol 解码
        │
        ▼
L2 EventBus 发布 AppEvent
        │
        ├──► TerminalPage   cx.notify()
        ├──► PlotPipeline   提取数值
        ├──► Logger         写日志
        └──► ToolPlugin     产测判断
```

### 迁移要点

| 旧实现 | 新实现 |
|---|---|
| Tauri event | `EventBus::publish` |
| React useEffect 订阅 | `EventBus::subscribe` + `WeakEntity` |
| zustand store | GPUI `Global` + `SettingsStore` |
| 前端轮询 | EventBus 推送 |
| command 返回值 | AppService 方法返回值 + EventBus 异步事件 |

## 4. 状态管理迁移

| 状态类型 | 旧实现 | 新实现 |
|---|---|---|
| 运行时连接状态 | React state + Tauri command | GPUI `Entity<DeviceManager>` |
| 用户偏好 | localStorage + Tauri fs | `SettingsStore` 持久化 |
| 主题/语言 | React context | GPUI Global + rust-i18n |
| 协议配置 | zustand | `SettingsStore` |
| 临时 UI 状态 | React useState | View model 内部字段 |

## 5. 多语言迁移

| 旧 | 新 |
|---|---|
| `src/locales/en-US/*.json` | `locales/en.yml` |
| `src/locales/zh-CN/*.json` | `locales/zh-CN.yml` |
| `i18next` | `rust-i18n` |
| camelCase key | snake_case key |
| JSON 嵌套 | YAML 扁平命名空间 |

示例转换：

```json
// 旧 common.json
{ "common": { "confirm": "确认" } }
```

```yaml
# 新 en.yml
app:
  common:
    confirm: Confirm
```

## 6. 图标/资产迁移

| 旧 | 新 |
|---|---|
| `public/icon.png` | `assets/icons/app-icon.png` |
| `public/languages.svg` | `IconName::Languages` |
| `public/tauri.svg` / `vite.svg` / `react.svg` | 丢弃 |
| Ant Design Icons | gpui-kit IconName / 自定义 SVG |

## 7. 依赖迁移

| 旧依赖 | 新依赖 | 说明 |
|---|---|---|
| `tauri` | `gpui-kit` | UI 框架 |
| `tauri-plugin-*` | 删除 / 用原生实现 | |
| `@tauri-apps/api` | 删除 | |
| `react` / `react-dom` | 删除 | |
| `antd` | 删除 | 用 gpui-kit |
| `echarts` / `recharts` | `gpui-kit` Chart | 或 Argus 核心 |
| `i18next` | `rust-i18n` | |
| `zustand` | 删除 | 用 GPUI state |
| `react-router-dom` | 删除 | 自定义路由 |

## 8. 迁移阶段 Checklist

### Phase 1：基础骨架
- [ ] 创建新仓库 `janus`
- [ ] 配置 workspace Cargo.toml
- [ ] 创建 `janus-core`（Error、Transport trait、RingBuffer）
- [ ] 创建 `janus-transports` 骨架
- [ ] 创建 `janus-protocols` 骨架
- [ ] 创建 `janus-services` 骨架
- [ ] 创建 `janus-ui` 骨架，能弹出空窗口

### Phase 2：数据通路
- [ ] 实现 SerialTransport
- [ ] 实现 PlainTextProtocol
- [ ] 实现 EventBus
- [ ] 实现 DeviceManager
- [ ] 串口数据能显示在 TerminalPage

### Phase 3：核心页面
- [ ] 连接页（串口/BLE 扫描）
- [ ] 终端页
- [ ] 绘图页（gpui-kit LineChart）
- [ ] 设置页

### Phase 4：协议与工具
- [ ] 迁移 GH3036 / GH3220
- [ ] 迁移 Lua 协议引擎
- [ ] 迁移 OTA 工具
- [ ] 迁移产测工具

### Phase 5：打磨
- [ ] 多语言切换
- [ ] 主题切换
- [ ] 图标与字体
- [ ] CSV 回放
- [ ] 打包与自动更新

## 9. 风险与注意事项

| 风险 | 应对 |
|---|---|
| 旧 Tauri command 逻辑散落在多处 | 逐个 command 文件review，映射到对应 crate |
| React 状态与 Rust state 耦合深 | 先把 state 结构画成表，再拆分 |
| 协议解码直接操作 UI | 必须改为发布事件到 EventBus |
| BLE 平台代码依赖 Tauri | 用 bluest 替代，重新测试 |
| 前端图表配置复杂 | 先在 gpui-kit Chart 上复刻，再优化 |

## 10. 关联文档

- [01-project-setup.md](../specs/01-project-setup.md) 目录布局
- [02-architecture.md](../architecture/02-architecture.md) 整体架构
- [03-transport.md](../architecture/03-transport.md) 传输层
- [04-protocol.md](../architecture/04-protocol.md) 协议层
- [05-services.md](../architecture/05-services.md) 服务层
- [06-ui-framework.md](../architecture/06-ui-framework.md) UI 框架
- [07-icons-assets.md](../specs/07-icons-assets.md) 图标资源
- [08-i18n.md](../specs/08-i18n.md) 多语言
