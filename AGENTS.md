# Janus 项目开发边界

## 工作基线与已有内容

- 开始工作前检查当前工作目录、分支和 Git 状态，确认任务所用基线；留意已暂存、未暂存、未跟踪和与任务有关的忽略文件。
- 不覆盖、重置或删除已有内容，除非用户已明确授权。基线切换、合并或重置前，先核对并妥善保存可能受影响的内容。
- 产品需求、原型、设计文档、执行计划和验收记录均需保留；区分历史规划、模拟结果和已验证的实际状态。移动或整理文档时检查引用关系，不删除唯一副本。

## 分支与工作树

- 主开发目录是 `E:\Code\Rust\janus`，常驻集成分支是 `master`。先确认当前基线；短期分支按需开、验收合并后收拢，不用旧检出覆盖主仓。

- 不需要隔离时，直接在主目录使用普通分支开发；按需要保留可理解的逐项提交，不为每个小任务创建独立工作树或分支。
- 确实需要并行隔离时，先向用户说明原因并取得同意。常规 Git 环境下，将新工作树建在 `E:\Code\Rust\janus\.worktree\` 下，并使用清晰的名称。
- 如果执行环境不能在该路径创建工作树，不在其他位置另建；改为串行或明确分割文件，必要时请用户另行确认。
- 子代理优先负责评审或明确划分的文件；需要并行修改时先协调文件边界，避免互相覆盖。不要默认给每个子代理创建工作树。
- 清理工作树、分支或未提交内容前，核对当前使用情况、提交关系、未提交和未跟踪内容，以及需要保留的忽略文件。列出具体清理对象并取得用户对该清理的授权；不得仅凭提交标题或补丁相似就断定内容已完整保留。

## 缺陷修复流程

1. 先只读定位真正根因，再改代码。用三行说明：复现与预期、根因与证据、拟修复与影响；说明之后再修。尚未定位就明确记录未知点，不把症状当根因。
2. 先建立可重复的失败用例，记录修复前的实际失败；修复后用同一用例证明通过。若无法复现，标注缺口，区分推断、模拟和真机证据。
3. 列出分步计划，等待用户明确同意后才修改文件。当前批准只覆盖本次明确范围；范围扩大、新增待改文件或无关改动须先说明并重新确认。
4. 修改前逐个列出将变更的文件、原因和验证方式。后续若清单变化，先补列并确认，不顺手改动旁支。
5. 交付前以资深审查者视角反向质疑最后一版 diff：检查根因是否真的消除、竞态和边界是否回归、是否出现侥幸通过的测试。修复审查发现后重跑受影响的验证。
6. 纯重构保持原行为、外部接口及数据契约，重跑覆盖原行为的测试；若需改行为，单独说明，不以重构名义混入。
7. 将本仓已核实、值得复用的教训补入 AGENTS.md；没有证据的推测不固化为规则。

### 已验证的 Janus 教训

- 首页最近使用消费真实路由标签，不把 Mock 的回填当作正式连接。持久化只保留显示标签与用户确认打开的文件路径；会话 ID 仅限本次运行，失效后只导航，不自动重连或打开文件。

- 日志预处理只处理协议分帧后的载荷，不修改原始 RX/TX；区分未匹配行、合法全缺测帧和非法行。数值缺测不补 0、不改列号、不触发全局错误；合法全缺测帧仍占波形时间轴位置。导出普通协议长 CSV 只写已产生的字段；增加枚举配置项时不要破坏回退版本对旧配置文件的读取。

- 日历时间通过 `janus_core::time` 采集和转换；面对用户的绝对时间默认使用机器时区，按现有显式 UTC 偏好覆盖。Unix 原始时间戳和已约定的 UTC 文件/协议格式不迁移；超时、耗时、采样相对时间和帧索引不做时区转换。转换应按事件发生时的偏移，缓存的展示结果要区分解析出的时区。
- L2 自动化执行器已用 `HashMap<SessionKey, Run>` 按会话 ID 与连接代际隔离运行，支持不同会话并行。遇到切设备串草稿或互相覆盖，先区分 L3 编辑状态与 L2 执行状态，不因 UI 单例再复制后端。
- 异步操作启动时捕获实际归属：根工作区或具体设备会话（含连接代际）、功能模式，以及本次请求或 Run ID。完成、停止与延迟回调据此匹配后才回写；不能读取当前选中的编辑器来推断归属，也不能把旧连接回调写入重连后的会话。
- Lua 私有解析器不等于实际协议绑定。首次在本轮自建 BLE 会话显式绑定 GH3220 时，只允许原授权 RX/TX 和同一个 Host，更新实际协议和该 Run 的代际，并让两个解码入口共享同一 RX 分界；重复绑定不得清空已绑定通道的积压、响应或超时隔离状态。

- 本机 MCP 的 TCP 授权仅能选真实数据流的 SessionKey；服务端按监听器地址和对端地址标识，选定一个对端不代表授权监听器或其他对端。RFC 2217 数据授权不包含线路控制。回归用双对端本机连接验证隔离，用 RFC 回显验证 0xFF 字节的完整性。
- 本机 MCP 的 Agent 配置每次由用户点击复制时签发独立邀请。明文令牌只进入用户要求复制的本机剪贴板，不能出现在日志、设置存储、帮助文档或给 AI 的配置指令里；复制不代替首次信任。
- BLE 扫描结果按来源隔离：Lua 依赖 BLE 页面扫描缓存；本机 MCP 用客户端本轮扫描的未过期句柄。两者共用 Janus 设备占用检查和原生占用验证，不能因独立扫描结果而跳过占用保护。回归验证应覆盖界面从未扫描的情况下由 MCP 独立扫描再连接。

- 录制与绘图的资源预算必须共享（单段 8 MiB、100,000 条数据记录、512 列、2,000,000 单元格含表头）；旧版 64 MiB 录制只能按完整 CSV 记录边界只读分段，不按字节/物理换行截断；元数据和列头保留，取消或文件变更时保护原已打开图表，错误不得静默丢数据。
- 诊断通用连接事件必须按 Connected 的真实 transport 记录，断开后回收关联，未知 device ID 使用 other；不要默认归类 UART，也不要在诊断记录载荷、端点凭证或原始错误文本。
- MCP 文档要与实际 `tools_for` 工具名、必填及可选参数一致；HTTP RPC 会话的主动释放/每客户端额度与设备信任和连接租约分离，取消、撤销和跨 owner 使用都应有独立回归。

- MCP 静默客户端的信任有效期必须在后台调度及每次自动化提交前复验，不依赖下一次 RPC 或绘制；到期与撤销统一释放本客户端的 route/run lease，其他客户端和手动会话保持，已入队写入与新提交分开验证。

- 大 CSV 使用独立只读索引和后台代际查询，不为其生成全量 Dataset，也不在 GPUI 渲染/鼠标回调中扫描源文件。重复 X 按原行序，逆序拒绝；精确 hover/统计/导出不能复用包络采样值。导出发布前源文件校验、临时文件身份复核（包含校验回调后）和无覆盖提交必须一致。Windows 共享冲突测试对应 ERROR_SHARING_VIOLATION(32)，不要放宽生产文件共享。
- 跨平台 GPUI 真实文件 fixture 的依赖也必须跨平台声明；Windows 更新器使用的 sha2 只在 cfg(windows) 正式依赖中，非 Windows 测试应独立声明同版本 dev-dependency，并检查 Linux/macOS 的 cargo metadata，避免本机绿而 CI E0432。
- GUI 收发队列必须保持所有可靠 FIFO 事件；2 ms/512 协作片结束时独立续跑，视觉样本固定 16 ms 合并。定时器已入有界 L0 的 ACK 只按 exact session/epoch 当前水位派发，不能跳过前序数据，普通会话在连续8个忙片后稀疏轮转1条原始L0，过期信任/编辑草稿/路由校验仍在提交前。吞吐/图形帧/显式历史截断分开统计，不将低重绘当作零数据丢失或硬内存上限。

- 串口流控为 typed None/XON-XOFF/RTS-CTS；历史 UI 数字索引 0/1/2 分别是 None/RTS-CTS/XON-XOFF，不能用 enum ordinal。Windows serialport 4.10.1 Hardware builder 是 RTS_ENABLE 而非 RTS_HANDSHAKE，必须同已拥有句柄使用精确 DCB 读回；POSIX 用同 fd 的 termios 验证完整位，拒绝混合/部分模式。手动 RTS 与已确认硬件流控互斥、自动状态未知不能当低；旧 Lua 四字段是 framing-only，保留当前模式，显式 none 才关闭，不扩大已有授权。RFC 必须五项真实ACK，不降级；可选 modem poll 超时只标未知/退避，不断正常会话，mutation超时关闭不确定连接；mask0、RI falling、break cleanup、虚拟串口/独立 Python 实测不冒充电气硬件。新增帮助章节必须同步 index.json 双语 anchor。

- MCP Modbus 写入与本机模拟器使用独立、默认关闭的全局及 owner 位。u32 schema2 必须保留旧 schema0/1 的 u16 范围和低位含义，不能把历史全位授权解释为新增权限。远程票据冻结目标、值、owner/epoch 和截止时间，本机确认只消费一次且 L0 入队前再次检查；已入队字节不能撤回。Lua 配套 Worker 先校验 API 1.3，新旧 grant 不混用。模拟器只绑定 loopback、内存所有者独立、网络写默认关闭，禁止与实体设备桥接。验证写入仅用隔离软件模拟器/明确虚拟夹具，不能用未授权物理设备。

## UI 与通讯边界

- 正式界面不展示测试用例名、烟测步骤、开发说明或示例数据。诊断与测试内容放在文档、日志或显式 Mock 模式中，保留用户操作所需的状态和错误提示。
- 当前页面或 Tab 的连接状态、累计收发量、协议统计放在工作区底部状态栏，正文和工具栏不重复显示。保留正文中的操作控件、直接反馈及需要处理的错误；辅助说明按需展示，不用通用调试提示填充界面。
- 接真实通讯时复用已有设备页面、会话标签、选择器、参数卡和终端；仅更换数据源与操作，不另起一套界面。真实模式不生成模拟结果，未实现的操作禁用或隐藏，不额外添加未获要求的说明。
- 界面通过应用服务接收会话事件，不绕过服务直接调设备。打开设备、开始扫描、订阅或发送须显式触发；硬件和公网专项测试应默认跳过。

- 可切换中英文的状态、校验反馈、标签标题与单位，在渲染时用当前语言根据语义值生成；不缓存或持久化已翻译的文案。验证同一打开视图在中→英→中切换时即时更新；不翻译设备名、用户名称、路径或原始诊断。

### UI 设计令牌

- 页面默认用 `ui::grid` 12 栏；设备协议命令和 MQTT 工作区可用 24 栏，同页不得混用主栅格，窄窗通过调整跨度及重排，不更换栏制。以扣除外壳、侧栏、边框与页面内边距后的内容宽度判定，表格数据列和绘图内部坐标/图例独立，不定义第二套页面栅格。
- 常规按钮、单行输入、选择框和文字工具条共用 32 逻辑像素；24 仅用于紧凑纯图标，40 用于需要较大命中区域的舒适控件，如搜索对话框。同行外框对齐，窗口栏、状态栏、动态多行输入为独立规格。通用内容间距 4/8/12/16/24/32，组件/容器圆角 4/8；边线、圆形、胶囊及光学定位例外，普通卡片不叠阴影。
- 颜色、状态、遮罩、描边、半径和间距从 `ui::Tokens`、`ui::design` 或同域具名布局令牌读取。通用样式优先复用 `ui::regular_button`、`ui::regular_input` 及共享表单组件；不要在页面渲染表达式直接写数值样式。用户选择的调色板数据、数据渲染算法、响应式计算和测试基准不要当成页面配色或控件高度。
- 提交 UI 前运行 `pwsh -NoProfile -File scripts/check-ui-tokens.ps1`；新增尺寸说明作用及为何不是已有规格。设计令牌不替代窄窗、键盘与暗亮模式实测。

- 实时波形暂停时保留当前画面并继续写入有界数据缓存；普通设备波形只在恢复时从最新缓存构建图表，不为每批输入重建待显示数据。验证暂停、恢复和数据源断开各自的行为。

- 长文弹窗的正文独立滚动；有溢出时始终提供可拖动的纵向滚动条，操作按钮固定。原生验收同时用滚轮和拖拽到最后一段，不能只检查文档是否已加载。

### UI 可见文案硬性规则

1. 不得添加需求未明确要求的可见文字，包括副标题、说明文字、提示语、引导语、标签补充、状态文案、示例数据说明、版本号、构建信息、水印、作者信息、调试面板、日志和错误堆栈。
2. 正式版不得在页面上渲染调试或开发信息、console 文本、内部 JSON、状态对象、环境变量、内部路由、组件名或测试标记。用户明确要求查看、输入或解析的设备收发数据、协议字段和文件内容不是内部调试文案。
3. 需要占位时使用空容器、骨架屏或图标；不得显示「示例」「占位」「TODO」「暂无数据」等文字，除非需求明确要求。
4. 不确定文字是否在需求中时，默认不显示。不要为新增文案自行扩充白名单。
5. 注释写在代码注释中，不得进入页面可见文本。
6. 只输出最终代码，不输出解释、说明、自检过程或额外文案。
7. 交付前逐页检查所有可见文本节点（含标题、控件、提示、弹窗、空态、状态栏和两种语言），逐项对照 [文案白名单](docs/specs/ui-copy-whitelist.md)。无法对应已确认需求的文案删除，不因早已存在就保留。

## 测试与正式路径隔离

- COM9/COM10、特定 BLE 广播名、测试 Broker / CA、回环地址和烟测环境变量只属于显式测试入口。不要用它们限制正式的设备发现、连接、协议绑定、收发或录制，也不要让残留测试环境变量改变普通启动行为。
- 正式功能依据用户选定的端点和真实能力判断；保留协议格式、通道匹配、会话隔离及 TLS 验证。未实现的功能应明确提示，不用 Mock 结果冒充成功。
- 新增验收优先复用生产入口。回归测试至少包含不等于测试夹具的设备名、端口或地址；涉及真实设备的测试保留显式选择及授权边界。

## 跨平台边界

- Windows、macOS、Linux 都是桌面目标。系统路径、文件管理器、目录选择器及权限/材质差异放在平台边界；共用界面和业务层不依赖 Windows 路径或特定第三方应用。
- 保留 Windows 便携默认行为；其他平台使用各自的用户数据目录。明确配置的目录与已有文件不得自动迁移。不为打开目录而修改系统关联，不绕过平台权限。
- 涉及平台差异的变更须维护[三端验收清单](docs/upgrade/34-cross-platform-desktop.md)；分别记录编译/测试、真实桌面与硬件结果，未实测不得标记已通过。

## 验证与交付

- 波形分窗读取共享状态，GPUI 会自动跟踪依赖。纯采样批次可跳过仍绑定同一数据、可见结构未变的暂停分窗；会话生命周期、错误、设置和交互仍照常通知。优化刷新不得改变后台接收、解析和录制。
- Windows 本地交付统一用 `cargo build --release --locked -p janus-ui --bin janus-ui` 生成 `target/release/janus-ui.exe`。重新编译前若有旧版 Janus 窗口，先正常关闭并确认已退出；不要强杀有未保存数据的进程。不要另编译或复制 `target/release/janus-ui-<提交号>.exe` 或其他带后缀的 EXE 作为替代。只要求编译时不启动窗口。

- 按改动范围运行适当的检查和测试，报告实际执行结果及未验证的范围；不把原型、Mock 或历史记录当作真实设备验收结果。
- 如果用户要求先审阅方案，再执行实际改动，先提供具体、可检查的方案，获得授权后执行。


- 绘图主路径和 Y 轴刻度必须共用同一数值投影；不能只用三行均布文字冒充五条实际网格线。缩略轴拖动时先预览，松开才更新撤销历史；侧向缩放与有限缓存更新不得改写原始时间、录制或手动频率。

- GitHub 签名发布只把固定公钥注入编译；受保护签名任务完成后由独立发布任务重新验签并逐包核对 SHA-256。私钥与口令不进仓库、编译环境、日志或产物；可信更新不得回退到仅校验未签名哈希。历史未签名例外按已批准的精确标签保留，Store/MSIX 签名和更新链独立。

- 应用内玻璃背景须共享预模糊图像缓存，选图/恢复时后台生成，不在 render 路径重新模糊、采集桌面或修改 GPUI；高对比和无图回退，普通收发日志和输入面使用独立半透明层，文字不改变透明度；VT100 字符格及图表保留语义色，终端默认深色底板按父层亮度自适应保证对比度；玻璃边缘在同一图像 Cover 区域偏移采样，0% 关闭；不要用白色描边/普通阴影冒充折射，也不要为每块卡片创建或模糊独立图片。独立 fixture 仅用于 Mock 界面复测。

- Glass material: construct each route in a window-local render scope, use shared Card/group surfaces and fill-only neutral controls/list rows; continuous rounded SDF rims sample the visible frosted in-app background plus the known parent-layer colour recipe via Cover coordinates. Perimeter cache is bounded, debounced, and retires closed/disabled windows; preserve graph/ANSI/VT100 semantic colors and native/consent readability.

- Glass 边缘使用实际已模糊、混色的根背景纹理和有效 alpha、已知父层配方；不要直接从原始壁纸采样而与已显示背景脱节，也不要读取桌面或渲染树像素。父层与配方要进入边缘缓存键。

- macOS DMG packaging: the tests and package builds use separate runners. Keep the exact release executables and optional Lua worker before disposing of the Cargo intermediates on the packaging runner. Record free space before/after cleanup and explicit DMG capacity/free space; verify and mount the resulting DMG, verify the signed app and Applications shortcut. Never infer a host disk exhaustion from hdiutil ENOSPC without filesystem diagnostics.

- Component transparency is independent of wallpaper brightness and material optics. Preserve the original 0% defaults, apply alpha only to surface fills (never whole element opacity), retain the layer depth and terminal contrast, and disable the control when artwork is absent or high contrast is enabled. Verify ordinary and Glass materials separately in both themes.

- Device-session transparency must be verified as final composited wallpaper contribution, not isolated layer alpha. Use one cached Cover texture and window-local projection coordinates; never apply opacity to ANSI glyphs, selection, cursor or complete input subtrees. Keep the baseline at 0%, and inspect real native log/composer/terminal pixels at a nonzero setting rather than treating Mock structure checks as visual acceptance.

- Wallpaper is a single full-window Cover overlay over the existing material/provider, independent of the extra component transparency setting; do not paint a second workspace background. Keep the original material path exactly when no loaded visible artwork or high contrast is active. Main and detached content use the same window-local artwork coordinates; only locally contrast-protected device surfaces project the shared texture again. Validate real titlebar/rail/workspace continuity at 0% and above.

- Neutral button and Select backgrounds share the loaded-artwork component-opacity profile; cache Kit theme application by that profile as well as colors/font. Use the Kit public RGBA background tokens for popup/default/secondary controls, preserve selected/semantic button states and all foreground/focus/keyboard behavior; capture closed dropdown fill before deferred rendering. Verify both the actual open menu and the closed trigger in a real window, not only configuration alpha.

- Plot source-picker labels belong in the shared CSV source card used by both native and mock paths. Keep the explicitly requested bilingual heading visible at the left, retain the open button at the right, register both labels in the UI-copy whitelist, and check the real page when updating screenshots.

- When refreshing Help screenshots, synchronize the actual native JPEG IDs and pixel dimensions in `docs/help/index.json`, `docs/help/images/`, and the static `help/catalog.rs` registry. Run `help::catalog::tests` before compiling the formal app; unknown screenshot IDs or mismatched Markdown make the catalog fail closed. Do not waive the bilingual source, image-size, or local-only assertions.

- Restart updates must use the exact channel-specific artifact (portable, NSIS or MSI), verify the signed platform manifest and actual package bytes again in the independent old-version helper before applying, and never change installer registration across channels. Recheck live jobs and drafts immediately before authorizing application exit. Portable updates replace only allowlisted managed files, preserve existing scripts, and retain rollback copies on failures. Store-managed and unrecognized deliveries must not invoke a raw installer. Test signed fixtures and old-PID handoff without touching user installations.

- Update routing is automatic by default (direct HTTPS, then only the three fixed tested proxy endpoints for transport failures) or an explicitly selected HTTPS prefix for the public package transfer only. Keep canonical GitHub metadata, signed manifest/signatures, authenticated filename and SHA-256 unchanged; never route device traffic or silently fall back when an explicit/manual route was selected. Never fall back when package integrity or signature validation fails. Invalid persisted/user-entered prefixes fail closed and are user-editable. Keep editable preset input aligned with the update channel field and disallow changes during an active or verified-ready download.

- The updater starts automatic release checks only after the current privacy-policy receipt is accepted, and never in Mock, memory-only fixtures, or Store-managed delivery. Missing historical preferences migrate to enabled defaults; explicit off values are serialized. A verified Windows update can be downloaded in the background with limited retry, but never restart automatically; only explicit user clicks on the verified Ready notification or About restart action may request the same guarded restart path. Busy-state checks, cancellation and explicit route overrides remain authoritative. Privacy policy versions must track changes to default network activity or third-party routing.

- In a file-path row, protect the label from shrinking and reserve the action on the trailing edge. Give the path value flex-1/min-width-zero/nowrap/ellipsis and expose the complete original string on hover and via Copy. Visual breaks in long tooltips never alter the copied path or actual filesystem input. Reuse the path readout for storage root/derived folders and capture summaries; never resize the row according to intrinsic path length.

- For full-width selectable/hovered content rows inside padded cards, extend only the row with the shared full-bleed helper and compensate the same inset on its content. Preserve original glyphs, padding, dividers, height, keyboard/accessibility and route targets; clip the containing card, not every group or navigation item. A vertical GPUI scroller also masks horizontal overflow, so extend only the MQTT row-list viewport, restoring its content/heading inset and leaving vertical scrolling intact. Do not widen standalone actions, popup-menu gutters, toolbar toggles or individual tiles.

- Third-party disclosure is a release-target-specific build injection, never a committed generated catalog. Generate with locked Cargo dependencies for the shipped Windows x64, macOS arm64 and Linux x64 targets, including the optional Lua Worker separately. CI must regenerate once per workflow run and distribute that run's artifact to the matrix jobs that test and optionally package; absence or unrecognized license text is a build failure, not a fallback. Generated SPDX references and catalog remain under ignored target/third-party. Preserve package-specific notices, the selected real SPDX license and all supplemental/AND obligations. Render the license inventory in the final independent About card using the same full-width disclosure-row geometry; retain complete scrollable license contents and do not crowd the update area.

- RTT USB throughput: probe-rs J-Link may default to 400 kHz; configure the requested interface rate before RTT and make channel-catalog identity include it. J-Link SWD requires normal attachment first to select its hardware interface, then public DAP speed control; unsupported rates must not be silently reduced. Do not put a command-queue timeout on every productive ring read. Keep bounded idle waits, fair channel rotation, command/close checks, and explicit write deadlines. Compare measured FAST/NORMAL target counter deltas and stream sequence gaps; a vendor DLL benchmark is not Janus acceptance. Physical benchmarking stays ignored by default and requires explicitly approved probe serial and fixture.

- Measured nRF54L15 DK Windows RTT: probe-rs 4 MHz request rejected before and after physical SWD attachment; 1 MHz sustained 30.064 s and 2 MHz sustained 30.030 s dual 500 Hz with zero gap/drop/skip deltas, while 400 kHz still dropped data. The SEGGER DLL reported 2 MHz after requesting 4 MHz, so its earlier high-rate result was not 4 MHz. Distinguish requested clock from probe-reported clock and a vendor DLL request from actual Janus acceptance.

- Auto RTT SWD rate: on J-Link, bounded monotonic search via public post-attach DAP set_speed (16 attempts at most; only UnsupportedSpeed narrows) and start at half detected/max-capped rate, then validate two read-only static catalogs. Only explicit recoverable transport/read failures permit lower-rate retry. Never consume RTT rings for rate negotiation, mask permission/configuration/malformed errors, or silently downgrade manual values. Other probes use bounded conservative defaults and never claim a detected max.

- Auto physical repeatability: the test J-Link OB reported max 2000 kHz, Auto selected 1000 twice; two fresh 30-second connections matched host/target counts for 60084 total waveform/binary frames with no new drops/gaps/skips. Manual 2000 succeeded; manual 4000 rejected without sending.


- USB RTT Auto and Quick locate both check bounded exact candidates (selected-core non-alias RAM, optional SEGGER vector hint, chip metadata, validated per-process hint). Quick locate never scans. Only a clean Auto miss may search mapped selected-core RAM allowed by probe-rs; never scan on errors or ambiguity. Explicit empty/exact-only metadata does not allow a RAM fallback. Preserve aligned chunk bounds, host overlap and limits; never assume a firmware-specific address is a chip default. ELF/AXF and manual entry remain exact. ELF and AXF both contain ELF objects for `_SEGGER_RTT`, regardless of extension.

- Historical USB RTT measurements for the previous scan-only Auto: at 1000 kHz on the Windows nRF54L15 DK, the aligned 256 KiB scan had a 6.293 s median, about 98% from RAM transfers. Do not apply old scan results to a Quick locate or an Auto candidate hit.

- A new RTT setup draft defaults to Auto USB. Queue one initial asynchronous USB enumeration after the first real setup render; defer it out of rendering and recheck route, session, mock and busy guards. Returning to an existing draft or repainting must not reset its chosen mode or repeat a completed scan. Switching USB backend or explicit refresh still enumerates without attaching; skip while already scanning, reading channels, or connecting. Preserve a still-present probe or select a sole remaining probe, and invalidate the channel catalog when selection changes.

- RTT RAM fallback starts with two 4 KiB reads per range then uses 16 KiB; retain 15 bytes locally across chunks. Stop after the first fully validated block, avoiding extra probe reads just to establish uniqueness. Short-list ambiguity and validation errors still fail closed, and users with multiple blocks should specify ELF/AXF/manual for a particular one. Measure RAM phase separately from attach/UI.

- RTT channel fields must retain the same labeled form column and regular control height when detected selectors replace manual inputs. Channel catalog summaries belong only to the shared session status bar (setup and connected, including detached tabs); keep names and capacities in channel choices and avoid an extra terminal row.

- RTT footer channel indicators list verified available numbers with an accent-filled border for enabled channels and muted outlines for inactive ones. Setup uses only the current matching catalog and valid parsed selections; connected tabs use the accepted immutable Config snapshot, not another tab's draft. Keep full accessible and hover details when the compact footer clips; don't show stale indicators for closed sessions or bridges without catalogs.

- Adding a device route must update the independent bilingual navigation/icon contract in `tests/ui_contracts.rs`. MQTT CBOR/MessagePack wire fixtures must use literal protocol bytes or typed native numeric values, never serialize `serde_json::Value` through a foreign format: defmt-decoder enables arbitrary_precision, whose private Number representation is not a wire scalar. Cover negative, float and u64 boundary values, invalid/trailing bytes and depth limits without weakening the production decoder.

- Formal version-tag packages include the real Lua Worker on Windows, macOS and Linux. Use one workflow-wide JANUS_WITH_LUA value for test-time embedded license selection and package builds; only manual core-only preflights may opt out. The generated license catalog covers both payload variants, and packaging must reject a missing or empty worker when enabled.

- The RTT bridge and USB Direct connection cards use the same `connection_landing_card` Panel material helper as other device discovery cards. A raw theme surface token alone is opaque and hides the whole-window artwork, even at maximum component transparency. Test the real GPUI background refinement under window-scoped light/dark, ordinary translucent and Glass materials, preserving the no-artwork default; keep child controls on shared theme paths.
- Collapsed navigation tiles must expose their existing localized accessible name through the GPUI Kit native themed hover tooltip (including fixed Settings and update-ready text); expanded tiles retain visible text only. Do not simulate a custom popup in the status bar or duplicate route strings. Verify hover delay, pointer exit and removal on expansion in the real tile render for every route, both languages and themes.

- Bound protocol tabs place commands before live plots and CSV capture; command history remains last. Preserve the original simple-schema and invalid-binding layouts. Verify the order through the same section planner used to render the tabs.

- GH live charts use one strictly increasing decoded-record ordinal per frame, never the repeating wire Frame ID as X. For hover regression, compare exact source column values at the same projected X, including positive/negative offsets, independent Y axes, real zeros and absent fields. Do not treat a curve's displayed height as its raw value or search for nonzero readings to replace genuine zero or missing samples.

- Windows Setup and MSI destination choices retain separate per-user defaults and persist the registered path. Runtime update classification must validate installer marker plus actual registered executable/directory, not trust a marker alone; the old fixed MSI destination is the only legacy fallback. NSIS silent `/D=` is final and unquoted even when the path contains spaces (Rust raw_arg); MSI receives exact `JANUSFOLDER`. Reject relocation during upgrade and never remove user scripts/recordings/preferences. MSI WiX UI uses the actual repository license, not a placeholder. macOS PKG location customization is a distribution choice around a component package; verify expanded distribution and payload. DEB follows system paths, unlike portable TAR/ZIP/AppImage.

- NSIS relative jumps count expanded VM instructions, not source lines. Never use `+N` to skip a FileFunc macro such as `GetParent`; the fresh-install path must jump to a named label, leaving PreviousDir empty. Distinguish directory validation from writability errors. The disposable Windows native installer fixture job gates packaging before expensive Rust compilation.
- Windows runner stdout may use CP1252 even when installers handle UTF-16 paths correctly. Native fixture diagnostics must escape Unicode for logging, never alter actual command arguments.
- NSIS GetFullPathName additionally requires target existence and clears its output on a new directory. Use the Unicode Win32 GetFullPathNameW lexical API with separate buffers and checked lengths for all destination/registration paths, optionally GetLongPathNameW for existing aliases. Reject relative/device/root paths before writing; normalize trailing slashes and keep invalid path, relocation, collision, and unwritable failures distinguishable.
- Native MSI fixture diagnostics must print the exact command before launching and dump Installer verbose logs on timeout as well as nonzero exit status. Test the positive install lifecycle before negative same-root tests so a service/runner issue does not hide which stage was reached.
- `msiexec` is not a normal argv parser: quote only the MSI public property value (`JANUSFOLDER="C:\Path with spaces"`), not the entire `KEY=value` token. Native runner verified the latter hangs before installer logging and the former installs in under a second. Rust must use raw_arg with a validated path, and test both implicit and explicit major upgrades. NSIS `_?=` synchronous fixture leaves its own uninstaller EXE by design; do not loosen fresh-install collision checks to accommodate that fixture.

- GH live plot preset construction must use the ordinary four-trace cap: split the five legacy algorithm slots over two charts, and reserve HRV algorithm slots 0–5 as four RRI traces plus confidence/count. Never infer nonzero values from nearby samples or convert live missing values into zero. Linked algorithm-chart readout shares only the exact source ordinal; the sibling gets a vertical guide and no synthetic pointer Y. Normal legend text is measured by layout and can wrap; bound extreme labels with ellipsis and retain full-name tooltips. Verified against the user's private HRV recording at the source frame; never commit recording data.

- The in-chart cursor readout overlays the plot: use one translucent theme surface (alpha 160/255) rather than an opaque surface or a fully transparent readout over crossing curves. Keep trace colors, raw values, cursor coordinates, and linked-X behavior unchanged.

- The Desktop checks workflow uses one matrix runner per Windows/macOS/Linux target for all tests and optional release packaging. The single Ubuntu preparation job generates locked licenses and validates/snapshots official tag policy; Windows native installer fixtures run before Rust tests. Only official tags or explicitly requested manual branch package builds build release bundles. Protected signing and publish permissions remain separate. Clean only the CI-owned `target/debug` after tests and known macOS release intermediates after linking; preserve exact binaries, catalog and lock.
- CI package artifacts use stable run ID + exact event SHA + platform names, not the current workflow attempt. The internal provenance record must bind the verified checkout commit, workspace version/tag, Lua flag, platform, manifest hash and producer attempt (positive, no later than the current attempt); the signer/publisher require the exact trusted gate platform groups, all actual file hashes, and current signatures. Reuse only verified same-run successful platform artifacts on a partial retry; overwrite only that same job's artifact. Provenance is never shipped as a public asset. Manual/tag runs are never cancelled by superseded ordinary branch/PR checks.

- Official release matrix successes normally require all three platforms. An independent read-only Ubuntu eligibility job may permit a Windows/Linux-only signed tag exclusively when the actual latest Mac Actions job is cancelled with zero steps, no runner, the exact hosted-runner acquisition failure and corresponding ARM64 capacity notice. Explicit user cancellation, actual failures or incomplete evidence block release. Stable artifacts/provenance and exact signature sets remain mandatory; never reuse cross-run assets or amend published releases. Mac update discovery may skip entirely absent Mac assets only with complete Windows/Linux asset metadata; incomplete Mac assets and bad signatures must not be hidden behind fallback.

- Public release version changes must update the workspace and only its matching Janus lockfile entries, with bilingual release notes covering all changes since the last published release. Preserve unsuccessful historical tags and notes; never recycle or move a tag. v0.4.2 incorporates unpublished v0.4.1 changes, with normal branch CI before creating the new release tag.

- CSV GH-RPC and GH-uProtocol recording directories use uppercase function keys (for example `DATA`, not `Data`). Fixture cleanup and path assertions must use the exact canonical spelling on case-sensitive filesystems; do not change production naming to accommodate Windows-only assumptions.

- JCAP v2 captures only original typed `DeviceEvent::Transport` Data events for the correct session epoch, not the mirrored legacy Packet/GATT/MQTT projections. Preserve empty notification/message payloads, actual source sequence and route metadata; legacy DAT/LOG remains compatible. Never complete an interrupted capture silently. A single bounded append-only writer owns partial+final names, per-record CRC and stream SHA-256 footer, no replacement or destructive recovery. Keep source identity across indexed seek/preview/export; only explicitly accepted recovered prefixes can be exported. Replay is offline and must never attach devices, invoke sends, grant MCP/Lua capabilities, or reuse live routing. Keep source bytes, displayed preview and bounded export distinct.

- The capacity-one transport wakeup is an edge hint shared across device epochs, not a delivery/ACK identity. L0 Opened state and byte totals may lead actual queue publication. At the timer-priority regression barrier wait for the exact epoch's dispatched Opened and fixture-only actual L0 queue waterline before submitting/expiring the timer; demonstrate an unrelated wake while the timer queue is empty. Do not change FIFO or loosen Rx-before-Tx assertions to accommodate OS scheduling. Test-only queue observations are enabled through the UI dev dependency, not production permissions. Run workspace formatting with named first-party packages as CI does; cargo fmt --all also touches vendored path dependency sources.

- UDP is a distinct typed transport despite sharing the TCP / UDP rail and workspace. A bind is local socket admission, not a remote connection. Preserve Boundary::Datagram and Route::UdpPeer, including empty payloads; TX always targets the explicit fixed unicast endpoint, never the last sender. Receive-only refuses send. The passive parser finishes every datagram, and multi-source fields are peer-qualified. JCAP appends transport/boundary/route tags without reassigning old tags; no legacy DAT/LOG flattening or replay transmission. Do not map UDP to TCP identity, old MCP/Lua grants, or automation. Keep new UDP history/protocol drafts in separate versioned files so an old strict decoder can still read its TCP/MQTT history after downgrade. Network loss cannot be inferred from application packet counts.

- Full UDP GPUI workspace fixture (real sockets plus form and terminal rendering) overflows the ordinary libtest stack in unoptimized Debug builds: Windows STATUS_STACK_OVERFLOW and Ubuntu SIGABRT reproduced, while the exact Debug binary passed all assertions with an isolated 8 MiB stack. Keep the explicit named 8 MiB test-only worker, replicate pinned GPUI sync test macro setup/teardown and propagate panic; never change the production renderer, global CI stack or ignore this fixture.

- UDP protocol payload cap 65,507 is not an OS/socket/path delivery guarantee. Darwin actual sendto errno EMSGSIZE (40) can reject a valid-size packet before Janus receives it. Keep the native IPv6 fixture exact on Windows/Linux; only real Darwin EMSGSIZE may take the 8192-byte exact bidirectional fallback, after proving the actual production SendFailed with no success count or retry. Do not change sysctl, split datagrams, blanket-skip platforms or swallow other errors.

- Modbus read transactions claim the exact open SessionKey before submitting a read ADU. Claim only an ordinary fresh UART (confirmed serial framing and no previous raw write admission) or ordinary outbound TCP in Raw mode; block direct/control/automation/agent writes, not unrelated sessions. TCP transaction IDs are monotonic from 1 with no wrap. Do not accept zero/future frames as stale; only verified structurally valid earlier nonzero replies. Failure/timeout/uncertain framing requires reconnect, never retry or scan. RTU uses host-observed inter-request silence from a completed reply, length/CRC/deadline, not host chunk timestamps as proof of physical t1.5/t3.5. Keep the virtual COM opt-in fixture hardware-free in CI.

- Modbus write authorization is local and one-time: immutable exact session/binding/receipt/request/timeout preview, 30s TTL, no queue admission or TID reservation until explicit confirm; validate after waterline and frame preparation, then recheck deadline under L0 progress lock immediately before the default-stream queue. Successful same-session raw writes or mutating control admissions invalidate previews; read-only modem status and unrelated sessions do not. An already admitted write cannot be revoked by timeout; no automatic retry and never claim read-back from an echo. RTU FC05/06 requires echo-free adapter. Simulator is isolated in-memory localhost TCP only, maximum four peers, default external read-only, explicit Start/Stop/allow-writes, atomic multiwrite; not a device or hardware bridge. Keep virtual tests explicitly opt-in and never substitute physical ports.

- v0.6.4 diagnostics: report typed finite metadata only at the terminal owner; preserve one causal incident through L0 completion/fatal error and L1 legacy UI projections, never persist arbitrary SDK strings or business payloads. A projected GH/RPC timeout is an `awaiting_reply` observation, not a terminal failure, particularly while timely events await budgeted draining during close. Windows J-Link driver inspection must match the exact VID/PID/serial and debug interface (not composite parent/adjacent CDC), remain read-only and nonblocking to connection admission. Keep distinct bounded high-priority log capacity and real file tests. Restore unrelated vendor rustfmt changes; format workspace members explicitly.

- Windows test fixtures: if an executor supplies the AppContainer sandbox TEMP path and ordinary CreateDirectory fixtures return OS code 5, set TEMP/TMP/TMPDIR for the test subprocess to an explicitly created writable local test directory (e.g. target/stability-v043-tests/v064-temp). Do not weaken live storage/reparse permissions to make tests pass. Help catalog chapters register exactly source-order H2 headings; H3 subsections remain content rather than chapters.
- v0.6.5 typed agent sessions: `PlainStream::new` starts PlainText; newly sealed Modbus/UDP sessions must initialize RAW before publishing attachment, not try to unbind a protected or user-owned connection later. Generic API rejection alone is insufficient: irreversibly seal exact L0 owner before exposure; recheck typed token, lease/run, per-call deadline and MCP owner wall-clock trust/generation inside the progress-lock admission path. Do not hold authorization mutex while entering transport locks. Observe exact bounded L0 watermark before interpreting projected transaction timeout as terminal. Old direct mask bits and level presets must not implicitly grant newly added capability bits; migrate old persisted mask only within its original range.
- Lua sandbox intentionally removes helpers such as `string.rep`. To exercise maximum binary payload in a real Worker, construct a bounded string by doubling and slicing; changing the sandbox to satisfy a fixture would widen the production execution capability. Whole UDP datagrams distinguish empty payload, absent packet, and over-budget omission/overflow; do not truncate a datagram or infer destination from active RX.
- Actual resident HTTP fixtures must mirror the production boundary: `Listener::serve` gives the auth callback the bare bearer token, whereas `LocalAuth::authorize` requires the complete `Bearer ...` string. Preserve token secrecy and strict verification. A revoked socket can take TCP's 2 s Windows read timeout to finish closing; assert authorization and route removal immediately, then exact-key EOF/no bytes within the existing 5 s fixture bound while another owner remains live.
- Running the actual Lua Worker fixture requires `cargo build --release -p janus-automation-lua --features worker --locked`; without the required `worker` feature Cargo may build only the library and leave a stale executable. Verify paired API handshake before interpreting a failure. GPUI 0.3 deterministic test scheduling rejects external-thread wakes from a real Worker/HostLink; enable `background_executor().allow_parking()` only for that explicitly opted-in real IO fixture, retain real packet/response/cleanup assertions, join workers/peers and release own sockets before forbidding parking and normal scheduler teardown. Do not relax regular deterministic tests or production behavior.

- J-Link 官方驱动兼容需将原厂 SDK/DLL 权限、版本 ABI、pre-open 固件禁更新、attach 不 reset/halt 与 close 不自动 go 都分别核实；Device 选择可能自动 attach，不能仅在 Connect 前设置。没有证据不得自动打开实际 DLL，不把合成 Mock 或 TCP socket 作为硬件通过；关闭失败不能因重复 close 被伪报成功，任何无法确认 write ACK 不自动重试。研发阶段 contract 单独测试，未发布接入必须对用户明确。

- v0.6.6 RTT: locked probe-rs 0.32 JLinkFactory wraps nusb 0.2.9 into io::Error::other, erasing original cause; only exact known incompatible claim text plus unique healthy SEGGER PnP binding and old claim release qualify, not generic USB/busy/permission/attach failure. Vendor START may consume Up, so do not use in metadata-only inspect. ELF/AXF resolves off UI and shows hex address, keeps valid defmt source only; cancellation/error must invalidate old address. Discover standard locations and only exact official SEGGER InstallPath / J-Link SEGGER uninstall InstallLocation records in HKLM/HKCU 32/64 views; registry hints are untrusted, never execute uninstall strings or scan the disk. A unique safely verified machine-current candidate wins; dedup by physical file identity, reject conflicts. Registered custom paths may be on fixed non-system drives, but keep fixed/local/reparse/ACL/version/signer/runtime identity and dynamically locked hash checks in both processes and mapped-file guard. Logs use source category only, not raw paths/registry values. Worker verifies installed exact version+signer/runtime identity/hash; no driver/reset/halt/firmware changes or private probe serial/path in Git. Software DLL version differs from probe hardware; SEGGER and probe-rs chip names may differ. Keep actual opt-in hardware tests isolated and ordinary CI hardware-free. Use Cargo target scratch and per-child TEMP/TMP for mock ABI fixture.

- v0.6.7 RTT modes: Auto = existing strict Windows x64 fallback only; on POSIX Auto must use probe-rs, never load native. Explicit ProbeRs never falls back; SeggerNative must be local, reviewed and available, requires core0/aligned explicit control block address and chosen channels, no metadata-only Read channels or Auto/Quick address. Bridge remains explicit and isolated. Unix native only fixed protected version 9.80 profile: Linux x64/arm64 /opt/SEGGER/JLink_V980/libjlinkarm.so with bounded same-dir symlinks, root-admin trust (not independent SEGGER signature) and ELF/architecture/dependencies; macOS x64/arm64 /Applications/SEGGER/JLink_V980/libjlinkarm.dylib with exact Apple Developer ID Application certificate organization SEGGER Microcontroller GmbH, strict path/ACL/architecture/imports, no invented TeamID. Parent/child pin and recheck actual file identity+SHA256, runtime version 98000, fail closed on unreviewed path/version, no arbitrary custom Unix paths, install or gated download. Preserve source-only/no payload logs. POSIX software fixtures are not physical USB or actual vendor library acceptance; don't claim such support as production-proven.

- Unix RTT Worker: socketpair peer credentials must be checked against the parent and executable file identity; mark inherited IPC close-on-exec and bound joins with explicit parent socket shutdown on stalled descendants. A clean child exit alone cannot confirm Close. Full native signature/hash verification occurs at key boundaries, not per export. Debian OS-level C socketpair/fork fixtures confirmed this behavior; actual Rust target CI remains required.

- v0.6.8 Modbus remote write: persistent pending approval guards must bind the exact typed run and owner trust, not the shared MCP binding cycle; unrelated-client toggles cannot cancel another client's ticket. Dedicated TCP write previews display the actual connected numeric peer, not merely a DNS/alias; source comes from trusted host code. UI approval is two deliberate actions on the active primary window, with an immutable ID, no remote confirm method; local simulator mutations check a process-unique generation even if it is restarted on the same port. GPUI offscreen approval tests must activate the window via platform fixture and assert it, never relax the production guard. On this Windows host the same Rust file fixture failed create_dir with code 5 using C-drive TEMP, then passed with isolated TEMP/TMP under the repository target drive; choose an authorized temporary directory for the process, no ACL or data-security bypass.

- Remote Modbus GPUI approval fixture: create its 60-second isolated test grant after the real window is built, activated and focus verified, not before expensive debug setup. The original 10-second grant expired before begin in concurrent CI on all three OSes; a controlled 11-second pre-begin delay reproduced the same failure locally and passed when the grant began after readiness. Never extend production write ticket/L0 deadlines or relax the active-window guard for fixtures.

- v0.6.8 Windows SEGGER discovery: eliminate a fixed software-version whitelist, not safety gates. Canonicalize case-insensitive directory names one ancestor at a time, pin/reopen the same file identity and hash, reject reparse/UNC/untrusted ACL, test standard/registered paths. WinVerifyTrust's actual verified signer chain must match the reviewed issuer and exact SEGGER identity with code-signing EKUs, not arbitrary Subject or a fixed leaf/version. Verify native PE exports/imports and same-module mapping, actual file/runtime version, pre/post safety commands and firmware match before attach. Older 7.94i installed DLL maps the interface and reports 79409; failure of a required safety setting stays an explicit error. A successful mapping is not hardware acceptance. The v0.6.8 follow-up also replaces the fixed POSIX release profile with trusted official dynamic discovery; see the current rule below.
- Live Windows app-log visibility requires file metadata sync, not just buffered write/flush: initialize slots with sync_all, sync Warn/Error, batch lower levels from first dirty record with a bounded idle wake (~400 ms), account for uncertain persistence distinctly and do not replay records after a sync failure. Preserve old log ownership/security/rotation limits.
- Reuse the original TCP GPUI Kit InApp BottomRight notification for actual operation outcomes. Emit at completion/accepted generation, never per render or every invalid keystroke; preserve persistent status, safety confirmation, data transcript and field markers. Queue bounded by exact window/owner, retain diagnostic ID, dedup same incident only. Hidden tray defers delivery without foreground activation. Verified update Ready action carries exact generation/tag/attempt and invokes the same original restart guards only on an explicit user click.

- v0.6.8 app-log layout: directly under the existing log/app directory use fixed janus-NN-NN.log segment names and distinct janus-NN.owner lock/marker for eight slots × four 1 MiB files. Verify exact new marker, file identity/header, protection and exclusive slot lock before reuse; any foreign same-name collision rejects that slot. Never scan/reap arbitrary files, migrate/delete diagnostics-v1, or overwrite legacy/foreign log files. Keep live sync and bounded loss/uncertain accounting independently.

- Do not introduce arbitrary hardcoded external API/DLL version allowlists, device models, installation paths or assumed platform capabilities. Prefer official discovery, runtime capability checks and protocol negotiation, with actionable failure diagnostics. Any genuine protocol/ABI compatibility boundary, security/trust/signing requirement, capacity/timeout budget or demonstrated platform limitation must cite its actual rationale and have a regression test. This rule never authorizes weakening safety or trust verification to force compatibility.

- v0.6.8 portability follow-up: accept any nonzero u32 serial baud-rate configuration with driver/acknowledgement/readback authority (RFC2217's four-octet field reserves zero for a query); do not add a generic 4M limit (e.g. [FTDI FT232H datasheet](https://ftdichip.com/wp-content/uploads/2024/09/DS_FT232H.pdf#page=20) documents 12 Mbaud). RTT manual 1–50000 kHz follows SEGGER documented interface rates and [low-speed troubleshooting](https://kb.segger.com/J-Link_Troubleshooting); locked probe-rs 0.32.0 J-Link speed setter rejects zero and rates >=0xffff kHz and checks the probe-reported maximum, Auto stable 4000 kHz policy remains intentional, lower bounded trials down to 1 kHz only on supported/recoverable conditions. Catalog size (255 descriptor positions, indices 0–254 because 255 is reserved) is separate from active Up reader budget (16 for bounded independent polling), retain sparse IDs and never poll unselected channels ([SEGGER RTT](https://kb.segger.com/RTT) buffer counts are firmware configurable). V5 private IPC uses role/opcode-specific length caps; Catalog reply can grow within its exact fixed mathematical bound, not other payloads or old wire peers. POSIX verified official JLink aliases/directories only: same protected file identity/hash/ELF-Mach-O/dependencies/signer where applicable and required ABI before worker GetDLLVersion. Versioned hints follow [SEGGER software pack versioning](https://kb.segger.com/J-Link_/_Flasher_Software_Pack_Versioning) and strictly match; a unique trusted standard physical versionless install may report actual valid positive runtime version without arbitrary metadata whitelist. Mandatory safety settings and target state protections unchanged. MCP legacy proposals use valid calendar revisions and standard counter-offer of the actual implemented version per [MCP lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle#version-negotiation) and [protocol-version header](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#protocol-version-header); subsequent explicit headers/owner sessions strictly match; modern stdio path remains independently negotiated and no new permission is derived from version.

- RTT explicit reset/reconnect: normal inspect/open/attach/reconnect paths must remain non-resetting. Only an admitted connected session declaring actual probe-rs target-reset capability may receive the local human-confirmed one-shot action; no Native/Bridge reset based on export presence, version guessing, or unverified ABI, no MCP/Lua reset or self-confirmation. Snapshot exact live session/probe/target and effective backend, reject stale confirmations or busy/queued work, then seal admission. Do not carry old queued bytes, tasks, authorization, recordings or parser state into the fresh session. Reconnect only after confirmed reset and clean close/release, never auto-repeat reset on lost ACK, unknown outcome or failed reconnect. Distinguish reset completion from fresh connection and actual post-reset traffic. Physical reset tests remain explicit opt-in only for the separately authorized, exact idle lab fixture; no private identities, generic device reset, firmware flashing or claimed Native/Bridge/hardware coverage from software tests.

- RTT reset: SDK acknowledgement and new traffic are not proof of firmware reboot. A real authorized nRF54L15 test showed uninterrupted application uptime despite a successful probe-rs system-reset request; keep reset method explicit, no retry/fallback, and physical acceptance requires fresh boot/uptime evidence (including post-request PING/PONG, exact probe and release).
