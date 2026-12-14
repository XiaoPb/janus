# Janus · GPUI Kit 组件审查

基线：`bcbf786`，`crates/janus-ui/src`（75 个 Rust 源文件）。以 `shell.rs::workspace` 的九个实际入口为主，另标出旧原型、测试夹具与非 UI 逻辑。核对 `Cargo.lock`：`gpui-kit`、`gpui-component`、`gpui-base` 均为 0.13.0，GPUI Fast 为 0.1.22。这里的「Kit 自带」指 GPUI Kit 控件，不是 Win32 ComboBox。

## 结论

- 改动前项目里没有直接创建 `Select` / `SelectState` 的生产调用。通信参数确实会弹菜单，但由 Kit `Button + DropdownMenu + PopupMenuItem` 拼成；不是文档里的 `Select`，也不是完全自绘。旧串口入口通过自排目标列表与按钮选端口。
- 四层来源要分开：**Kit 控件**（输入、按钮、弹层等）；**GPUI 基元**（`div`、布局、绘制、焦点、事件、SVG、可访问角色）；**Janus 组合**（Token、卡片、控件配置、菜单封装）；**Janus 专用交互**（窗口壳、标签/会话、协议映射、曲线及收发日志策略）。经由 `gpui_kit` re-export 的基元并不因此变成完整 Kit 组件。
- [GPUI Kit 官方 Select 文档](https://gpui-kit.com/zh-CN/component/select/)与 0.13.0 锁定源码核对：`SelectState` 管候选、已提交值与搜索；`SelectEvent::Confirm` 才确认；`menu_width` / `menu_max_h` 控制弹层宽高；长或动态列表按稳定值恢复选择。多选或特殊触发器看 [Combobox](https://gpui-kit.com/zh-CN/component/combobox/) 并以锁定源码为准；真正的命令仍用按钮/菜单。

## 按实际页面看组件来源

| 模块 | Kit 控件 / GPUI 基元 | Janus 自己做的部分与位置 |
|---|---|---|
| 窗口壳与导航 | `open_window` / Root、GPUI `WindowControlArea`、焦点与角色；标题栏语言和主题是 Kit Button/DropdownMenu，Tooltip 用于按键 | `components/title_bar.rs` 自绘两排标题和固定/实例标签，`components/sidebar.rs` + `state/navigation.rs` 自管外侧栏收起、拖宽、恢复；`shell.rs` 自排圆角工作区与状态栏；`shell/search.rs` 用 Kit Input、`InputState`、Base `FocusTrapElement` 及 GPUI Dialog 角色搭自己的搜索遮罩和焦点/命令执行。不是 Kit Tabs/Sidebar/StatusBar/Command 直用。 |
| 主页 | GPUI `div` 等基础布局；图标通过项目 `Icon` 适配 GPUI SVG | `pages/home.rs` 快捷导航、最近记录、常用功能和响应式快捷卡；不应把入口按钮替换成下拉。 |
| 串口、BLE、TCP、MQTT 入口及参数 | `connect/workspace.rs::landing` 的 Kit 查询 Input、按钮；改动前 `profile_form.rs::Form::menu` 的 Kit Button、DropdownMenu、PopupMenuItem，参数 Input 和 Checkbox 亦为 Kit | `landing` 的设备/代理列表、摘要、响应式参数卡以及 `panel` 的普通/高级弹窗是自排；`profile_form::field/row` 自排同高、标签与草稿；保留模拟设备目标、校验和“选值不连接”。BLE 扫描是带 RSSI/地址与状态的发现列表，不机械改成串口式单选。 |
| 四种会话（收发、录制、GATT 等） | `connect/workspace.rs` 查询/过滤 Input、按钮、收发显示/录制 Checkbox、沿实体锚定的旧选择菜单；输入区与 `connect/live_log.rs` 的 Kit Textarea 和 Base TextareaState | Janus 自管发送历史、自增高、日志选区/自动尾随、缓冲、记录、会话/epoch、收发工具条、过滤遮罩、GATT 分组与交互以及消息/状态。保持“选 TX 对端/QoS 不等于发送、选择 GATT 类型不自动订阅”。 |
| 绘图与 CSV | `plot/workspace.rs` 里有 Kit Button、Input、Checkbox、Switch；`choices.rs` 的 Kit PopupMenu（固定选项）/Popover＋Checkbox（通道多选） | `plot/workspace.rs` 自绘多曲线 Canvas、轴/网格/十字线、缩略轨、视口交互、统计列与偏移；`workspace/{fixed,protocol_source,first_frame,add_chart}.rs` 是数据源/状态/表单组合，`memory/export` 是数据处理和导出。未用 Kit Chart/Plot 直接替换生产绘图。`workspace/choices.rs::Anchored/single/single_in` 自管锚点翻转与单选封装；通道多选使用 Kit Popover＋Checkbox，事务和四路上限由 Janus 保证。 |
| 设备协议 | `pages/protocols.rs` 用 Kit Input、Button；设备/字段通过 `pages/choice.rs` 的 Kit 菜单封装 | 自排映射列表、详情表单、字段单位、日志摘要、确认/只读错误等；解析/协议绑定是业务层，不是控件。 |
| 工具 | `pages/tools.rs` 与子模块有 Kit Button、Input、Checkbox、PopupMenu；`tools/baud.rs` 用 NumberInput | 工具网格、工作区、进度/测量摘要、回放及产测动作、各会话视图由 Janus 组装。导出、重放和选择数据源不是一类事件；支持的动作与 Mock 不能混说。 |
| 设置 | `settings.rs::choice` 仍用 Kit DropdownMenu/PopupMenu；字体、主题材质、日期、语言、终端及连接默认项由该封装接线；`settings.rs` 的常规 Switch/Checkbox、Input、Button/菜单，以及系统文件选择器入口 | `settings/visual.rs` 自排侧栏、卡片 field/rows、三张模式预览、强调色色盘/色相、部分 Switch、步进和材质高级展开；`appearance.rs` / `artwork.rs` 负责数字校验与图像预览、分离的覆盖强度；`shortcuts.rs` 组合快捷键；`sharing.rs` 组合权限提醒。保留实时预览、应用/放弃/显式保存语义。`visual.rs::switch` 与部分页面的 Kit Switch 属两套实现，换前须审运行状态、主题及焦点样式，不能按同名函数认定是同件控件。 |

## 共用/旧代码和后续边界

- `ui/imp.rs::{page_header,card,section_label,kv_row,stat_tile,badge,empty_state,toolbar,divider}` 是 Janus 的无状态布局包装，不是 Kit 同名 `Badge`、`Toolbar`、`DescriptionList` 等组件。`components/app_icon.rs::Icon` 是 Tabler SVG 适配，不是 Kit 图标集。
- `pages/connect.rs::render` / `connect/form.rs::OptionRow` 的 Button/Label 分段是旧演示路径；`pages/terminal.rs` 和 `pages/plot.rs` 还有旧呈现/测试及业务支撑。以 `shell.rs` 连到的 workspace 为生产行为，不把旧构造或 `state/*smoke.rs` 混算成当前 UI。`janus-core`、`janus-transports`、`janus-protocols`、`janus-services`、`janus-tools` 不承担界面组件。
- **优先**：连接配置普通单选 → 真 Select；串口动态端口 → 可搜索真 Select（保留刷新、无口提示和端口信息，稳定值绑定）。其余设置/协议/工具单选及收发区的 QoS/格式可按状态与密度分批升级；不把遍历到的每个 PopupMenu 当成缺陷。
- **保留**：语言/主题快捷菜单、导出/命令菜单、任务按钮、BLE 多维发现列表、绘图的通道多选草稿和 X 偏移、Canvas、日志尾随与帧处理。多选需要能连续选择、不自动执行；一次点击触发动作和下拉选择不是同一种控件。
- **验收区别**：Rust/隐藏窗口用于合同、状态和布局回归；真窗另验证锚定、菜单宽高、焦点/键盘、选择与取消、空态与窄窗可达性。Mock 通过不是串口硬件或网络联机验收。

## 本轮实际替换

| 模块 | 改用 Kit 组件的部分 | 明确保留 |
|---|---|---|
| 串口 | 串口入口使用可搜索 Select（端口、芯片、VID:PID），刷新后按真实标签保持选中；使用 Input、Checkbox、Select 展示完整参数。 | 刷新、连接及错误重试是命令；选择端口不打开连接。 |
| 四种连接 | 串口波特率预设、数据位/停止位/校验/流控/接收分帧；BLE AT 的固定参数和 BLE 写入/通知方式；TCP 重连、接收分帧；MQTT QoS、身份等按实际界面使用 Select、Input、Checkbox。 | BLE 发现列表和 GATT 特征层级；运行中的会话参数是草稿，需要显式应用。系统管理的 MTU/PHY 是状态，不伪装成下拉。 |
| 协议与工具 | 设备/字段的简单单选，产测模拟轮次和离线回放样本复用同一 keyed Select；CRC 的 ASCII/HEX 是两颗即时可见的模式按钮，未改成菜单。 | 记录跳转、导出、执行指令及其他命令菜单。 |
| 设置 | 材质、字体、语言时间、UART 默认等单选改用共享 Select；减少动态效果/高对比使用统一 Kit Switch。 | 三张主题预览、强调色色盘、图片原生选择器、体现在本页的草稿与显式保存。 |
| 绘图 | 图表高度（含新增图表）、回放倍速、协议数据端口的单选复用原生 Select。 | 通道多选使用 Popover + Checkbox 保留草稿和上限；带预览或需要展示禁用原因的轴/颜色菜单暂保留；绘图 Canvas、X 偏移实时调整不变。 |

## 长期实现规则

- 稳定数据用约定值或 ID 绑定，不用过滤后的行号；实体按页面、字段和会话分开，切 Tab、取消或刷新不能写错目标。普通短列表默认不开搜索；可搜索用于串口、字体等适合检索的列表。
- 选择型控件保持菜单宽度跟随触发器，列表项左对齐、右侧清楚标识当前值；列表应限制弹层高度并滚动。纯命令用 Button / DropdownMenu；无副作用地挑值用 Select；独立开关用 Switch、复选用 Checkbox、连续调节可用 Slider，文本和数字应优先评估 Input / NumberInput。
- 若现成组件不能表达特殊交互，只自定义有差异的部分。应用的固定 Tab/设备会话、日志模型、图表绘制、特殊选择事务和动态可用原因分别保留，不人为为同一交互造两套通用组件。

## 默认可编辑与收发工作区

- 四种连接入口打开即显示预填参数，不用先按「连接参数」。不同目标使用各自草稿，恢复默认和发起连接是独立操作；选择或输入不打开传输。BLE 扫描列表保留设备名、地址、信号和状态；可编辑字段随当前设备类型而变。TCP/MQTT 可调端点与参数显示在表单，预设目标列表与表单一同滚动；底部操作留在工作区内可达。
- 已连接参数对话框仍有显式应用；在下拉内 Esc 先关下拉，不应把整个参数草稿意外关闭。串口搜索可预览候选，Esc 恢复先前值，Enter 才确认；刷新不重置仍在列表的目标。
- 发送区的文本/HEX、行尾、显示方式、BLE 写特征/写入/通知、TCP 发送对端及 MQTT 发送/订阅 QoS 使用同一种 Kit Select，按会话隔离。发送历史、订阅/连接动作不伪装成选值。HEX 禁用文本行尾控件，恢复文本时保留原值；只改发送选项，不等于发送数据。

## 本轮复验

- 已以分功能提交合并到 `work/janus-ui-r6`：串口入口 `64f4523`，四类参数 `b703c82`，BLE 方式 `7953463`，协议与工具 `85d606d`，设置 `6b803ce`，绘图 `f759a0b`，入口常显草稿 `7b8ac89`，收发区 `761ee0f`。
- 真窗中文浅色 1024×720、100%：UART / BLE / TCP / MQTT 四类入口直接展示默认参数。分别复现串口搜索 COM7、Esc 恢复原值、Enter 确认、刷新保持 COM7；连接按钮未点。MQTT 滚动后设备列表可见，底栏位置不变。英文深色 880×560、100%：串口参数/终端格式、BLE 写入/通知、TCP 高级参数、MQTT 发布 QoS、设置语言、绘图高度、协议目标、工具轮次采样。TCP 高级参数的尾部帮助可能需滚动，动作栏固定；不把可滚动内容说成全部在首屏。
- 最终代码 `761ee0f`：全工作区 364 项通过、2 项忽略；`cargo fmt`、严格 Clippy、Tabler 资源检查通过；中英文各 78 个隐藏原生 Mock 视图通过。设置及协议键盘冒烟验证 Esc 不改值并恢复焦点、确认切换、Tab 可到下一个控件。串口 HEX 使行尾失效，MQTT 发布 QoS 从 1 改 2 没有发包（截图的 TX 保持不变）。所有连接及收发验收为离线 Mock，不代表已接入实际设备，不代表其他原型章节已全面通过。

