# Janus 在线协议仪表盘工作区设计与实施计划

> 这是 2026-12-29 的设计基线，以下时态和行号均对应调研当时。后续开发以 `63a2ae2` 为起点。当前实现、与原设计的差异和实测结果见[工作区验收记录](dashboard-invalid-native-20261230.md)。[扩展路线图](dashboard-expansion-roadmap.md)单列后续能力。

**状态：待评审，未实施。** 2026-12-29，Windows 本地仓库 `E:\Code\Rust\janus`，`master`，调查基线 `ff1b3268ebb5861e5f7a7acd227bccfa736cfae4`。开始时相对 origin/master 领先 125 个提交，暂存、工作区及未跟踪文件为空，目标路径未占用。调查期间另有产测验收使用同一检出。此文独立于[旧规划](janus-gh3036-parity-dashboard-plan.md)及[产测交付矩阵](gh-factory-delivery-matrix.md)，没有变更其验收结论。

本文用“现有”标记锁定依赖、本地源码或已记录结果，用“建议”标记待实现的接口、数值、交互和验证目标。图中代号、尺寸和数据仅供评审。没有运行 Janus、构建、压测、接入设备或执行发布。实施前重新固定 SHA，复查并发修改，尤其是协议页、绘图和产测接口。

## 1. 建议确认的产品边界

| 决策 | 用户可见结果 | 取舍 |
|---|---|---|
| 独立入口 | 首页、主导航与搜索进入“仪表盘 / Dashboard”。从已连接设备或协议页携带具体来源打开或添加 | 在线只读，连接、绑定协议、命令、采集、录制仍由原页管理。保留协议 Tab 内的小板和 v1，首期不替换 |
| 多板、单活动画布 | 用板名切换、新建、保存、另存、导入、导出。浏览与每次进入编辑都默认收起左右栏，编辑中可各自展开，完成立即隐藏 | 主导航栏保持用户偏好。板选择器承担多板切换，避免同一板同时出现在标题 Tab 和选择器中 |
| 自由调整比例 | 每卡可调位置、宽和高，支持分区、折叠、分区筛选，鼠标与键盘都能操作 | 用 Janus 的 12 栏和半栏精度表达 24 份，纵向独立行距。小屏投影不回写。无自由重叠、无限嵌套和像素锁定 |
| 折线是组件之一 | 所有折线含小趋势最多四线，每线默认独立 Y 轴，可分组或合并。浏览态直接分析，详情在 Plot 打开当前窗口的只读快照 | 共用投影、轴、读数与手势。CSV、离线历史、索引查询、导出和完整分析工作区归 Plot |
| 本地模板 | 无设备也能先打开布局。用户挑选现有连接并核对字段后才显示实时值 | 文件不携带连接权、样本或可执行配置。重连仅失效相应槽，其他来源继续 |

**建议在实施前拍板的三个选择**：① 有最小可读宽度的半栏吸附是否满足“任意占比”，若必须输入连续百分比则先改变几何契约。② 首版“进入绘图”是否接受冻结窗口，持续跟随的 Plot 联动另行评审。③ 工程任务卡在公开版保留不可激活的布局位置，公开导出含工程组件时要求显式移除或取消。原生网格的碰撞差异见 §3.2，建议保持向下推的交互。其余默认值可在 P0 验证后调整。

### 1.1 参考范围

- 飞书[多维表格仪表盘](https://www.feishu.cn/hc/zh-CN/articles/161059314076-使用多维表格仪表盘)把多种组件、数据配置、样式和明细入口放在同一工作区。Janus 的字段取自已解析的在线流，明细交给 Plot。
- [组合布局](https://www.feishu.cn/hc/zh-CN/articles/479472176057-使用仪表盘的组合布局组件)提供组件移入移出、拖动、调整尺寸与容器随内容增长。建议首版选单层纵向分区，区内二维排布，跨区移动后重算高度。暂缓任意嵌套，减少碰撞和焦点歧义。
- [切片器](https://www.feishu.cn/hc/zh-CN/articles/660924361907-使用切片器组件筛选仪表盘数据)提供指定关联对象和组合条件的思路。Janus 先做按源槽和组限定的明细过滤，聚合前生效，不改变解码、参考配对和产测判定。
- 三页直开正文为动态加载，以上按官方搜索索引可见正文交叉核对。没有依据其截图推断网格算法、性能上限或控件尺寸。视觉及操作沿用 Janus。

## 2. 源码核对与复用清单

下文 `U/` 指 `crates/janus-ui/src/`，`P/` 指 `U/pages/plot/`，`Q/` 指 `U/pages/protocols/`，`S/` 指 `crates/janus-services/src/app_service/`。行号对应调查基线，符号用于后续定位。

| 现有证据 | 直接复用 | 需要调整或避免 |
|---|---|---|
| [Route](../../crates/janus-ui/src/pages/mod.rs#L95)、[shell](../../crates/janus-ui/src/shell.rs#L209)、[首页](../../crates/janus-ui/src/pages/home.rs#L163)、[搜索](../../crates/janus-ui/src/shell/search.rs#L107) | `Route::ALL` 现 10 项，`key/icon/title/pinned/is_device`，`Tabs::default`，导航焦点、主栏量宽与搜索按路由枚举 | 在 Protocols 与 Plot 之间增非设备 Dashboard，标题与 pinned 同名。首页优先加到模块捷径组（home.rs:467），复查 163 的快速操作布局，不重复放两个相同入口。更新顺序测试与固定项 |
| [旧 Board](../../crates/janus-ui/src/pages/protocols/dashboard.rs#L16)、[Tab](../../crates/janus-ui/src/pages/protocols/workspace.rs#L224)、[渲染条件](../../crates/janus-ui/src/pages/protocols/workspace.rs#L766) | 每协议 Tab 一个 Board、单 Feed、最多 16 卡、7 种 Kind，8/12/24 span，趋势 128 条，撤销 32 步。`Source` 类型及统计可抽纯函数 | 仅 Commands/Simple 后内联，按顺序排，无二维坐标或高度。候选每页 8、最多 1024、按组看最新记录，稀疏字段会漏。新板不以 Tab 为生命期，不沿用单源失效清整板 |
| [主循环](../../crates/janus-ui/src/lib.rs#L523)、[采样刷新](../../crates/janus-ui/src/lib.rs#L1392)、[队列预算](38-ui-drain-budget.md) | 现有 `drain_event_slice`、`event_refresh.mark_samples/take_due` 和控制事件通知 | 旧 `poll_dashboard` 在 Protocols 的 100 ms 循环。新板接入合并刷新与独立失效检查，不能仅把路由条件改成两个页面 |
| [协议记录与历史](../../crates/janus-services/src/app_service/protocol.rs#L133)、[Feed](../../crates/janus-services/src/app_service/protocol/dashboard.rs#L160)、[StreamBinding](../../crates/janus-services/src/app_service/binding.rs#L11) | 复用 AppService、不可变 `Arc<ProtocolRecord>`、exact 校验、字段读取、断点和错误计数 | `rows()` 只借用记录，`protocol_snapshot` 克隆行，`protocol_next_record` 逐行查找。新增只读批量游标，不能每卡做一次快照。StreamBinding 无独立 schema |
| [模板 v1](../../crates/janus-ui/src/pages/protocols/dashboard_template.rs#L9)、[存储根](../../crates/janus-ui/src/pages/settings.rs#L148) | 严格反序列化、本地 JSON、锁与旧内容比较、同目录临时文件、选择器和异步归属 | 原文件按协议，不能支持同协议多板。抽只读解析与写入基础件，不改 v1 路径或联动其他偏好 |
| [Plot 数据](../../crates/janus-ui/src/pages/plot/memory.rs#L188)、[共享投影](../../crates/janus-ui/src/pages/plot/export.rs#L197)、[画布](../../crates/janus-ui/src/pages/plot/workspace.rs#L3720) | `WindowData`、`YProjection`、`project_windows`、`y_axes_from_bounds` 与 [zoom](../../crates/janus-ui/src/pages/plot/workspace/zoom.rs) 已有明确输入 | `chart_art` 查询 Document/索引，`chart_canvas` 依赖 Pane，`plot_frame/render_chart` 带页面操作。当前可见性多为私有或 `pub(super)`，需要窄接口 |
| [参考配对](../../crates/janus-services/src/app_service/protocol/dashboard/reference.rs#L216)、[任务入口](../../crates/janus-ui/src/pages/protocols/factory_job.rs#L677) | 复用 Pair、任务所有者、只读进度与已发布结果 | 任务启动有工程开关，旧查询本身不能证明权限。不得以加载组件为由扩大可见性 |

**两条易误用的现有路径。** [waveform_action](../../crates/janus-ui/src/pages/protocols/sidebar.rs#L16) 对部分协议会预选其他解析配置并管理草稿。[open_after_binding](../../crates/janus-ui/src/pages/protocols/workspace.rs#L518) 会进入 Capture 及自动 CSV 偏好。新快捷操作只传当次选中的只读来源意图，禁止调用二者、预切协议、打开端点、订阅或写入。

## 3. GPUI 与 Kit 的可行性

按 [workspace](../../Cargo.toml#L30)、[UI 清单](../../crates/janus-ui/Cargo.toml#L17)、[锁文件](../../Cargo.lock#L3303) 及本机 Cargo registry 源码核对。Janus 0.6.10，Rust 2024。`gpui-kit = 1.0.0` 默认 `gpui-pre`，重导出 `gpui 0.3.0`、`gpui-base / gpui-component / gpui-kit-assets 1.0.0`。锁中还含可选 `gpui-fast 0.1.23`，Janus 清单未选择它。`fixture-driver` 和 `frame-timing` 分别映射 Kit driver、profiler。保留 `gpui_kit` 导入和原初始化，避免两套 GPUI 类型、fork 和新布局依赖。

官方资料见 [GPUI](https://www.gpui.rs/)、[Kit 1.0.0](https://docs.rs/gpui-kit/1.0.0/gpui_kit/)、[Component 1.0.0](https://docs.rs/gpui-component/1.0.0/gpui_component/)、[Tokio runtime](https://docs.rs/tokio/latest/tokio/runtime/)。部分精确版本的在线符号页无法访问，以下签名位置由 `$CARGO_HOME/registry/src/<registry>/<crate>-<version>/src/` 核对，最新在线说明不替代锁定源码。

| 用途 | 锁定源码与 API | 设计约束 |
|---|---|---|
| 布局和视口 | GPUI `window.rs:3618` 的 `viewport_size`，`elements/div.rs:1595,1917,4392–4528` 的 `track_scroll/on_children_prepainted/ScrollHandle::{bounds,offset,max_offset,set_offset}` | 固定工具栏，优先由 §3.1 的 Kit 网格定位，手工绝对定位仅作后备。用实测视口与滚动偏移裁剪；首次布局未知只算几何，下一帧更新，不能用屏幕坐标直接吸附 |
| 拖放 | `elements/div.rs:1016–1093,1275,1666` 的 `on_mouse_up_out/on_mouse_move/on_drag_move/on_scroll_wheel/on_drop/on_drag`；`window.rs:6443` 的 `on_mouse_event` | 树到画布用 typed drag/drop。移动/缩放采用按下、预览、松开状态机，窗口监听只在绘制阶段按需注册并校验事件阶段，窗口失焦取消。禁止同时触发卡片移动与图表平移 |
| 绘制 | `elements/canvas.rs:10` 的 `canvas` 分 prepaint/paint；`window.rs:4972,5605` 的 `with_content_mask/paint_path` | 仅路径、热力单元、选框等批绘。标题、焦点、轴文字、按钮保留真实元素。绘制时不访问服务、磁盘或修改布局 |
| 长列表 | Component `tree.rs:15–85` 的 `tree(&Entity<TreeState>,…)`、`TreeItem/TreeEvent`，`table/data_table.rs:101` 的 `DataTable/TableState`；GPUI `elements/uniform_list.rs:22` | P0 测试树的展开、键盘、拖放和主题。若行高/选择行为不符，用展开扁平列表加 `uniform_list`。长表按行虚拟化，异高二维卡片用矩形相交裁剪 |
| 栏与图表选型 | Component `resizable.rs:29,34,42` 的 `h_resizable/v_resizable/resize_handle`、`dock/mod.rs`；`chart/line_chart.rs:26–95` 的 `LineChart` | 分割面板适合一维分栏，Dock 的面板树与可序列化二维碰撞模型差异大。Kit LineChart 有交互和 tooltip，结构是单 x/y accessor、单 y_domain、收集 Vec，缺 Janus 多轴/精确统计契约。优先现有侧栏交互和 Plot 核心 |
| 异步与全屏 | GPUI `app/context.rs:225,649,831` 的 `spawn/spawn_in/background_spawn`，`window.rs:3268,3369,3389,3587,7675` 的 `defer/on_next_frame/request_animation_frame/is_fullscreen/toggle_fullscreen` | GPUI 线程持有 Entity、窗口、AppService 与 UI 状态。后台仅收 Send 的不可变快照或字节，完成后弱引用回主线程校验。动画帧只服务手势和必要动效，禁止空闲持续刷新 |

Tokio 锁定 1.54.2，UI 启用 rt/time/net/sync，现有 [MCP](../../crates/janus-ui/src/mcp_desktop.rs#L675) 和 [BLE](../../crates/janus-services/src/ble_scan.rs#L154) 有专用 runtime。不能假设 GPUI 回调已进入 Tokio。首期不新建 runtime、不在 UI 上 block_on，也不让图表直接发起异步设备操作。后台查询采用每类一个运行任务加一个最新待处理请求，文件保存按板串行，取消和过期回调分开处理。

### 3.1 原生二维 GridLayout 的适用范围

**结论**：优先用 Kit 做每个分区的卡片定位、内容承载与只读堆叠。当前建议的“被碰撞卡只向下移动，空位保留，预览和松开结果一致”需要由 Janus 控制编辑事务。若评审接受就近换位，可改用完整原生编辑，减少自行维护的手势逻辑。两条路径共用一种文档格式，最终只保留一种编辑策略。Dock 仅作为外层工具面板的备选，不参与卡片几何。

核对 [Base 1.0.0](https://docs.rs/gpui-base/1.0.0/gpui_base/) 与本地同版本源码。版本站的 Grid Layout 专页本轮未能读取，具体行为以下表所列锁定源码为准。`B/` 为 `gpui-base-1.0.0/src/grid_layout/`，`C/` 为 `gpui-component-1.0.0/src/`，均相对同一 registry，以下结论没有运行上游测试。

| 核对点 | 现有行为 | 对本项目的影响 |
|---|---|---|
| 入口与样式 | `C/grid_layout.rs:14,39–103` 公开 `gpui_kit::component::grid_layout::grid_layout(id,&state,cx)` 并重导 Base 类型。默认用主题 md 间距、缓动、主色选中环、焦点环、虚线占位、拖动阴影与右下角柄 | 可覆盖 `gap_x/gap_y/transition/dragging_item/selected_item/focused_item/placeholder/resize_handle`。卡片仍走 Janus Panel，关掉默认抬升阴影，预览禁用导致命中滞后的缓动。自管手势时选择与焦点环显式由卡片绘制，避免双环 |
| 状态和数据 | `B/mod.rs:13–15`、`B/state.rs:175–236,282–329`、`B/layout.rs:24–116`。`Entity<GridLayoutState>` 默认 12 列、纵向压紧、允许碰撞推移、可拖可缩放。`GridArea` 有 id、col/row、col_span/row_span、min_span/max_span、locked | 每窗口、板、分区独立 state，先 `cols(24)`、`compaction(None)` 再 `default_areas`。按稳定 ID 关联 `GridItem`。`set_areas` 会归一化并取消内部手势，不发 Change；不能用它来判定导入是否合法，更不能每帧重设 |
| 手势与选择 | `B/grid_layout.rs:225–307,474–555,675–761`。可用 `GridItem::drag_handle_only(true)` 配 `grid_drag_handle(&state,id)` 限制移动起点。角柄独立截获按下，默认命中边长 16；`resize_handle` 仅提供内容。卡外壳按下仍会选中并聚焦网格 | 标题把手不得包住菜单。正文图表、输入、按钮要消费自己处理的按下和快捷键，并保留自身焦点；如需同步选中，用显式选择意图。只读时不构造拖柄。紧凑角柄若要求 24 命中，须自定义外层命中区 |
| 事件与键盘 | `B/state.rs:11–24,368–384,417–506`。从按下快照计算预览，拒绝一步会保留上次有效预览。释放时仅实际变化发 `GridLayoutEvent::Change(Vec<GridArea>)`，选中变化发 `Select(Option<SharedString>)`。编程移动/缩放和键盘也能发 Change。`B/mod.rs:49–64` 绑定方向键、Shift 调尺寸、Tab/Shift+Tab、Esc | 原生策略订阅一次，Select 只改选择；Change 对 ID 集、原版本、编辑权限和几何整批复核，拒绝则用原文档恢复。不能再在 mouse-up 写第二次。Esc 取消，移出网格释放仍可能提交；失焦、跨区、换窗和撤销必须另测 |
| 窄窗 | `B/grid_layout.rs:147–164,385–401` 和 `B/layout.rs:248–271` 的 `reflow(cols)` 在副本按原阅读顺序适配、忽略锁并向上压紧，仍可选择，禁用界面拖动、缩放和键盘移动 | `reflow(1)` 可用于全宽单排。它只做跨度裁剪与压紧，`reflow(12)` 不会把 24 中的 12 自动等比变为 6，不能代替 §5 的最小宽度计算。不得在宽度变化时调用会改原布局的 `set_cols`。部分重排用独立只读投影 state |
| 可见性 | `B/grid_layout.rs:402–453,557–595` 根据展示区域计算行高，总宽多一个水平间隔，子项按相对位置放置并归还右间隔，按提供的 item 遍历渲染 | Kit 负责定位，并不自动虚拟化二维重卡。保留轻量卡壳、完整 areas 和稳定焦点顺序，仅构造可见重内容。画布滚动、分区头及跨区接收仍由外层负责 |

### 3.2 几何等价与碰撞反例

`B/state.rs:42–112` 的 `GridMetrics` 是内部实现。传 Janus **同一内容宽度 W 和同一水平间距 g** 时，原生 24 单位格宽 `c=max(0,(W−23g)/24)`。当 `W>23g`，`c+g=(W+g)/24=p`；起点 `2k` 对应 `k·(W+g)/12`，跨度 `2n` 宽 `2n·p−g=Grid::span(n)`。因此 24 只是半栏坐标的实现，不再定义一套页面栅格。竖向显式设 `gap_y(px(space::SM))` 和 `row_height(rems(px(control::FORM) / window.rem_size()))`，横向设 `gap_x(px(g))`。先保证 rem_size 为正，随窗口字号重算。`row_height` 收 Rems，直接写 32 rem 会破坏尺寸。若 `W≤23g`，单格可为零，拖动度量与相对排布可能不一致，提前进入只读单排。§5 的像素示例仍须使用真实 bounds 和不同 DPI 复核。

**关键差异由源码推演得到**，未作为运行结果。`B/layout.rs:218–245,353–418,446–548` 的移动先做 Push 再 settle；关闭压紧只控制 settle，`Push::away` 在用户拖动时仍先试靠近上方的空格。`prevent_collision(true)` 则拒绝相交，不能实现向下推。

| 输入，均用 (x,y,w,h) | Kit 行为 | §5 期望 |
|---|---|---|
| A=(0,0,12,4)，B=(0,4,12,4)，把 A 拖到 B | 即使 `compaction(None)`，B 可回到 (0,0)，A 在 y=4 | A 在 y=4，B 到 y=8，y=0 留空 |
| A=(0,4,12,4)，上方为空，加载默认规则 | 纵向压紧使 A 上移 | 原位保留，加载不产生编辑 |
| §4.3 横向扩大 A 至 16，B 与 C 未锁 | 缩放路径先向下推，关闭压紧后此向量可一致 | B 到 4，C 到 8。只通过此例不足以证明移动也一致 |
| A=(0,0,8,4)，锁卡 B=(8,0,8,4)，尝试 A→12×6 | 原生缩放可退到 8×6；移动撞锁时可能让移动者避让 | 如支持锁卡，任何触锁操作整体拒绝；未支持时不接受模板擅自启用锁定 |

### 3.3 适配层与决策门槛

1. **首选方案**。`U/pages/dashboard/grid_adapter.rs` 将已校验的 rect 映射为 GridArea，保留 Kit grid_layout 和 GridItem；浏览、只读投影及严格编辑下均设 `draggable(false)`、`resizable(false)`。严格编辑由 Janus 标题、角柄与键盘把意图交给 §5.2 同一纯函数，基于旧布局算预览，在独立覆盖层画轮廓，松开后一次变更 BoardDocument，再用 `set_areas` 同步。预览不热写 Kit state，也不靠捕获 Change 后二次重排。只有提交后的文档可触发撤销和保存。位置不变但宽度变窄时，切换投影副本，不把按当前像素算出的 min_span 写进原 state 触发归一化。
2. **完整原生编辑的条件**。评审明确接受换位、锁卡避让和最后有效预览，且手势、选择、窗口、配色与性能检查通过，再开启 draggable/resizable 和标题专用柄，使用原生 Change 作为单一区内提交入口。`GridMetrics/DragGridItem/drag_to/cancel_drag` 为内部实现，无公开碰撞回调，不能依赖私有预览或修改依赖源码。程序回填只用 `set_areas`，键盘每个实际变化按独立命令处理。
3. **跨区始终单独处理**。原生拖载荷绑定 grid Entity，释放在区外也会触发来源区 end_drag。跨区使用独立的“移入分区”意图或 Janus 自有拖载荷，开始时就确定手势归属。先验证来源和目标修订、容量、落点，再整笔移除和插入；失败两区都不变，成功只记一次历史。不得先在来源区落盘再移动。
4. **保底**。如果 P0 实测 GridItem 的焦点捕获、过渡、可见性或尺寸无法满足要求，仅替换该适配层为 GPUI relative/absolute 排布。无论用哪种方案，字段、授权、模板、冲突、撤销与保存均归 Janus。上游 `B/grid_layout.rs:860–1013` 有拖动、角缩放、Esc、键盘、选择、reflow 用例，可借鉴事件序列；须在 Janus 图表正文、表单和双侧栏场景重做。

## 4. 操作模型与多状态线框

图例：`#` 表示主导航，`L/R` 表示板内数据源栏/属性栏，`v` 为选择器，`...` 为更多菜单，`+` 为添加，`/` 为缩放柄，方括号代表控件。A/B、F0、RPC 等取代实际用户数据。分隔线仅表达布局，文字是交互标注，不能直接复制到产品。

### 4.1 默认浏览与空板

```text
主窗口 1440，主栏折叠，板内 L=0 R=0
+--------------------------------------------------------------------------+
| Janus    [Dashboard]                                      Search    ...  |
+---+----------------------------------------------------------------------+
| # | [Board A v] [ + ]                 [Save] [...] [Pause] [Edit] [Full] |
|   | v Section 1                                          [Filter v]      |
|   | +---------------+ +---------------+ +------------------------------+ |
|   | | A.value     6 | | B.state     6 | | A.channels                12 | |
|   | +---------------+ +---------------+ +------------------------------+ |
|   | +-----------------------------------------+ +----------------------+ |
|   | | A + B    4 traces                    16 | | Table              8 | |
|   | |  Y1 Y3  ......+.................  Y2 Y4 | |                      | |
|   | +-----------------------------------------+ +----------------------+ |
+---+----------------------------------------------------------------------+
| Board A                       source state / counters                    |
+--------------------------------------------------------------------------+

空板，无活动连接                         打开模板，无设备
+---------------------------------+     +---------------------------------+
| [Board v] [+]  [...] [Edit]     |     | [Board v]     [...] [Edit]      |
|                                 |     | +----------+  +---------------+ |
|              [+]                |     | | A    —   |  | B      —      | |
|                                 |     | +----------+  +---------------+ |
+---------------------------------+     +---------------------------------+
|                                 |     | [Bind]                          |
+---------------------------------+     +---------------------------------+
```

- 首次没有板时用内存空板，居中添加图标具备键盘焦点和无障碍名称。显式点添加可进入编辑并打开 L。点击普通“编辑”只显示两个切换按钮，**两栏均不自动打开**。没有设备仍可新建分区、放未绑定卡、导入、保存。空板不显示假数据、调试文字或自动连接提示。
- 顶栏常驻板名、新建、保存、更多、暂停/继续、编辑/完成、全屏；另存、导入、导出归更多，宽裕时可平铺。编辑追加两栏开关、撤销/重做。右端组靠右、以原子操作组换行，先收次要操作，再让板名省略并显示完整 tooltip。左组与至少一个可用操作保留在首行，禁止空白首行。板名、路径及字段原文不翻译。
- 底栏单点显示当前板的源状态、断开/待确认、统计或操作错误，按源展开详情。卡内只留值、单位、缺测符号和必要的操作反馈。点击底栏绑定可打开独立选择对话框，浏览态不展开编辑侧栏。

### 4.2 宽窗编辑与窄窗

```text
编辑，两侧按用户操作展开，三个独立滚动区域
+---------------------------------------------------------------------------+
| [Board v] [+] [L] [R]             [Undo] [Redo] [Save] [...] [Done]       |
+------------------+-------------------------------------+------------------+
| [Search]         | v Section 1                [Filter] | [A + B]    [...] |
| v Connection A   | +---------------------------------+ | [Data] [Style]   |
|   v Protocol     | | :: A + B                    ... | | Trace 1  A.x  v  |
|     v RX route   | |                                 | | Trace 2  B.x  v  |
|       v F0       | |        selected chart           | | Axis     Own  v  |
|         field [+]| |                               / | | Window       v   |
|       > RPC      | +---------------------------------+ | Legend       v   |
| > Connection B   | +---------------+ +---------------+ | X  Y  W  H       |
|                  | | :: A        / | | :: B        / | | [6][8][12][...]  |
+------------------+-------------------------------------+------------------+

窄窗，单抽屉覆盖，保留画布滚动位置        关闭抽屉后，卡片按原阅读顺序重排
+---------------------------------+     +---------------------------------+
| [Board v] [L] [R]        [Done] |     | [Board v] [L] [R]        [Done] |
|                 [Undo] [...]    |     |                 [Undo] [...]    |
| +-------------+.................|     | +-------------+ +-------------+ |
| | Connection  |   covered       |     | | A           | | B           | |
| |   Protocol  |                 |     | +-------------+ +-------------+ |
| |     RX      |                 |     | +-----------------------------+ |
| |      field  |                 |     | | Four-axis chart         [+] | |
| +-------------+.................|     | +-----------------------------+ |
+---------------------------------+     +---------------------------------+
```

- L 采用连接 → 协议 → 实际 RX route → Generic / F0 等功能组 / RPC ID → 类型化字段，搜索按原字段与显示名匹配，展开状态按槽保持。点选或拖入空格新建兼容卡，拖到折线图追加一线，多个兼容类型先选类型。无拖拽等价路径为选中字段、选择组件、确认位置。
- R 只编辑选中对象，未选显示板设置，分区可改标题、排序、条件和折叠。组件可改数据、聚合、窗口、单位、精度、主题色槽、图例、阈值和几何；按类型显示有效控件。选卡只改选择，不强制开栏。输入中的无效值仅留在草稿，Enter/失焦校验，Esc 撤销本字段；无效草稿时阻止静默完成、切板或覆盖。
- 侧栏参考 [session_sidebar.rs](../../crates/janus-ui/src/pages/connect/session_sidebar.rs#L4) 的 192/240/384 最小/默认/最大逻辑宽度和 8 分隔。R 拖动方向反转。中央建议至少留 640（四轴下限加操作余量，按字体实测上调）。若请求展开的栏加分隔后不足，改用单个覆盖抽屉，最后打开者可见，另一请求随宽窗恢复；显式关闭清对应请求。Esc/点遮罩关闭并还焦。抽屉遮挡时采用点击添加，拖出树时先关闭遮罩再以稳定几何预览。退出编辑、换板、重新进入页面清空两侧打开请求。
- 各侧独立 `ScrollHandle`，表单标签不缩、值可收缩，底部动作固定。弹窗/菜单优先获焦。Tab 顺序按顶栏、左树、分区及卡片阅读序、属性、底栏；未展开、不可见和遮挡层不截获键盘。

### 4.3 拖动、缩放与重连

```text
同一分区，坐标半开。A=(0,0,12,4) B=(12,0,12,4) C=(0,4,24,4)
原始                    A 右下拖到 w=16          松开一次提交
+----------+----------+  +--------------.....+    +--------------+------+
| A       /| B        |  | A preview   /:    |    | A            |      |
+----------+----------+  +----------+---.....+    +----------+---+------+
| C                   |  |          | B ghost|    |          | B        |
+---------------------+  +----------+--------+    +----------+----------+
                         | C ghost           |    | C                   |
                         +-------------------+    +---------------------+
                         Esc -> original          Undo -> original

A 断开                    同名重连，epoch 已变      核对协议与字段后确认
+----------+----------+  +----------+----------+  +----------+----------+
| A   —    | B live   |  | A   —    | B live   |  | A new    | B live   |
+----------+----------+  +----------+----------+  +----------+----------+
| A gap    | B live   |  | [Bind]   | B live   |  | A ...|~~ | B live   |
+----------+----------+  +----------+----------+  +----------+----------+
```

拖动仅由标题空白或把手启动，右下角只调尺寸，正文图表手势互斥。B 从 y=0 推到 4，C 从 4 推到 8，不做全局补洞。重新绑定 A 新建序列段，旧图与新值不连线。若处于暂停，冻结画面保留并在底栏立即标识失效；恢复不把旧值当最新值。

### 4.4 图表分析、全屏与分窗

```text
+----------------------------------------------------------------------+
| A + B                     [Box] [Reset] [Focus] [Open in Plot] [...] |
| Y1    Y3         A.x   A.y   B.x   B.y                     Y2     Y4 |
| e+6   e-3  +-------------------------|------------------+            |
|            | ~~~~~~    ..............|.....             |            |
|            | ------   /   selection +|-------------     |            |
|            |     .....               |     A.x  B.x     |            |
|            +-------------------------|------------------+            |
|             t0        [======= overview =======]       t1            |
+----------------------------------------------------------------------+
          current immutable window -> Plot / new snapshot tab
```

单卡聚焦在原窗口用同一组件、同一数据代际放大，返回保留选区和滚动锚。板全屏先结束或取消编辑手势，隐藏板内侧栏、缩减顶栏，保存原窗口全屏状态并核实平台回调，退出只恢复本次改变的状态。Esc 优先关闭菜单/弹窗、取消手势、退出聚焦、退出全屏。**主栏收起与板内收起独立**，不可覆盖用户的 rail 偏好。平台不支持时只提供可用的聚焦动作。

P2 先支持 Plot 快照分窗。P3 若需整板独立窗口，建议一个板一个可编辑所有者，主窗口再打开定位已有窗口；其他窗口可只读。仿 [Plot 分窗](../../crates/janus-ui/src/pages/plot/workspace/detached_view.rs#L34) 共享模型，按 WindowId 保留视口、焦点、布局投影、暂停与玻璃作用域。关闭/接回先取消拖动、解除订阅、回收窗口纹理与焦点，再恢复位置。设备分窗快捷操作交给根窗口路由，不能把设备会话 Tab 改成板 Tab。

## 5. 布局算法与 Janus 视觉规范

### 5.1 单一页面网格

**选择**：保持 [ui::grid](../../crates/janus-ui/src/ui/grid.rs#L5) 的 `Columns::Twelve`。原协议页在其上下文用 24 栏，新独立页没有同样的例外。保存 `tracks=12, subdivisions=2`，`Rect{x,y,w,h}` 横向是同一栏距的二分单位，操作增量为 1/24，偶数起点与跨度严格对齐原网格。只取一次 Janus 主网格间距。Kit 的 `cols(24)` 使用 §3.2 等价坐标，`reflow(1)` 仅显示副本，两者均不改变页面栏制。相较 12 整栏，保留奇数宽度；相较自由像素或嵌套 Dock，能重放碰撞、保证跨屏比例、减少取整漂移。若后续要求 37% 等精确比例，需先讨论连续坐标与对齐取舍，不能宣称 1/24 等于连续自由比例。

1. `W = max(0, pages::workspace_width(app,window) − 2×MD − 已停靠栏及分隔 − 实占滚动条)`。[workspace_width](../../crates/janus-ui/src/pages/mod.rs#L49) 已扣主栏及两侧框各 8+1。按 [shell.rs](../../crates/janus-ui/src/shell.rs#L327) 的 Plot 分支提前返回，自行加一次页面内边距。预布局按公式估算，最终以中心内容 bounds 为准，覆盖式滚动条不重复扣。高度由实测顶栏换行、外框和状态栏剩余空间决定。
2. `g = Grid::new(W,Twelve).gutter()`，1040 以下常规 16，达到后 24，极窄有上限。`p=(W+g)/24`。卡左 `x·p`，右 `(x+w)·p−g`。先算全局边界再按窗口比例对齐像素，最后一格贴右。纵向建议 `row=FORM=32, gap=SM=8`，顶 `y·40`，高 `h·40−8`。分区头另占 FORM，分区内容高度取最大底边。零宽、非有限、负尺寸不进入除法。
3. 例：1440 折叠主栏、无占宽滚动条时 W=1440−56−18−24=1342，g=24，12 份宽 659，两卡加间隔刚好 1342。两侧各 240+8 时 W=846，g=16，12 份宽 415，16 份约 559。880 窗同条件 W=782，开一栏只剩 534，进入抽屉。检查 1039/1040 两侧的最小宽度跳变，不在 render 内来回开关栏。
4. 持久化要求整数 `0≤x<24, 1≤w≤24, x+w≤24, y≥0, h≥1`，加法和乘法检查溢出。预设 6/8/12/16/18/24。最小尺寸取组件下限与实际文字、控件测量最大值，`minW=ceil((minPx+g)/p)`，`minH=ceil((minHeight+8)/40)`。1 份是坐标精度，狭窄时不能塞入不可读卡；预设不足时禁用并允许全宽/聚焦。已有合法布局即使因字体变大暂时不够也能加载。
5. 投影按分区内 `(y,x,id)` 稳定排序。若所有原卡适配，原样显示；否则按阅读序先尝试原跨度，再扩大到容纳内容的 6/8/12/16/18/24 份，当前行放不下时另起一行，必要时全宽单排。全宽仍不足时保留标题和聚焦入口，图表在聚焦态显示完整轴，属性和表格允许内部滚动。**不改原 rect、不写盘、不入 undo**。投影状态下直接拖桌面坐标会产生歧义，默认禁用画布几何拖动，重排本身只读。R 的显式尺寸命令另行针对原桌面坐标校验并提供原比例预览，新增卡附在原板末尾。恢复宽窗验证逐项相同。

### 5.2 可重放的编辑事务

- 分区是有序列表，每卡只属一个分区。折叠只保存折叠偏好，不清样本或几何。支持整区上下移、卡片跨区移动和复制。删除分区先提供移出卡片或明确删除；撤销一次还原分区、顺序和组件。复制分配新 ID，保留槽引用，撤销不复活旧会话授权。
- 按下保存 `window/board/section/widget/revision`、初始 rect、滚动、抓取点和原始排布。跨过 `space::XS` 才开始拖。内容坐标 = 指针窗口坐标 − 视口原点 − 带符号的滚动偏移 − 分区起点。移动按抓取点对齐，缩放按右/下边界加 gap 后四舍五入，恰半格取正方向，夹到合法范围。靠边按帧限速自动滚动并重算坐标，失焦、换板、尺寸基准变化、Esc 或过期回调取消。
- 固定目标 rect，其他卡按原 `(y,x,id)` 依次放置。仅在横纵半开区间都相交时，把当前卡 y 提至相交已放卡的最大底边，重复直到不相交。边缘相接合法，y 严格增加。越界、锁定冲突或配额超限整笔拒绝。首期不允许锁卡时不展示锁定动作。拖动每次从原排布计算，禁止拿上次预览继续推。仅绘制轮廓与被推卡占位，松开复核版本后一次提交前后差异。未变化不入历史，撤销 32 步沿用旧量级，新增编辑清空 redo。
- 选中标题后方向键移动，Shift+方向键调整尺寸，作用域限布局焦点。正文焦点交给图表，输入框内快捷键归输入框。拖放树、点击添加、键盘、属性输入、预设和导入验证共用几何校验。导入重叠直接拒绝并指出分区和卡片，禁止自动推挤篡改文件。

### 5.3 材质、控件和文案

| 层级 | 实现依据与验收点 |
|---|---|
| 窗口 | [材质枚举与解析](../../crates/janus-ui/src/theme/material.rs#L111) 持久顺序为 Solid、Mica、Acrylic、MicaAlt、Glass、Transparent。请求值和最终 provider 分开记录，Windows 原生能力由平台层复核，macOS/Linux 验证实际回退。高对比优先。不能以设置选中状态断言系统材质生效 |
| 根背景 | [shell](../../crates/janus-ui/src/shell.rs#L579) 已有 backdrop → 单份 Cover 壁纸 → workspace_fill → `with_parent(Workspace)` → 路由 `glass.scope`。沿用 [glass_style_at](../../crates/janus-ui/src/pages/settings/artwork.rs#L231)，同窗同坐标。无图、不可见或高对比回原材质。组件额外透明度默认 0%，与背景亮度、壁纸可见和边缘折射强度分开 |
| 板与卡 | 中心不再铺底。分区用标题与间距组织，卡和左右栏用 [ui::card](../../crates/janus-ui/src/ui/imp.rs#L39) 的 Panel，图内用 `glass::fill(t,t.surface,Layer::Chart)`，密集行用 fill/secondary_fill。普通角 4/8，无叠加阴影；[Glass](../../crates/janus-ui/src/theme/glass.rs#L497) 自行取 Panel 至少 20、Dialog 至少 24。已有图时额外透明度从 0 到 100，Glass 的 Panel/Chart/Dialog 填充 alpha 分别 38→16、210→175、220→190，普通有图为 255→82/210/220（8 位，非最终像素）。只改填充，不改整棵子树 opacity |
| 边缘 | 沿用已模糊、混色纹理与实际父层配方，折射为 0 时关闭。每 scope 最多 32 个光学槽，[curved](../../crates/janus-ui/src/theme/glass/curved.rs#L15) 有 64 缓存、16 pending、90 ms 稳定期。拖动时只画轮廓，超预算走现有降级。禁止每卡重建 scope、复制壁纸或读取桌面。独立窗口重建本窗坐标，禁用/关闭清理 |
| 颜色 | 走 [ui_tokens 与同步](../../crates/janus-ui/src/lib.rs#L1041)、[运行时 Tokens](../../crates/janus-ui/src/ui/mod.rs#L278) 及 applied 外观。文字 `ink/ink_muted`，边线 `line/control_border()`，悬停 `surface_hover`，选中 `accent_soft` 加 `accent` 描边，主按钮 `accent/accent_ink`，焦点 `focus_ring()`，反馈 `ok/warn/danger` 同时配图标。曲线取 `chart_colors()/channel_color`，保留轴、位值与热力语义，不整体染成主题色 |
| 控件 | [design](../../crates/janus-ui/src/ui/design.rs#L5) 的 FORM/PLOT=32，ICON_COMPACT=24 仅紧凑图标命中，COMFORTABLE=40 用于搜索，INLINE_ICON=16、NAV_ICON=18。间距 XS/SM/MD/LG/XXL/PAGE=4/8/12/16/24/32。新增业务下限和侧栏宽度用具名布局常量。复用 `regular_button/neutral_button/regular_input`、[choice](../../crates/janus-ui/src/pages/choice.rs#L58) 的 `select/searchable_select`。稳定 ID 绑定窗口、板、卡与字段，构建时捕获下拉填充。同步 Kit 主题需保留字体、字号和 ControlSurfaces 缓存键 |
| 菜单与弹窗 | 顶栏参考 [plot_toolbar](../../crates/janus-ui/src/pages/plot/workspace.rs#L2470) 的分组换行，通用 toolbar 不保证换行。树和列表整行高亮参考 [list_style](../../crates/janus-ui/src/ui/list_style.rs#L125) 与 `full_bleed_row`，不扩大菜单项。绑定/冲突框参考 [csv_dialog](../../crates/janus-ui/src/pages/plot/workspace/csv_dialog.rs#L25) 的 focus_trap、occlude、modal_scrim、Dialog；长正文按 [privacy](../../crates/janus-ui/src/privacy.rs#L284) 独立滚动且溢出常显可拖滚动条，按钮固定 |
| 图标 | [IconId](../../crates/janus-ui/src/components/app_icon.rs#L44) 已有 Add、Save、Export、Pause、Resume、More、Channels。新导航建议引入同版本 Tabler 的布局图标，先核对 [NOTICE](../../assets/icons/tabler/NOTICE.md) 与资源可用性，更新 SVG、[manifest](../../assets/icons/tabler/manifest.json) 与枚举顺序。未确定新图前 P0 原型可用 Density。折叠主导航复用 [原生 tooltip](../../crates/janus-ui/src/components/sidebar.rs#L103)，展开只留文字 |

**文案核对**：[白名单](../specs/ui-copy-whitelist.md#L179) 已覆盖仪表盘、编辑/完成、暂停/继续、撤销、导入导出、统计、参考与只读任务等。拟补齐模块入口与动作，如“添加到仪表盘 / Add to dashboard”“打开仪表盘 / Open dashboard”“数据源 / Sources”“属性 / Properties”“另存为 / Save as”“全屏 / Full screen”“在绘图中打开 / Open in Plot”，以及分区、筛选、重做、冲突解决、绑定失效的必要双语动作。逐项经需求确认再更新外框和对应章节，未确认不显示。`module_dashboard` 同步 [中文](../../locales/zh-CN.yml) 与 [英文](../../locales/en.yml)。状态存枚举、参数和错误类别，渲染时翻译；用户板名、设备名、字段、路径、协议原单位原样。中→英→中时已打开的菜单、弹窗、底栏、图例和分窗即时重排。

## 6. 数据所有权与更新路径

```mermaid
flowchart TD
    已有会话 --> AppService
    AppService --> 协议历史
    AppService --> 采集与CSV
    AppService --> 现有任务所有者
    协议历史 --> 已校验的只读游标
    显式来源选择 --> 已校验的只读游标
    已校验的只读游标 --> BoardDataHub
    BoardDataHub --> 有界类型化列
    有界类型化列 --> 可见卡片查询
    本地布局v2 --> 板模型
    板模型 --> 可见卡片查询
    可见卡片查询 --> 不可变视图快照
    不可变视图快照 --> 仪表盘卡片
    不可变视图快照 --> Plot快照标签
    仪表盘卡片 --> 共享图表渲染
    Plot快照标签 --> 共享图表渲染
    现有任务所有者 --> 只读任务快照
    只读任务快照 --> 仪表盘卡片
```

图中的服务→板为单向读取。仅图形类卡片调用共享绘图，任务与表格走独立只读视图。模板只提供逻辑查询，无法据此创建 Feed。现有配对与任务只读适配器可以复用服务游标和精确校验，不经由降低分辨率的图表点反推结果。

### 6.1 对象与生命期（建议）

| 对象 | 唯一持有者与内容 | 失效条件 |
|---|---|---|
| `BoardDocument` | 根工作区按 BoardId 存名称、源槽、分区、组件和修订。板库可只加载清单，打开后解码 | 关闭释放草稿前处理 dirty；切换板不触发设备操作 |
| `BoardViewState` | 每窗口、每板的编辑状态、侧栏、选中、滚动、暂停快照及每卡图表视口 | 关闭窗口释放。板修订改变时按稳定 ID 保留仍兼容的视图，不以数组索引寻址 |
| `SlotBinding` | 仅内存。`(board_id,slot_id,bind_revision) → (SessionKey,StreamBinding,RX route,shape)` | 断开、epoch、generation、协议/路由、功能 revision 或必要字段类型改变，取消旧请求、清该槽实时值并等待确认 |
| `BoardDataHub` | JanusApp 级一个，按 exact 来源去重，持有游标、数据水位、列块、引用者集合和预算；分组在源下复用 | 最后引用释放时回收。无可见视图的非活动板释放热缓存，保留逻辑布局；切回先复验同进程绑定，明确历史缺口。分窗或暂停仍属活跃引用 |
| `WidgetQuery / ViewSnapshot` | 查询按来源及代际、组、字段、过滤器、范围和聚合去重。不可变快照携带截止水位、缺测与精度信息 | 结果仅回写匹配 window、board、widget、bind revision、query revision、request ID 的接收者。数据水位只前进；新帧到达不使进行中同查询永远过期 |

[SessionKey](../../crates/janus-core/src/source.rs#L5) 为 session_id+epoch；`StreamBinding` 实际字段 device_id、transport、generation、[ProtocolDescriptor](../../crates/janus-protocols/src/codec.rs#L6)（含 id/version），具备 Eq，勿默认可 Hash。可先用小规模有界键表，或用可哈希字段索引桶再核对完整 binding。`shape` 是拟新增的兼容信息，包含声明的 schema 标识/版本（可缺）、组与字段类型、索引、单位和可用的掩码。动态字段只校验被用到的子集，不能因某帧暂缺或新增无关列重置全板。协议静态版本、运行期 GH revision、模板版本分开处理。

### 6.2 发现、绑定与重连

1. 从 [protocol_bindings](../../crates/janus-services/src/app_service/protocol.rs#L656) 枚举已打开且有可读解析结果的流，校验 `live_session(Open)`、`stream_binding` 与 `protocol_route`。其返回实际 `raw_channel(Direction::Rx)`，不能任意构造 RX/TX 选项。支持范围按实际能力覆盖 UART、TCP/UDP、BLE、RTT 等；TCP 对端、BLE 特征、RTT 通道在实际 route 和会话中区分。raw 无字段时只允许导航。MQTT 需另核对具体 topic 的解析路径，未接入前不声称支持，也不自动订阅。
2. 字段树合并声明和有界历史曾见键，按 `Generic / Rpc(Option<u8>) / Gh{function,revision}` 隔离。RPC 缺 ID 与 ID=0 不等价，F0 与相同字段名的其他功能独立。保留 Signal/Text/Metadata、Frame、DeviceTime、Slot、Flag、Algorithm、Agc 的类型和索引；不按显示文字解析字段。限制目录键数量及字符串长度，达到上限显示可处理的截断反馈，现有选中键不能被静默替换。
3. 从首页、模板导入、重启进入均未绑定。用户点连接页快捷操作时捕获实际 tab、session、binding、route 与目标板，弹出候选选择，确认时再校验。只“打开”不改板。已选字段的“添加”确认后一次写入组件与临时绑定，目标不存在或已换代时原板不变。同名多连接按实际可区分的标识列出，唯一候选也不跨启动自动确认。
4. 同槽缺少个别动态字段时已有卡可继续工作，缺项显示 —。类型或必要单位冲突需显式重新映射，禁止按名称近似替换。重连后即使设备名相同也需重选；同一 GH 功能 revision 改变仅让对应组和依赖它的比较失效。新绑定切断旧段，清旧任务 Run 和配对样本，拒绝晚到结果。撤销恢复逻辑引用时重新校验。
5. 帧缺测、等待首帧、有效期超时、断开、来源歧义、游标溢出、后台查询中、解析错误分别编码。过期按主机单调时间及用户给定有效期判断，未配置不凭空假定采样周期。无新事件时按最近过期时刻唤醒；暂停也须报告断开/过期。错误不覆盖其他槽或伪造 0。

### 6.3 批量读取与时间

- [History](../../crates/janus-services/src/app_service/protocol.rs#L217) 每 binding 最多 256 行及估算 1 MiB，100 Hz 单帧记录最多约 2.56 秒，文本可能更短。现有 Feed 内部共享 Arc，暂停会停止自身游标更新。建议在 `S/protocol/dashboard.rs` 增只读批次接口或提取共用游标，保留旧 API。输入 exact 身份、上一水位、行与字节限额，输出 `first_available, through, high_water, errors, evicted_before, rows: Vec<Arc<ProtocolRecord>>` 及主机时间映射。以实际扫描过的最后序号推进 through，含过滤掉的其他 route，禁止按整段 high_water 跳过未处理部分。
- 首次附着记录初始水位与已有淘汰基线，允许回填当前保留区，历史已淘汰不算新丢失。之后丢失按游标与保留区间差额仅记一次，区分全流未读取数和确知的目标组缺口。错误计数变化或缺口切段。旧 `Feed::points` 的 RPC wrapping frame_cnt、GH discontinuity、缺值前后断线需跨批继承。其他组/路由穿插不是缺帧。按 exact 源每条 seq 只投影一次，单次提取该源被请求的字段并保留类型，不为每个字段重复遍历整窗。
- [ProtocolRecord.time_ms](../../crates/janus-services/src/app_service/protocol.rs#L141) 相对各自连接，允许重复。沿用 [reference Cursor](../../crates/janus-services/src/app_service/protocol/dashboard/reference.rs#L153) 的 `stream.started.checked_add(Duration::from_millis(time_ms))`。板使用共同 Instant 原点，早于原点的回填用有符号差，转 i64 纳秒前检查范围，时间精度仍为毫秒。相同 X 用源内 seq 稳定保序，跨源展示并列按 slot_id、seq 打破平局。不能把两个连接的相对零点直接对齐、强增 1 ns 或用 RPC 设备时间替代主机时钟。此口径不证明硬件同步。绝对日历显示遵循 `janus_core::time`，相对间隔不做时区转换。
- 每条线各有自己的时间序列。例如 A 在 0、10、20 ms，B 在 5、15 ms。B 的到达不会给 A 插空行；A 在 10 ms 的本组帧若缺字段，10 ms 必须有缺测且 0 与 20 不连。默认不插值、不前填。联动光标按各自原始 X 查最近样本，标出实际时差，超容忍或落在断段内返回缺测。跨设备差值只通过显式参考配对。

### 6.4 调度、暂停与预算

- 沿用可靠 FIFO、2 ms/512 协作片和 16 ms 样本合并。取数与绘制分离，服务既有事件处理后只标记脏源/水位，在合并点做有界批量交接。首期建议每轮合计 128 行或 0.5 ms CPU 预算，按源轮转，未完走独立续跑并让出 UI，不侵占 ACK、任务、信任复验或原 FIFO 顺序。P0 必测仅文本、全缺测和无图形事件路径能否触发；若不能，在协议记录提交处补轻量脏标记与合并唤醒，不能靠画面刷新发现数据。
- 只对可见矩形加一行预取执行投影，分区折叠、视口外和暂停组件不构建路径。脏源最多每 16 ms 合并一次，重图可每隔一次更新（约 32–33 ms），控制事件和编辑反馈即时。数据缓存键不含语言/主题，绘制键另加窗口、尺寸、缩放、颜色、字体、语言、可见线和轴配置。滚动进入可见区用当前水位补图，禁止把历史逐帧回放。
- 暂停以同一发布代际冻结当前视图依赖的不可变列块和截止水位，含滚动后要看的卡，允许查看冻结数据、改变视口；新加未捕获字段保持缺测到恢复。Hub 持续有界写入，不对共享 Feed 调 `set_paused(true)`。恢复丢弃冻结引用，仅从最新一致窗口构图一次。关闭、断开、错误、设置仍通知。暂停、滤波和筛选均不改变 RX、记录、CSV 或任务。
- 建议首轮预算为每源 4096 条或 8 MiB 已选类型化列块（先到为准），应用内合计 64 MiB 数据预算，计入冻结、快照、待处理批与原始字符串，同一共享块只计一次；额外图元和 GPU 开销单测。100 Hz × 32 列，4096×32×8 仅数值约 1 MiB/源，尚不含缺测、时间、类型和分配。建议默认 10 秒，4096 条在此速率最多 40.96 秒。先淘汰未引用旧块与派生缓存，再缩短可用历史并标明范围；不能容纳新增冻结/详情时拒绝该操作并保留原视图。以上是待压测调整的资源目标，不能承诺进程 RSS 上限或任意协议速率零丢。

## 7. 组件目录与统计语义

尺寸用“建议默认 w×h / 最小可读宽度逻辑像素”表示，h 为行数。属于 P0 原型参数，字体和语言实测优先；宽度不足按 §5 投影。公共属性为稳定 ID、可选标题、字段和来源、跨度和高度、显示精度、语义色槽。无意义的属性不显示。

| 组件与阶段 | 映射与数据 | 首选尺寸 | 属性、边界与验收 |
|---|---|---|---|
| 最新值、文本 P1 | Latest + 有类型的 Value | 6×3 / 160 | 最新一帧、单位、精度，文本截断可查看原值，AGC 两字保持原型。最后一帧缺值不捡更早值 |
| 统计 P1 | Stats、[summarize](../../crates/janus-ui/src/pages/protocols/dashboard.rs#L442) | 8×4 / 240 | 最近 N 条或时长、有效数、min/max/mean/stddev/count/diff。与原版同窗对照 |
| 状态灯、位域 P3 | 新状态映射 + Bits | 6×3 / 192 | 布尔或枚举、位索引、阈值、反相、图标和原值。负数按声明位宽，未知不亮绿，不能把任意浮点当位模式 |
| 观测范围 P3 | Gauge | 6×4 / 192 | 观测窗 min/max、最新值和常量情况。可选手动上下界需有限且递增，超界保留实际值。无额定或合格暗示 |
| 趋势、波形 P2 | Trend 升级成同一个 TraceChart 的紧凑/完整样式 | 12×7 / 见 §8 | 一至四线、各自 Y 或分组、窗口、图例、可见性。小图放大后仍用同快照和视口，不另写火花线渲染器 |
| 热力图 P3 | Heatmap | 12×6 / 320 | 仅可识别的数值通道族，索引、掩码、量程、颜色映射；空通道保留位置，缺测独立编码，不插值 |
| 数据表 P3 | Table | 12×6 / 320 | 选列、最新 N 行、列宽、单位、时间和精确原值。单源按组 seq，多源纵向带源列稳定排序，不假定同一行同步采样 |
| 参考比较 P3 | 服务 Pair 与 [Comparison](../../crates/janus-tools/src/factory/reference.rs#L245) | 12×5 / 352 | 两条具体来源、同单位、最大配对间隔与有效期。值、时差、DUT−参考或未配对。禁止输出 PASS/FAIL |
| 只读任务、事件、结果 P3 工程 | [任务查询](../../crates/janus-services/src/app_service/factory_jobs.rs#L302) 和 [参考页](../../crates/janus-ui/src/pages/protocols/reference.rs#L338) 的既有进度与矩阵 | 12×7 / 384 | 按 owner/session/binding/route/run 匹配，只读真实步骤、事件和已发布结果。未发布不推断，MCU 没有波形不判失败 |
| 后续评审 | 柱状、散点、直方、滤波、日志与告警 | 待定 | 先定义分类、异步配对、箱宽、滤波延迟、去重和告警确认口径。保持原始值，不引入脚本或设备写动作 |

**统计约定。** 先选源、组和过滤条件，再取窗口。时间范围左闭右开，最近 N 按对应组行数包含缺测；有效数只计参与运算的有限值，另保留记录数。均值及总体标准差沿用缩放 Welford，空集合返回缺测，单值标准差 0。建议 `diff` 明确为窗口末行减首行，少于两行或任一端缺测则缺测；极差另命名 `max−min`，不改变 Plot 现有 Diff。溢出或非有限结果标无效。位域、u64 原值和文本不能先转 f64，转绘图近似值后精确读数仍查原始记录。

**分区过滤。** 建议用 `{slot,group,key,op,typed_value,targets}` 白名单（等值、集合、有限数值区间），组件必须声明相同来源与组才能被关联。多条件取交集，未关联的其他线不受影响。过滤导致的时间缺口断线，缺测与不满足条件分开计数。折叠、筛选和显示时间窗不改服务订阅。首版不跨源做隐式 join，不给任务和参考卡套筛选。动态筛选值默认只在视图，明确保存为布局条件时仅允许非敏感数值或枚举。

**工程隔离。** [factory-engineering](../../crates/janus-ui/Cargo.toml#L8) 默认关闭。新工程卡须同时满足编译特性、当前模式与实际 owner 匹配，仅读最小结果快照，无开始、继续、停止、写入或授权接口。RPC 进度用实际选中 `planned_steps()`，MPT 用实际计划步骤。公开版遇已知工程类型仅保留结构化禁用位置，不查询任务、不透传未知 JSON；不理解的类型拒绝。参考配对沿用附着后数据，最近 DUT 对最近参考，缺测也参与最近选择，等距取较新主机时间再较新 ordinal，晚到参考可更新显示。未配对、超时、单位不符、换代均无差值。该卡不能给产测计算提供输入。

## 8. 共享绘图与 Plot 交接

### 8.1 抽取顺序

1. **先锁定现有行为。** 对 [memory](../../crates/janus-ui/src/pages/plot/memory.rs#L1170) 的 Chart、[export](../../crates/janus-ui/src/pages/plot/export.rs#L148) 的轴与路径、[workspace](../../crates/janus-ui/src/pages/plot/workspace.rs#L3969) 的手势建立特征测试。保留 CSV、索引、设备、函数图各自获取数据的方式。新建建议 `pages/plot/chart_core.rs`，由 `plot.rs` 仅向 crate 暴露必要类型。把公共计算从私有工作区移入共同模块或窄封装，不把 Document 和整个 Pane 改成公共对象。
2. **数据适配。** 建议输入 `ChartSpec + TimeRange + Vec<TraceWindow> + ViewState + Metrics`，输出 `ChartScene`（路径、轴刻度、图例与读数布局）和手势产生的 `ChartIntent`。每线有独立 trace_id、局部唯一 col、原始带类型块、精确 bounds/stats、带 gap 的显示点。`PlotSource` 是无 I/O 的内存读取边界，`Dataset.x` 为共用 X；异步多源直接提供独立的 WindowData，不能把其他设备帧填成 None。索引 CSV 仍在原后台做精确查询，pending/error 不伪装成空窗。
3. **共享计算与绘制。** `project_windows` 接受每线独立坐标并使用精确 stats，`y_axes_from_bounds` 由相同区间及同一轴映射生成刻度。保留 PNG 路径。抽出 `chart_art` 中纯绘制、`scale_labels/y_tick_label/y_scale_exponent`、图例布局、悬浮读数和选区层，使用相同 YProjection、刻度线和网格位置。两种宿主只提供数据和意图处理，不复制 `render_chart`、CSV 工具栏、GH 专用控件或底部分析表。
4. **交互解耦。** 复用 [zoom::target/hit_overview](../../crates/janus-ui/src/pages/plot/workspace/zoom.rs#L14)，从 `chart_canvas` 提取纯状态转换，Plot 适配现有 Document 历史，板按 WindowId+BoardId+WidgetId+图表代际存独立句柄与状态。现有 Pane 的 6 个焦点槽不能索引 12 张卡。移除卡或切窗后晚到手势无效。
5. **双宿主对拍。** 同一批原始数据、范围、DPI 和主题下比对路径断段、轴范围、五刻度、最近点、选择统计和视口历史。先让 Plot 用新接口且原测试通过，再接板。对照有差异时先停留在 Plot 适配阶段。

### 8.2 折线交互契约

| 维度 | 规则 |
|---|---|
| 数量与轴 | [MAX_TRACES](../../crates/janus-ui/src/pages/plot/memory.rs#L5) 为 4。含隐藏线总数也不超过 4，添加、复制、拖入、导入都拒绝第 5 条，不能依赖构造器 take 截断。默认 `shared=false, fixed=None, y_group=None`。按线分组或全共享，切回独立清除冲突模式。合并先核对量纲，单位不明需显式确认，不自动换算。现有全图 fixed 会合轴，首期不承诺分组独立固定量程 |
| 宽度 | [y_gutters](../../crates/janus-ui/src/pages/plot/workspace.rs#L5032) 按可见轴左右交替，每轴 `FORM+XXL=56`，四轴两侧各 112。建议宽度下限 `max(标题实测, 2×MD + 轴占宽 + 240 有效绘图区)`，四轴至少 488，字体变大上调。隐藏线后重算。846 宽画布中 12 份 415 不够，优先扩至 16 份或全宽，不静默合轴 |
| 读数与图例 | 十字线、双游标、图例点击显隐，按各线原始样本取值和实际时间。保留有效数字、单位、符号、科学计数公共指数和缺测。现有 [chart_readout_background](../../crates/janus-ui/src/pages/plot/workspace.rs#L3957) 是 surface 160/255 的读数底。新增图例透明/半透明选项，默认半透明，只改底填充。高对比强制可读底。长名省略可悬停，图例避开轴和指数，窄时换行或移到图外 |
| 鼠标与键盘 | 普通滚轮归工作区，Ctrl/Cmd+滚轮以光标缩 X，加 Shift 缩 Y，X 连续滚轮按原 250 ms 合并。正文拖移，Shift 拖选，框选模式拖拽按时间范围放大，双击重置，Esc 取消。缩略轴拖动只预览，释放后一次提交。图内 Ctrl/Cmd+Z 归图表，标题焦点归板。选择端点与统计半开区间用现有转换统一覆盖右端 |
| 跟随与精度 | 默认跟随最新，用户平移/缩放后固定所见时间窗，显式回到最新。历史被淘汰时提示可用范围，禁止静默替换选区。按有效绘图区分桶取首、极小、极大、末并按原序去重，断点不能跨桶连线。多断段时在预算内保留缺口，必要时让桶留白。hover、选择、统计与快照均查原始列，不用包络点 |
| 性能 | 各卡按查询共享列与范围统计，绘制缓存按几何和样式区分。光标移动只重算命中与覆盖层，数据不变时不重扫整窗。视口拖动可预览较低密度路径，松开做精确统计并核验请求代际 |

### 8.3 进入 Plot 的明确语义

- 点击时固定**实际在看的**快照、水位、各线原始 X/值/缺口、单位、轴组、颜色、选区和当前范围。若暂停取冻结代际。保留覆盖窗口的不可变块并计入预算，无数据或预算不足时保留原板和已有 Plot。关闭原板或设备断开后仍可分析这份历史，不能把标题显示为实时连接。
- 建议新增 `DashboardSnapshot` 专属只读数据源与可变分析视口。参考 [functions](../../crates/janus-ui/src/pages/plot/workspace/functions.rs#L297) 的 checked ID 分配，与现有 tab 共用唯一序列但用独立集合和容量。接入 `all_tabs/tab_title/tab_status/select_tab/close_tab`、搜索、关闭回退和 [pane](../../crates/janus-ui/src/pages/plot/workspace/pane.rs#L23) 的分窗定位。先在 `current/document/current_mut` 前分发快照来源，禁用无意义的文件重载、设备暂停、原路径和写操作。不得占 CSV 文件配额或向 MCP 暴露设备目标。
- [start_live](../../crates/janus-ui/src/pages/plot/workspace.rs#L2241) 使用模拟采样；[open_protocol_plot](../../crates/janus-ui/src/pages/plot/workspace/hardware.rs#L527) 会替换现有实时状态；`open_device_wave_window` 按单 binding 打开。三者均不能直接承载多源快照。后续若要在 Plot 持续跟随，需另做同一 Hub 的只读订阅和窗口回收测试。

## 9. 本地布局模板 v2

### 9.1 文件组织与数据示意

建议在 `Preferences::dashboard_layout_root()` 的现有配置根下新增 `dashboards/v2/<board_uuid>.json`，文件名只取经过验证的 UUID。保留平台便携和用户目录规则。扫描固定目录下的受限文件生成板列表，不依赖第二份可损坏索引，名称允许重复，用短 ID 在冲突选择器区分。内存夹具不写盘。锁文件已有 `uuid 1.29.3` 传递依赖，UI 未直接声明；建议只在确需生成 v4 时显式声明并复核锁与三端许可清单，不自己拼伪随机 ID。

以下是一个合法候选形状，所有字段为设计示意。板内 ID 为局部稳定键，引用范围限本板，另存时仅板 UUID 必须变化。数值为几何和配置，没有运行期记录。

```json
{
  "version": 2,
  "board_id": "3fb9eedc-50a2-40c9-aeb3-49d480ef0ce3",
  "name": "Bench A",
  "grid": { "tracks": 12, "subdivisions": 2, "row_unit": "regular" },
  "slots": [
    { "id": "s1", "label": "A", "protocol": "justfloat", "protocol_version": null, "schema": null }
  ],
  "sections": [
    { "id": "g1", "title": "A", "collapsed": false, "filters": [] }
  ],
  "widgets": [
    {
      "id": "w1", "section": "g1", "kind": "trace",
      "rect": { "x": 0, "y": 0, "w": 16, "h": 7 },
      "series": [
        { "id": "t1", "slot": "s1", "group": { "kind": "generic" },
          "field": { "kind": "signal", "key": "CH1" },
          "unit": null, "y_group": null, "color_slot": 0 }
      ],
      "options": { "window_ms": 10000, "legend": "translucent", "shared_y": false }
    }
  ]
}
```

- `protocol` 存服务真实 ID，示意名称不能当内置映射。未知版本或 schema 用 null 表示待核验，不能当通配符自动匹配。RPC 存可空 ID，GH 存功能号和可移植的字段描述，无运行期 revision。字段名不重写大小写。标题未指定时按语言和字段自动生成，不保存翻译结果。卡片类型区分 series、表列、位域、比较双方和任务显示选项，以带标签联合类型校验。
- 只存用户填写的逻辑别名、必要功能与字段、布局、主题颜色索引和显示配置。禁止存原始帧、采样值、端点、绝对路径、真实 route、凭据、证书、令牌、设备 ID、epoch、generation、Run ID、权限、命令、脚本、远程 URL 或未验证的扩展对象。默认别名不从连接名复制。用户自由文本可能含敏感信息，导出前提供字段清单复核，对明显凭据、路径和控制字符拒绝并指明字段；不能保证自动发现所有秘密。

### 9.2 生命周期与冲突处理

| 动作 | 事务约束与失败结果 |
|---|---|
| 新建、切板、打开 | 新建分配 UUID，首次保存创建文件。后台读取有界字节至候选模型，全量校验成功才替换。切换先处理未保存内容；打开已有布局先显示无绑定位置。文件解码失败保持当前板和损坏原件 |
| 保存、自动保存 | 建议对已命名本地板在一次提交后 750 ms 防抖，显式保存立即排队。鼠标预览、暂停、hover、临时筛选、语言和自适应重排不触发。按板串行，写入前持有协作锁并复核旧字节；较早修订成功只推进对应基线，不能清新 dirty。失败保留内存和脏标记，提供重试、重新加载或另存 |
| 原子提交 | 复用 [Persistence::save](../../crates/janus-ui/src/pages/protocols/dashboard_template.rs#L211) 思路。目录及目标必须为受支持的本地文件，检查规范路径、链接逃逸和文件类型。锁内在同目录 NamedTempFile 写完、flush/sync_all，再核对原目标、临时文件身份与修订，替换已有或 persist_noclobber 创建。明确协作锁不能杜绝外部不守锁进程最后瞬间竞争，平台冲突宁可失败。关闭前等待保存结果或明确保留/放弃，不阻塞 GPUI |
| 另存、导入、导出 | 另存生成新 UUID，不改原板。导入仅按版本读白名单，默认作为新板，外部 UUID 不能授权覆盖同名本地文件。导出到用户选择的本地 JSON，只输出 v2 模型，不改当前存储路径与脏状态。文件对话框取消无副作用，覆盖须明确选择，禁止自动回写外部模板 |
| v1 迁移 | [v1](../../crates/janus-ui/src/pages/protocols/dashboard_template.rs#L70) 是 `version,protocol,cards[{stream,source,kind,span}]`，64 KiB、16 卡，内部可空，外部模板非空。复用或提取 parse_layout 结构校验，不用需当前 choices 全匹配的 decode_layout。创建一个未绑定槽、一分区，按原顺序顺排 8/12/24，余宽不足换行，y 累加该行最大高度。7 种类型按 §7 映射，Trend 保留最近 128 条语义，动态 revision 留待绑定。另存 v2 成功前后都保留 v1 原件。旧版不读 v2，不承诺反向无损导出 |

**建议导入资源上限**：先按实测样本验证 512 KiB、16 槽、32 分区、64 卡、每分区底边 4096 行、每图 4 线、每表 64 列、每组 16 条简单过滤、名称 256 UTF-8 字节。它们是 v2 防御预算建议，不是旧版既有兼容性承诺。用上限加一读取，拒绝重复键/ID、未知字段/类型/版本、悬挂或越板引用、负数/溢出、非法范围、重叠、非有限数、无效位索引、非法轴组、无效路径和超深结构。构建新模型后再做全局检查，失败不部分应用、不清原板、不回写“修复”文件。无权限或旧平台遇新版仅报不支持并保留原件。

## 10. 分期实施清单

以下均为后续任务。`D/` 指拟新增 `U/pages/dashboard/`，入口为 `U/pages/dashboard.rs`。文件名相对 §2 的路径约定，花括号列举同目录文件。S 约 1–2 文件、M 约 3–5 文件；跨模块任务先写对应的失败契约，再在同一工作单元完成接线和复测。编号为评审顺序，同阶段共享文件串行处理。各阶段只在用户确认后启动，实际改动前重新核对范围。旧版可运行入口一直保留，未完成功能不暴露可点击的空动作。

```mermaid
flowchart TD
    P0_入口与原生网格验证 --> P1_几何与手势
    P0_入口与原生网格验证 --> P1_只读游标
    P1_几何与手势 --> P1_双源卡片
    P1_只读游标 --> P1_双源卡片
    P1_双源卡片 --> P1_本地布局
    P1_本地布局 --> P2_Plot等价回归
    P2_Plot等价回归 --> P2_交互折线
    P2_交互折线 --> P2_Plot快照
    P2_Plot快照 --> P3_组件与分窗
    P3_组件与分窗 --> P3_性能与复审
```

### P0　入口、风险验证与原型

| 任务 | 依赖 | 候选文件与目的 | 可验收结果 |
|---|---|---|---|
| 0.1 M | 无 | `U/components/app_icon.rs`、`assets/icons/tabler/{manifest.json,outline/layout-dashboard.svg}`（资源名待核实）、`docs/specs/ui-copy-whitelist.md`。核图标来源与动作词表 | 图标清单有序一致，未批准词不渲染，复用旧动作 |
| 0.2 M | 0.1 | `U/pages/{mod.rs,dashboard.rs}`、`U/shell.rs`、`locales/{zh-CN.yml,en.yml}`。非设备路由、空板、底栏 | 两种语言可进入退出，无设备/文件 Tab、扫描、自动绑定或录制。Route 内置断言一起更新 |
| 0.3 M | 0.2 | `U/pages/home.rs`、`U/shell/search.rs`、`U/components/sidebar.rs`、`crates/janus-ui/tests/ui_contracts.rs`、`U/state/keyboard_smoke.rs`。入口和独立契约 | 11 项顺序、折叠悬停、键盘、搜索和首页均到同一路由，设置固定项与旧最近使用正常 |
| 0.4 M | 0.3 | `U/pages/dashboard.rs`、`D/{view,toolbar,panels,fixtures}.rs`。按 §4 做明确 Mock/离屏原型，验证树、主题和宽度测量 | 空板、双栏、窄窗、弹窗和聚焦均可操作；浏览和每次编辑初始双收起，退出后无隐形点击层 |
| 0.5 M | 0.4 | `D/{fixtures,tests}.rs`、`S/protocol/dashboard.rs`、`P/workspace.rs`。只加测试探针，确认文本唤醒、重复时间和四轴最小宽度 | 记录未覆盖的唤醒条件、字体边界和抽取前 Plot 基准；纯展示探针不进入正式路径 |
| 0.6 M | 0.4 | `D/{grid_adapter,fixtures,grid_contracts}.rs`。用锁定 Kit 的 GridLayout 对拍 §3.2，同一原型嵌入实际图表与输入控件 | 记录原生 Change/Select 顺序、焦点、间距、手势、锁点、换位和 reflow。以 §3.3 选择一种编辑实现，不保留两套事件监听 |

**检查点**：0.2 与 0.3 成组校验导航与集成测试后再开放入口。0.5、0.6 后评审 §1 三项决策、§3.3 编辑策略、实测宽度与新增文案，未解决的核心数据或绘图问题先补设计。

### P1　从空板到双源数值板与重新打开

| 任务 | 依赖 | 候选文件与目的 | 可验收结果 |
|---|---|---|---|
| 1.1 M | 0.5、0.6 | `U/pages/dashboard.rs`、`D/{model,layout,layout_tests}.rs`。分区、纯几何及稳定 ID | 表驱动和随机序列验证越界、相交、确定性、输入顺序变化、投影不写回 |
| 1.2 M | 1.1 | `D/{view,editor,grid_adapter,panels,gesture_tests}.rs`。标题拖动、缩放、键盘与撤销 | §4.3 真实命中区域，松开一次提交，Esc/失焦/窗口缩放零提交，跨分区可撤销 |
| 1.3 M | 0.5 | `S/{protocol.rs,protocol/dashboard.rs,protocol/dashboard/reference.rs}`。批次、主机时间和游标测试 | 桶边界、序号回绕、稀疏字段、历史淘汰只报一次。旧 Feed/Pair 测试绿，应用服务无新增写能力 |
| 1.4 M | 1.3 | `U/lib.rs`、`U/pages/dashboard.rs`、`D/{hub,columns,hub_tests}.rs`。脏源唤醒、限额与共享列 | 同源 12 卡只取一批，文本帧可唤醒，无绑定空闲不轮询，队列预算与 FIFO 回归通过 |
| 1.5 M | 1.2、1.4 | `D/{sources,panels,view,widgets,binding_tests}.rs`。树、槽、Latest 和暂停 | 两路同名字段逐值隔离，暂停期间后台水位变化，恢复一次更新，仅 A 换代时 B 保持 |
| 1.6 M | 1.5 | `U/pages/connect/terminal_toolbar.rs`、`Q/workspace.rs`、`U/pages/dashboard.rs`、`D/sources.rs`、`U/session_windows.rs`。跨页意图 | 绑定前后、原标签已关、另一个 Tab 被选中及设备分窗均核验 owner。端点、协议、原草稿和 CSV 状态无变化 |
| 1.7 M | 1.5 | `D/{widgets,query,stats}.rs`、`Q/dashboard.rs`。抽统计与分区筛选 | 统一窗口、缺测、大数、常量和过期，分区互不影响，与旧卡相同输入一致 |
| 1.8 M | 1.1 | `crates/janus-ui/Cargo.toml`、`Cargo.lock`、`D/{model,template,template_tests}.rs`。UUID 与 v2 结构 | JSON 往返和恶意输入拒绝，更新依赖清单后重新生成本地第三方许可目录，不提交生成物 |
| 1.9 M | 1.8 | `Q/{dashboard_template,dashboard,workspace}.rs`、`U/pages/protocols.rs`、`D/migrate.rs`。提供窄的 v1 只读入口或共享 DTO | 无连接迁移 7 类、三种 span、空布局与 RPC 空 ID，原文件字节不变，旧恢复规则仍通过 |
| 1.10 M | 1.6–1.9 | `D/{storage,library,toolbar,storage_tests}.rs`、`U/pages/dashboard.rs`。文件动作、关闭处理和多板库 | 多板重启不串源，自动保存与另存隔离，锁冲突、损坏、磁盘失败和迟到选择器回调保留旧文件及草稿 |

**检查点**：1.2 后锁定布局回放向量；1.5 后先跑双路短测与暂停录制；1.7 后检查只读边界。1.10 后用两个同名源保存、关闭、无设备重启、重新选择并核值。P2 前验证含趋势等尚未接入的类型在内部迁移中无信息丢失，正式 UI 延迟开放对应导入，不能显示虚假结果。

### P2　共享图表和进入绘图

| 任务 | 依赖 | 候选文件与目的 | 可验收结果 |
|---|---|---|---|
| 2.1 M | 1.10 | `U/pages/plot.rs`、`P/{memory,export,chart_core,workspace}.rs`。共享场景、轴与纯投影 | 旧 PNG、内存和索引输入基准无变化，空窗和 pending 不混淆 |
| 2.2 M | 2.1 | `P/{chart_core,workspace,chart_interaction}.rs`、`P/workspace/{zoom,pane}.rs`。抽图形与意图，先接原 Plot | 旧 Plot 鼠标、键盘、撤销、分窗、指数与轴对齐回归通过，数据源未重写 |
| 2.3 M | 2.2 | `D/{trace,widgets,query,panels,trace_tests}.rs`。多源四线、轴组、透明图例和聚焦 | 第 5 线拒绝，异步源无假断点，n=12 卡焦点互不串，原始行读数与统计精确 |
| 2.4 M | 2.3 | `P/workspace.rs`、`P/workspace/dashboard_snapshot.rs`、`D/trace.rs`、`U/shell/search.rs`、`U/pages/plot.rs`。只读快照和 Tab | 打开所见代际，不覆盖原 CSV/实时/函数 Tab。关闭源后可读，不获得设备权限 |
| 2.5 M | 2.4 | `P/workspace/{pane,detached,detached_view}.rs`、`U/components/title_bar.rs`、`D/trace_tests.rs`。窗口往返 | 搜索命中已分窗快照时定位正确窗口；关闭、接回和失效手势无悬挂引用，原分窗暂停优化不退化 |

**检查点**：2.2 后先验收纯重构，2.3 后对同一窗口做双宿主投影对拍，2.5 后验证多窗口关闭和快照预算释放。禁止用新板绿测代替旧 Plot 回归。

### P3　组件、原生窗口与性能验收

| 任务 | 依赖 | 候选文件与目的 | 可验收结果 |
|---|---|---|---|
| 3.1 M | 2.5 | `D/{widgets,indicators,heatmap,table,panels}.rs`。补齐七类迁移及新状态灯 | 矩阵缺通道不移列，位值与文本无精度损失，长表只呈现可见行 |
| 3.2 M | 3.1 | `D/{reference,tasks,widgets}.rs`、`Q/{reference,factory_job}.rs`。比较与工程只读投影 | 同时测公开/工程构建、未授权和错误 owner；参考无判定，导入无任务动作 |
| 3.3 M | 3.1 | `D/{view,windows,toolbar}.rs`、`U/{lib,shell}.rs`。全屏、聚焦与按需整板分窗 | 回到原窗口状态，双窗快照与焦点隔离，关闭释放。整板分窗若未批准则只做主窗全屏与 Plot 分窗 |
| 3.4 M | 3.2、3.3 | `D/{soak,fixtures}.rs`、`scripts/test-dashboard-workspace-soak.ps1`、`U/pages/dashboard.rs`。新夹具及采样器 | Windows 对照组和新板使用同一真实服务入口，输出独立结果，脚本显式启动，普通启动不消费测试变量 |
| 3.5 M | 3.4 | `D/{gesture_tests,visual_tests}.rs`、`docs/upgrade/34-cross-platform-desktop.md`、拟新增 `docs/upgrade/dashboard-workspace-acceptance.md` | §11 逐项记录系统、版本、真实/离屏、结果与未测项。核准双语和原生视觉后才决定开放范围 |

**检查点**：3.2 完成组件与权限审查；3.5 完成性能、平台、文件异常和回滚演练。无用户单独授权不进行设备验收、提交或发布。

## 11. 回归矩阵与量化验收

### 11.1 性能对照实验

**已记录，非本次实测。** [旧版结果](gh-factory-delivery-matrix.md#仪表盘连续运行记录)与[旧夹具](../../crates/janus-ui/src/pages/protocols/dashboard/soak.rs#L42) 对应 `80e1de3`。Windows、1920×1600、两个协议板各 6 卡，TCP 本机回环 JustFloat，正负序号区分相同 CH1–CH32。历史原始结果在本机忽略目录 `target/factory-checks/dashboard-30min-20261229-082704-642/result.csv`，不能依赖其他检出也具有该文件。

| 每路 100 Hz × 32 通道，1800.015 秒 | 帧 / 字段 | 丢失 / 错误 | P50 / P95 / P99，ms | 最大 ms |
|---|---:|---:|---:|---:|
| 0 | 180000 / 5760000 | 0 / 0 | 17.649 / 25.937 / 28.457 | 48.234 |
| 1 | 180000 / 5760000 | 0 / 0 | 17.112 / 25.489 / 28.035 | 48.234 |

计划发送时刻至首次覆盖该序号的 draw 返回，含发送抖动，最近秩分位。110321 次离屏绘制，每路 69679 帧合并绘制、179744 条历史淘汰。平均 0.5762 逻辑核，5–10 分钟到 25–30 分钟私有中位数 −0.080 MiB、工作集 +3.430 MiB，未做关闭对照。原验收线 P95 ≤200 ms。该数据不能证明新工作区性能、工作集完全稳定、原生 GPU FPS 或现场设备表现。

**建议实验设计**（全部待执行）：

1. 固定同机、同 SHA、构建参数、字体、缩放、窗口、网络负载、发送线程和采样器。A 无板、B 原协议双板、C 新单板双源 12 卡，每源同样的 Latest、Trend、Stats、Table、Gauge、Trend，通道 1/2/8/16/24/32。D 再做 12 张四线、滚动、拖动、折叠、两窗口、Glass 和并行 CSV 的压力组，分开报告。先 8 秒烟测，正式 A/B/C 各 30 分钟，轮换次序，临界结果至少复跑两次。C 必须走实际新路由、绑定和调度，禁止用夹具额外主动轮询掩盖问题。
2. 每路逐帧核对 180000 帧、5760000 字段、符号和序号。分列发送、接收、解析、服务淘汰、附着后游标丢失、Hub 主动截窗、CSV 行、已合并帧和实际 draw。C 要求解析错、采集丢失、附着后未读溢出、重复和串源均 0，CSV 开启组核对完整记录。暂停组按停前/期间/恢复分段验水位，不能删掉延迟异常样本混报。
3. C 延迟沿用 B 的计时，另记入站→发布和发布→draw。建议每路 P95 ≤50 ms 且不超过同机 B 的 2 倍，P99 ≤100 ms，旧 200 ms 只作历史参照。每次未覆盖末帧计失败，不引入无穷等待。D 先单列开销和极限，必须零误绑定、无静默丢失，若超预算先调整投影频率与缓存，不能跳过可靠事件。测 16/32 ms 两档并记录选用档。
4. CPU 用进程 CPU 时间差/墙钟差，以逻辑核计，建议 C 平均不高于 B+0.25 核，报告 C−A。扣除夹具固定预分配后对比第 5–10 和 25–30 分钟，建议私有中位数增量 ≤8 MiB、工作集增量 ≤16 MiB；持续单调增长、重复开关 50 次仍有活跃游标、窗口或缓存未释放均需调查。报告峰值、各池分项和测试方自身开销。按设备和平台校准目标，变更阈值先评审。
5. 原生窗口另测呈现间隔、输入到可见反馈和长帧，记录显示器刷新率、平台及采样工具。建议 60 Hz 屏交互时 P95 呈现间隔 ≤33.4 ms、按下至预览 P95 ≤50 ms，标记超过 100 ms 的卡顿。GPU/合成器未采到即填未测；GPUI profiler、离屏 draw、实际呈现分栏。现场双设备和最高实际速率需后续明确授权与夹具身份，本计划不涉及实机操作。

### 11.2 功能与故障矩阵

| 类别 | 最低覆盖 | 通过标准 |
|---|---|---|
| 导航与布局 | 880×560、1024、1280、1440、1920，中心宽 1039/1040，主栏两态、左右栏四组合、长英文、10/默认/24 字号、100/125/150/200% 缩放 | 无空首行、遮挡、误焦点或不可达动作；关闭编辑两栏隐藏，窄→宽后的原 rect 与序列化内容一致 |
| 真实手势 | 标题移动、角缩放、跨区、键盘、滚动中拖、窗外松开、失焦、Esc、删除后旧回调、重连中拖动 | 与 §4 坐标向量一致，合法松开一次 undo、取消零次。图表、属性输入、选择器和内外滚动互不抢事件 |
| 侧栏往返 | 用 1440 窗、折叠主栏、12 份四轴图和刻意留空的行保存 v2，记录原字节与历史长度。浏览双收起 → 编辑双收起 → 依次展开到 W≈846 → 单排/扩卡 → 收栏 → 缩小再放大 → 完成 → 重开 | 逐项比较板/区/卡 ID、顺序、rect、源和选项。选择可变，布局 Change、保存任务和新增 undo 均为 0；原字节不变。重复在拖动中改变宽度须取消预览 |
| 图与卡的手势隔离 | 浏览与编辑分别在曲线内平移、框选缩放、Shift 选区、滚轮缩放、拖缩略轴、点击图例、键盘撤销。再拖标题和右下角，测试窗外释放和 Esc | 图内操作只影响图表视口、选区或读数，卡 rect 和布局历史不变，网格不抢图表焦点；标题与角柄只改几何一次。取消零次，键盘操作不重复触发，跨区失败两区原样 |
| 主题 | 浅/深/深灰、系统与自选主题色、高对比、各材质实际 provider、图有无、透明度 0/65/100%、边缘 0/非零、主分窗 | 检查真实像素、背景连续、边缘采样、文字及曲线对比、闭合 Select 与展开菜单、滚轮和拖条到底、焦点环。中英来回切换无旧译文或示例文案 |
| 源隔离 | 两个同名字段不同端点、非固定夹具名、RPC None/0、GH 换掩码/回绕、文本、缺测、全空、断线重连、epoch 与 generation 独立改变 | 仅精确流被接收，缺口可见，旧绑定不复活；添加/打开/加载/分析前后端点数、发送、协议、录制状态与原草稿一致 |
| 时间与绘图 | 同毫秒重复、跨源错相、极值、常量、1–4 线、第五线、隐藏/分组/固定、长名、科学计数、抽稀尖峰、双游标、末端选择 | 同输入逐线精确核值，缺测不跨接，五刻度和路径同投影，图例与指数不遮挡，缩略轴一次历史；索引 CSV 无回调 I/O |
| 生命周期 | 连续暂停恢复、暂停时断开/改主题/录制、后台迟到、窗口关闭、非活动板、快照预算满 | 暂停不阻塞采集、CSV 或任务；过期数据明确，快照仍可读，控制事件不吞，最后引用释放。旧 Plot 分窗与快捷键正常 |
| 文件 | v1 全类型、空/损坏/超限、v2 往返、重复键、重叠、越界、敏感值、同名板、并发写、只读目录、锁、导出取消、进程中断 | 无隐式绑定、目录逃逸或半写，失败保持内存和原件，旧程序仍能读 v1。另存、导入 ID 隔离，迟到回调不清新 dirty |
| 权限 | 默认构建、工程构建、显式 Mock，错误 owner/已结束 Run/缺结果，模板夹带工程项，参考时间等距与过期 | 任务操作计数不变，公开版无工程查询，参考不判定，未公开结果不伪造。无额外网络、MCP、Lua、设备写权限 |

**后续验证入口**，下列命令本次均未执行。先按 [build.rs](../../crates/janus-ui/build.rs#L70) 核对当轮生成的第三方披露目录，依赖变化按项目流程重新生成。不得与另一个验收任务争用产物或窗口。测试筛选确认实际命中数量，零匹配不算通过。

```powershell
cargo test --locked -p janus-ui --test ui_contracts
cargo test --locked -p janus-services --lib dashboard
cargo test --locked -p janus-ui --lib dashboard
cargo test --locked -p janus-ui --lib pages::plot
cargo test --locked -p janus-ui --lib theme::glass
cargo test --locked -p janus-ui --features fixture-driver --lib collapsed_navigation_shows_a_real_hover_popup
cargo test --locked -p janus-ui --features factory-engineering,fixture-driver --lib dashboard
pwsh -NoProfile -File scripts/check-ui-tokens.ps1
```

另跑变更影响的服务、Plot 索引、队列公平性、旧 [gesture_tests](../../crates/janus-ui/src/pages/protocols/dashboard/gesture_tests.rs#L29) 及全量工作区回归。原 [test-dashboard-soak.ps1](../../scripts/test-dashboard-soak.ps1) 只覆盖旧路径，`-Smoke` 8 秒，默认 1800 秒；新脚本待 3.4 实现。Windows、macOS、Linux 在[三端验收清单](34-cross-platform-desktop.md) 分开记录编译、软件回环、真实桌面、硬件。正式 Windows 本地交付若另获要求，正常关闭旧窗口并确认退出后按仓库规定构建，不生成带后缀的替代程序。

## 12. 风险、回退与评审记录

| 触发信号 | 处理与回退 |
|---|---|
| 产测任务更新了基线、Tab 或 Owner | 先核对新 SHA 与差异，重做 §2 受影响项。不要将本计划中的行号当作合并依据，不覆盖任何并行修改 |
| 新入口破坏旧协议页、主栏或会话 | 先关闭新入口和快捷操作，保留旧内联 Board 与 v1。按路由、数据、模板、绘图分批交付，逐批复测 |
| 断开后有旧数据写入或未授权任务信息 | 立即停用对应槽或任务适配，隔离回调并复测所有身份分量；不得靠清空全部板或关闭校验掩盖问题 |
| 共享绘图导致旧 CSV、PNG、索引或分窗差异 | 暂停接入新宿主，保留抽取前行为测试，按纯投影、交互和快照三个独立变更回退，不修改已有文件格式 |
| 保存异常、竞争、未知版本 | 暂停该板自动保存，内存可继续编辑，保留损坏/新版本原件，显式另存。回退程序只读其理解的版本，不降级覆盖 v2 |
| 延迟、内存或材质预算超限 | 先比较 A/B/C、游标水位和每窗缓存；减少非可见工作、降低派生刷新频率、停用可选整板分窗。保持原始解析、可靠队列、录制和图表精确查询 |

后续每个检查点记录 SHA、变更文件、测试命中数、布局/主题截图、失败与未验证项。最终复审重点是来源归属、暂停与关闭竞态、文件不覆盖、旧 Plot 等价、公开版边界和原生可用性。本文仅提交方案供评审，不代表任一实施阶段已经通过。
