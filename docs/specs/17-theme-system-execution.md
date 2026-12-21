# 17 · Janus 主题系统：执行计划与放行条件

> **2026-12-14 10:23 UTC+8 工作区用色边界**：工作区底、卡片、状态栏和通用控件静态面使用浅色、深色、深灰三套中性层级，不跟随窗口材质或强调色改变色相。显式背景色调只作用于标题栏、侧栏和圆角外侧的同一外框；「与工作区同色」由外框匹配中性阅读面。强调色留给选中标记、键盘焦点、主要操作和确需强调的前景。曲线、状态颜色仍遵守各自语义。保留 v1 偏好及显式背景图片，日志和图表保持不透明；打开高对比后仍优先可读性。验收须在相同窗口与材质切换不同强调色，对比无内容区域和静态卡面像素应不变，主操作或选中标记应有实际颜色变化。Arke 的显式色调可轻染阅读面，Janus 此处按用户要求不复制微染。

> **2026-12-14 09:50 UTC+8 外观决策（覆盖本文旧控件布局）**：外观首屏只保留浅色、深色、跟随系统三张模式预览。取消独立主题预设区，色调预设统一放在背景质感卡片下的「背景色调」，单独选择时不改模式、材质、强调色与高对比。主题族资源和旧 JSON 兼容逻辑仍保留，后续不得以主题族为由重新引入独立预设界面。

状态：**第一批实施已启动，未完成主题全量验收。** 12 月 14 日用户要求优先修复既有设置不能生效；G0 继续约束原型的验收结论，不再阻塞实际主题修复。范围为 L3 和本地偏好，不依赖真实硬件、L0–L2 或网络。

**顺序：** [原型及补漏队列](../upgrade/16-ui-parity-queue.md) 的顶栏、参数弹窗、Tab 交互 → 已有外观即时应用（TH-00）→ TH-01 至 TH-06 增量。后两条线分别取证并继续，互不冒充通过。

- G0：核对 [115 项场景台账](../upgrade/16-ui-parity-scenes.csv)。每个适用场景都要有实际窗口证据、指定交互测试、独立验收；隐藏绘制、局部通过及测试总数不能替代。
- 每个 TH 工作包分别测试、提交、拍最新候选的受影响界面，交未参与实现的新审查者比对，记录提交、实际测试和未覆盖项。不得用旧截图验收新构建。

## 1. 现状与收敛点

路径除资源外均相对 `crates/janus-ui/src/`。这是基线事实，不是新系统已实现的声明。

| 入口 | 已有能力 / 风险 | 处理 |
|---|---|---|
| `assets/themes/janus-light.json`、`janus-dark.json`；`ui/mod.rs` | gpui-kit ThemeConfig 的 Snow / Ink；Rust Tokens 另存色值，测试对照，已有亮度、强调色修正和部分状态用例 | 保留这对基础色，JSON 为正常运行唯一配色源；将现有测试扩为所有主题与实际组件。仅加载失败时允许内置不可变安全色 |
| `theme/{presets,tokens,material}.rs` | 七个预设 light、dark、dark_gray、blue_acrylic、green_acrylic、purple_mica、amber_mica；预设 JSON 主要是元数据，不能据此认定壳层/控件已着色 | 原标识作兼容别名；用统一解析结果生成 GPUI 组件色、自绘 token、图表色、标题栏参数，不保留第二套可变状态 |
| `pages/settings/{visual,appearance,preferences}.rs` | 系统/浅/深，九个入口（浅、深、深灰、蓝、绿、紫、琥珀、自定义、高对比），十个重点色，自定义色和底色，四材质；目前背景混色不是系统透明；颜色可能被约束 | 保留入口与本地化；卡片改读实际主题预览，明确原值、生效值和原因。图标统一使用已有 Tabler Icons 适配，不使用预设 emoji |
| `lib.rs` 的 `WindowOptions`、`shell.rs`、`components/title_bar.rs`、`theme/material.rs` | 活跃壳层和标题栏有不透明表面；旧 `title_bar.rs` 的样式或 `appears_transparent` 不能证明系统材质生效；材质枚举顺序不等同现有设置下标 | 窗口级适配只保留一个所有者；检查实际渲染链，避免不透明根层完全遮住背景。见 §4 |
| `pages/settings.rs`、`pages/settings/storage.rs` | 按分类草稿、应用、显式保存；本机 preferences-v1.json 有容量、版本、revision、互斥锁、同步与替换保护 | 迁移而不是覆盖旧文件；一个持久化入口。新版本不能将主题导入变成对全量偏好的写入 |

[旧主题设想](13-themes.md) 只作视觉参考；Smoke 是模态遮罩，不是第六个窗口材质。旧清单中的文件名不是已交付主题。

## 2. 数据契约与迁移（TH-01）

**两个版本域分开。** 主题包定义颜色、默认材质、图表色和可读名称；本机偏好记录选择与覆盖值，不保存生成后的 token、硬件状态、当前壁纸或临时回退。下例是目标契约，不是现有资源格式；实施时在资源目录交付版本化 JSON Schema、合法样本及故障样本。

~~~json
{
  "schemaVersion": 1,
  "id": "azure",
  "label": { "zh-CN": "海蓝", "en": "Azure" },
  "material": "mica_alt",
  "variants": {
    "light": { "base": "snow", "accent": "#1265D7", "background": "#DFEEFF" },
    "dark":  { "base": "ink",  "accent": "#85BDFF", "background": "#152434" }
  }
}
~~~

- 每个主题包必须同时提供 light、dark。发行目录至少保留六个主题族：`janus`（Snow/Ink）、`slate`、`azure`、`jade`、`violet`、`amber`。分别建议默认 Solid、Mica Alt、Mica Alt、Glass、Mica、Mica；历史预设导入时保留原有材质覆盖，不以新默认覆盖旧选择。自定义是复制后可编辑的主题，不能改写内置资源；高对比是跨主题策略，可直接从原高对比卡启用，不重复造一份互斥主题。
- `base` 只允许指向内嵌 Snow/Ink 对应模式，禁止路径、URL、递归继承、脚本和远程资源。变体可选 `colors`（预定义键白名单：背景、表面、正文、次级、边界、重点色前景/悬停/按下、选区、焦点、成功、提醒、错误等语义，实际清单在 Schema 固定），`chart`（8 个通道色）。缺省项从基色推导，禁止同一语义既有专用键又在 colors 重复。颜色仅 `#RRGGBB`；不得通过 alpha 绕过对比判定。
- 主题 id 按 `^[a-z][a-z0-9-]{0,47}$`，碰撞拒绝或另存新 ID，不以本地化名称定位。UTF-8、单文件至多 64 KiB、限定字段和层级；未知版本、重复键、未知色名、缺变体、越界、重复 id、无法满足对比均拒绝并定位 JSON 字段。导入只在本地校验和预览，明确确认后再写；导出只含可移植主题，不含用户目录、设备/历史、凭据、MCP、窗口内容或本机能力。自定义包作不可变版本保存，本机引用 id + 内容摘要；先写包成功再提交偏好引用，失败不产生悬空引用，原快照可恢复。

~~~json
{
  "version": 2,
  "revision": 1,
  "appearance": {
    "themeId": "azure",
    "mode": "system",
    "overrides": {
      "azure": { "material": "mica_alt", "accent": "#00765F", "light": { "background": "#EFF6F5", "opacity": 85 } }
    },
    "uiSize": 14,
    "compact": false,
    "reduceMotion": false,
    "highContrast": false
  }
}
~~~

这是偏好**局部示例**；完整快照还必须有所有非外观分类。覆盖以主题 ID 隔离，`null` 不作颜色；清除覆盖删除该键。先取当前模式变体，再叠加该主题通用覆盖、该变体覆盖，再应用系统及用户辅助功能约束，最后做实际材质选择与对比检测。模式只接受 `system/light/dark`，材质只接受 `solid/mica/mica_alt/acrylic/glass`。系统高对比优先于应用设置，使用系统语义色，不篡改系统首选项；用户高对比不得降低系统要求。系统切换只更新 system 模式的明暗；辅助功能策略在固定明暗下仍生效。所有窗口同一版本更新，渲染失败回到上个有效快照。

**v1 → v2**：启动时有 v2 则仅按 v2 校验；无 v2 才从 `%LOCALAPPDATA%/Janus/preferences-v1.json` 读入内存，不自动改盘。v1 的 theme 下标 0/1/2 分别为跟随系统/浅色/深色；材质按旧控件下标 **0 Solid、1 Mica、2 Acrylic、3 Mica Alt**，不可按枚举声明顺序转换。按冻结的旧十色表解析 accent，custom_accent 优先，保留 custom_background、opacity、contrast 等；没有可靠主题 ID 时选 janus + 明确覆盖，禁止根据近似颜色猜主题。旧预设字符串通过固定别名表单独迁移。首次显式保存写 `preferences-v2.json`，保留 v1；对迁移源和目标做并发校验。损坏、未知版本、被占用、路径不可写或过期 revision 不覆盖原件，显示原因并保留草稿；未知或丢失的主题显示安全色及恢复入口，不能静默重写选择。测试用隔离临时目录，禁用真实用户配置写入。

## 3. 设置与动作契约（TH-02、TH-04）

沿用唯一设置 Tab、左侧分类与分组行；主题族、明暗选择、重点色、材质分开。卡片缩略图显示该主题真实配色，选中同时用文本/图标和边框表示。标题栏快捷切换与设置共用状态源；存在未提交外观草稿时让用户选择保留草稿返回、放弃草稿再切换或取消，不静默覆盖。

| 操作 | 可见反馈、边界与验收 |
|---|---|
| 选择主题族、明暗、重点色或自定义背景 | 当前分类出现未应用标记，预览含标题栏、Tab、图标、输入框、选区、错误、曲线和文字；不提前改变其他窗口。切走分类再返回保留草稿。每主题保留独立覆盖，切回恢复；「恢复主题值」只清该主题覆盖 |
| 自定义编辑、导入预览 | 支持十色和十六进制、字号 10–24 px、应用内背景混色 0–100%。0 表示底层应用表面，100 表示目标底色，不降低文字/控件/整个窗口 alpha。原型 40–100% 与基线不同，按兼容性保留 0–100% 并验证边界；系统材质若不支持强度调节不提供虚假系统滑杆。无效输入就地标注原因，禁应用、禁保存 |
| 调整材质、高对比或减弱动效 | 预览注明模拟或原生；同时显示「选择 / 实际生效 / 原因」。高对比强制纯色，禁用不适用的透明和自定义背景控件但保留请求值；系统或用户减弱动效时取消非必要过渡。Windows 能力改变后重新判定，不修改存档 |
| 放弃修改 / 恢复默认 | 前者仅当前分类退回 applied，后者仅当前分类重建默认草稿，二者都不写盘；关闭含脏值的窗口须可取消、放弃或显式保存，不能跨分类暗中提交 |
| 应用 / 保存到本机 | 应用只提交当前分类至本次运行；保存验证当前分类并写「全部已应用值 + 当前分类有效草稿」，明确显示范围，不包含其他分类未应用值。已应用而未落盘仍可保存。写失败既不假报成功，也不把未提交项当成已应用。仅保存后重启恢复 |
| 主题丢失或导入失败 | 原有会话、主题和磁盘文件保持；显示具体问题和重新选择入口。诊断只记录主题 ID、版本、平台和回退原因，不含个人数据 |

**其他设置不得随主题漂移。** 对 `settings`、`settings-custom`、`settings-language`、`settings-terminal`、`settings-serial`、`settings-data`、`settings-plot`、`settings-shortcuts`、`settings-about` 逐一取景。覆盖以下隔离检查：

- 保留界面字号、紧凑度、侧栏独立的收起/展开状态、窗口大小与焦点；中英、日期分隔、UTC/本地、12/24 小时与毫秒不可重置。切换主题时不得关闭编辑器、重连设备或改变 Tab。
- 终端字体/字号、文本与 HEX、行尾、时间、仅接收/混合收发、换行及自动滚动保持，校验选区、复制内容和可见滚动位置。连接默认速率/帧/流控、BLE/TCP 超时及 MQTT 保活不改。仅新会话生效的设置不得强灌给现有会话。
- CSV 表头/跳行、统计、联动、时间窗口、图表通道/样式/轴/偏移、导出保持；数据目录、行数、分段、二进制/字符串勾选保持。快捷键和关于只读项只换样式。MCP 离线面板、授权到期、掩码和告警可读，任何授权不得随主题保存、复制、重建或续期。

## 4. 窗口材质边界（TH-03）

将 `requestedMaterial`、`effectiveMaterial`、`provider`、`fallbackReason` 分开。技术基线为 gpui-kit → gpui-pre / gpui-pre-windows 0.3.16。先验证窗口交换链与根表面的透明合成能力，再接入目标 HWND；`appears_transparent` 仅涉及装饰，不证明内容层透明。若后端不具备透明合成条件，必须明确回退，不能以调用成功、标题栏换色或半透明色块认定系统材质生效。

| 设置项 | 实施策略与边界 |
|---|---|
| 纯色 Solid | 支持系统背景属性时显式 `DWMSBT_NONE`，不能用 AUTO；其余平台使用不透明应用表面，清理上一种效果 |
| 云母 Mica | Windows 11 build 22621+，`DWMWA_SYSTEMBACKDROP_TYPE` → `DWMSBT_MAINWINDOW` |
| 云母变体 Mica Alt | 同一公开属性 → `DWMSBT_TABBEDWINDOW`，验证双行标题栏与 Tab 下的真实层次 |
| 亚克力 Acrylic | 同一公开属性 → `DWMSBT_TRANSIENTWINDOW`，系统将其用于临时窗口；Janus 主窗口仅明确选择后启用，不作默认。导入或迁移保留请求，不静默升级为原生透视效果。不得采用私有 CompositionAttribute，也不得将 GPUI 的 Blurred 标为原生亚克力 |
| 玻璃 Glass | 明确标记「应用内玻璃」，以应用内渐变、高光边缘与不透明阅读层构成独立效果；不得截取桌面，不承诺背景模糊。Windows 8 起旧版模糊 API 不再产生相应模糊效果 |

平台依据：[Microsoft 系统背景类型与最低版本](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)、[窗口属性](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute)、[旧版模糊接口限制](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmenableblurbehindwindow)。对于原生请求，在日志中区分不支持、未获显式启用、透明合成不可用、系统策略限制、调用失败和属性已设置但视觉未证实；至少记录生效提供者、属性返回值及必要的属性回读。属性回读与视觉证据不可互相替代。

优先保证文字和操作区域可读。材质仅放在受控背景层；终端、表格、图表和弹层可用不透明阅读表面，标题栏、侧栏、工作区保持层次。系统不支持、禁透明、高对比、远程限制或渲染失败时回退可读的 Solid，记录原因。原生与模拟的支持范围、允许的 API、版本和失焦表现按技术评估逐项验收；恢复可用时按原请求重新渲染。禁止修改用户系统透明度、壁纸或对比度开关来制造测试结果。

## 5. 可计算的可读性门槛（TH-02、TH-05）

以 W3C WCAG 2.2 的数值作为原生桌面产品验收基准，不宣称通过整体无障碍认证。

- [普通文本 1.4.3](https://www.w3.org/TR/WCAG22/#contrast-minimum)：正文、次级说明、占位、状态、提示、选中文字、日志、坐标和图例全部按 **≥4.5:1**，即使大字也不在本项目放宽。应用内高对比正文目标 **≥7:1**，参考 [1.4.6 增强对比](https://www.w3.org/TR/WCAG22/#contrast-enhanced)。系统强制配色单独记录系统值和测量结果，不擅自替换系统色；未达内部目标则标记差异而非自动通过。
- [非文本 1.4.11](https://www.w3.org/TR/WCAG22/#non-text-contrast)：识别操作所需边界、选中状态、焦点指示、功能图标及必要图形与相邻颜色 **≥3:1**；装饰线和不活动控件不冒充强制要求。不活动控件仍需可辨且与可操作态明显区分。按 [1.4.1](https://www.w3.org/TR/WCAG22/#use-of-color) 提供非颜色信息：错误/告警带文字或符号，RX/TX 在混合视图保留文字，曲线有通道名、线型/标记和数值读取，不只靠红绿。
- [2.4.7](https://www.w3.org/TR/WCAG22/#focus-visible)、[2.4.11](https://www.w3.org/TR/WCAG22/#focus-not-obscured-minimum)：键盘焦点始终可见，不能被固定条、底栏或弹层遮没。产品额外要求 2 逻辑像素焦点轮廓或等效双环；暗、亮背景分别验证。
- [相对亮度](https://www.w3.org/TR/WCAG22/#dfn-relative-luminance)：对合成后的 sRGB 各通道归一化，x ≤ 0.04045 时 x/12.92，否则 ((x+0.055)/1.055)^2.4；L = 0.2126R + 0.7152G + 0.0722B；比值 = (较亮 L + 0.05)/(较暗 L + 0.05)。以原始精度判定，4.499 不得进位通过。透明层按实际渲染顺序合成后再验，不能用材质请求色、抗锯齿边缘或 JPEG 像素代替判定。
- 自动枚举文字/背景与控件/邻色配对，覆盖 normal、hover、pressed、focus、selected、error、warning、success；跨明暗、十个重点色、黑白极值及自定义近色、混色边界与中点。先推导可读前景和强调色，再提高阅读层遮盖，仍不通过则拒绝应用或回退安全色，提示哪一对不合格与修正值；不得无提示吞掉用户输入。对于不可穷举的动态系统材质，关键内容必须有可证明对比下界的保护层；否则用不透明阅读表面。每条失败报主题、模式、有效材质、组件状态、色对、实测值、阈值和回退结果。

## 6. 提交顺序、验证与交付

| 工作包 | 依赖与职责 | 最小可验收交付 |
|---|---|---|
| TH-01 P0 | G0 后：盘点冻结、Schema、资源目录、偏好迁移 | 六族双变体均可解析；旧七别名、四下标、各自定义色能迁移；损坏、缺失、重复 ID、并发、回滚与磁盘失败测试 |
| TH-02 P0 | TH-01 后：统一解析器与语义 token、组件适配、对比自动门 | JSON 改色后自绘和 GPUI 同步；消除活跃路径中相互矛盾的硬编码色；全色对报告与失败样本。不得在渲染热路径逐帧读 JSON |
| TH-03 P0 | TH-01 后可并行评估平台适配，合并依赖 TH-02 | 五种请求各有有效提供者或明确回退；切换、失焦/重新激活、最大化、跨屏 DPI、系统策略变更均有实证，不能用模拟成功代替原生成功 |
| TH-04 P0 | TH-02、TH-03 后：设置、预览、导入导出及标题栏 | 中英通用、键盘可达，§3 动作矩阵通过；预览和实际一致，跨主题覆盖隔离，重启可恢复 |
| TH-05 P0 | TH-04 后：全 UI 回归 | 九模块、各分类、子弹窗、禁用/异常、日志选区、四线与多图均使用有效色。检查绘图和滚动性能、无闪白/花屏、无设备副作用 |
| TH-06 P0 | TH-05 后：实窗矩阵、独立复核、缺陷闭环 | 可复现实拍索引、对比度机器报告、回退原因及独立结论。无未解决的适用阻断项，方可宣告对应主题通过 |

**实窗证据的覆盖方式：**

1. 明确生成目录清单，自动枚举 **所有发行主题族 × 浅/深 × 五种材质请求**（六族至少 60 个组合）。每个组合都拍同尺寸、同 Mock 数据的设置外观、混合终端选区、双图四线三个视图，检查实际差异及保护层；不能拿一张设置缩略图代替。每个自定义发行主题同等覆盖。默认组合另验九模块和全部设置分类；新增测试自定义主题至少包含最低/最高混色与极端重点色。
2. 每族验证跟随系统明暗双向切换、显式固定模式、应用高对比、系统强制配色、禁透明和减弱动效。原生可用和不可用两种环境各留证；受限主机的回退通过不等于材质已经验证。用隔离测试机或已有系统状态，不改个人桌面。对动态材质用受控深/亮/繁杂背景，比较同窗 Solid 对照；记录切换前后及失焦/恢复帧，避免截入私人内容。缺少适配主机写「待真机」，不得将未验项记为通过。
3. 每主题至少一次 880×560 紧凑、1024×720 标准、1280×800 宽窗，覆盖中英及 100%/150%/200% 实际 DPI；逻辑尺寸不等于物理缩放。切换时实测日志选择/复制、仅接收、焦点、悬停提示、窄窗弹层、图例和通道偏移，检查深色启动无浅色闪屏。使用 Mock 及临时配置；真实设备、真实用户文件或系统剪贴板内容不作为测试数据。
4. 每条索引包含候选 commit、二进制和主题资源摘要、OS build、DPI、逻辑尺寸、语言、主题与变体、请求/生效材质、提供者、原因、透明/对比状态、重点色请求与有效值、场景 ID、截图、交互结果、色对报告和独立验收意见。先核对窗口与画面场景再归档。状态至少区分「生效通过 / 回退通过 / 不通过 / 未验」，按产品能力汇总，不折算成一个通过率。
5. 合并前执行 `pwsh -NoProfile -File scripts/check-format.ps1`、`cargo test --workspace --locked --offline`、`cargo clippy --workspace --all-targets --locked --offline -- -D warnings` 和仓库 Windows Mock 冒烟，跑新增 Schema/迁移/颜色测试、逐组合实窗与交互检查。交付每个主题代表图、同主题五材质对照、异常与回退表，以及可追溯至新候选的验收报告。实现者不得自签验收。

### 12 月 14 日阶段结果与剩余验收

- 外观单页首屏包含模式和主题预设；自定义颜色、材质、字号、密度、减弱动效同页向下滚，不另进子页。更新已应用的界面字号和终端字体字号在当前运行生效，后者同时作用于已有终端的日志及输入；其余终端配置仍是新会话默认。
- 内置预设已用 `assets/themes/appearance-presets.v1.json` 与配套 Schema，并加入非法数据拒绝测试。有效值保留在现有 v1 偏好中。完整主题包的多模式变体、v2 迁移、主题导入导出和每主题覆盖隔离仍未交付。
- Solid 与 Glass 经真实截图和独立审核可区别。Glass 为应用内渐变和高光，不声称系统模糊。Mica/Mica Alt/Acrylic 实验探针在受保护的条件下收到 DWM 回读 2/4/3，清理回读 1；同色对照不能证明 DWM 视觉透出，默认仍为纯色回退。见 [原生材质探针](../upgrade/windows-material-probe.md) 及 [交互取证](../upgrade/16-ui-parity-queue.md)。暂不能声明原生三材质已验收，或全部对比度矩阵已达标。


### 2026-12-14 12:26｜五种窗口材质已用正常路径验收

- Janus 锁定 GPUI Kit 0.13.0 / gpui-pre Windows 0.3.16（不是 GPUI Fast）。[Kit 窗口指南](https://gpui-kit.com/zh-CN/docs/window/)与[组件主题和令牌](https://gpui-kit.com/docs/theme/)属于独立两层；窗口后端五值参见[枚举源码](https://docs.rs/crate/gpui-pre/0.3.16/source/src/platform.rs#3077)、[锁定 Windows 后端](https://docs.rs/crate/gpui-pre-windows/0.3.16/source/src/window.rs#936)。`WindowBackgroundAppearance` 是请求枚举，不是平台支持查询。Material 3 [独立扩展](https://github.com/mizorewww/gpui-kit-material)提供颜色、组件与动效，不提供额外的系统合成材质。组件局部背景模糊还是[上游提案](https://github.com/longbridge/gpui-kit/issues/3598)，因此现有 Glass 的渐变、高光是应用内真实绘制，不称为桌面背景模糊。
- `7d048dd`：普通 Windows 构建启用 Mica；显式选择桌面 Acrylic 后启用公开 DWM 的 `TRANSIENTWINDOW`，没有新增旧私有模糊调用。Mica Alt 仍是新安装默认。旧版保存的 Acrylic 若缺显式选择标记先用纯色，提示重选；高对比、策略不允许、无 DirectComposition 或属性失败同样清楚回退，保持用户请求和不透明内容区。原生请求采用 [Microsoft 公共 DWM 类型](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)，GPUI Kit 锁定实现 Opaque 的内部复位仍使用旧路径，不能说整条依赖链从未使用旧 API。
- `39cc107` 以实际运行时令牌检查 11,700 个设置组合，并额外检查 120 个便携 JSON 主题 RGB 投影。测量范围内最小值：普通文字 4.52:1，高对比文字 7.02:1，所选非文本功能边框/曲线 3.78:1；不是全界面像素级 WCAG 认证，不代表便携主题已可以导入或导出。
- `a69f6a4` 实拍：同台 Windows 11 build 26300，逻辑 1024×720 / 实际 100%，中文浅色与英文深色各 5 材质；不启用探针。Mica / Mica Alt / Acrylic 的稳定渲染帧为 SystemRequested(179)，Solid 为 Opaque，Glass 为 AppGlass。高对比实拍（浅色 Acrylic、深色 Mica）确认为 Solid，旧 Acrylic 显式提示重选。与同模式纯色相比，原生三种和 Glass 的 13,188 个空白侧栏样点全部变化，4,875 个阅读区空白样点不变。这是单台主机实际合成颜色的证据，不证明更换壁纸后随动，不等于更旧 Windows、macOS、Wayland 或全部 DPI 通过。
- 专用进程禁用 DirectComposition 后，Mica/Mica Alt/Acrylic 三个请求都保留但实际为 Opaque/Solid，原因 Renderer；真实窗口显示对应提示。未改系统设置。格式、严格 Clippy、55 个 Tabler 资源、373 项全工作区测试（2 项硬件忽略）和中英文各 78 个隐藏 Mock 视图均通过；独立 6.3 Astra 复核实拍与请求/读回边界。

### 透明框架与 GPUI Kit 选项的最终映射

- `f177c05`、`2f0d1de`、`ab9f8e3`：追加「透明」材料索引 5，不重排旧偏好。显式选择后用预乘 alpha 透明框架，公开 DWM 背景设为 NONE，不使用 GPUI Windows 旧的 Transparent / Blurred AccentPolicy 调用。桌面 Acrylic 仍需显式启用，诊断模式不绕过。内层、状态栏和弹层不是全窗口透明；焦点及不透明数据阅读面优先。Mica Alt 仍是正常首启默认。非 Windows 按各平台实现能力处理，不在本次 Windows 结果中假报 Vibrancy 或 Wayland blur。
- 最终候选 `ab9f8e3`，SHA256 `42EAB9A638EA066588BED37509E5D2D31F0A34C701964B47B848A7C19FC4D339`：1024×720 / 100% 明暗实窗均为 DirectAlpha(179)。同一暗窗的受控背景「暗→亮→暗」中，13,188 个侧栏样点平均 RGB 变化约 +64、回切逐像素复原；4,875 个内容区样点完全不变。高对比及关闭 DirectComposition 各降为 Solid。真实正常启动（无诊断旗标）通过页面选择、应用和退出，退出码 0；个别批量取景窗口在获取可访问树后关闭触发上游 AccessKit 无效 HWND，Mica（包括其高对比降级）和透明都观察到，不能判定关闭时连带的辅助功能回归已经消除，继续单列复查，而不是禁用可访问性。
- 最终全工作区测试 373 项通过，2 项硬件忽略；格式、严格 Clippy、55 个 Tabler 图标及中英文各 78 个隐藏 Mock 通过。均为该版本且使用隔离偏好；合成效果不改用户壁纸、配色或透明设置。


## 应用内玻璃背景（独立特性分支）

选择 Glass 材质及本地 PNG/JPEG/WebP 图片后，后台解码并生成最大边长 1920 像素的浅/深预模糊图；窗口共享缓存，不读取桌面或修改 GPUI。首页、工具目录、设备收发和独立窗口使用同一图像 Cover 坐标与分层半透明组件，文字不改变透明度。Card 和结构面板采用 16px 圆角；密集行、输入和图表以高可读性填充为主，不逐行生成边缘纹理。边缘以有限的 8 块周边纹理绘制连续圆角 SDF 法线偏移和渐隐，缓存按窗口、纹理、几何及父层配方复用，关闭窗口清理；0% 高光关闭。无可用图片、关闭 Glass 或高对比模式恢复原组件样式。此为应用内图像折射近似，不是物理折射 shader。

Glass 模式下「第一层背景可见度」复用已有的图片不透明度 5–100% 设置；它控制背景像素混合比例，受文字/强调色 4.5:1 对比度约束，并非窗口本身透明度。默认模糊 8 px，背景混色比例独立设置（0% 原图、100% 主题黑/白，默认 50%，步进 10%）；后台生成两种主题的缓存，模糊或混色变更后重新生成。其他组件的分层透明度和曲面边缘采样独立。

内置背景由程序资源解码，不依赖系统壁纸路径。四个可选预设是 Something Blue（浅蓝，默认）、Love in Bloom（樱粉）、After Midnight（深蓝）和 First Dance（奶黄）；设置页以小缩略图缓存显示，只为所选图片异步解码全尺寸背景。选择预设保留当前可见度、混色、模糊、高光参数；恢复默认图恢复默认预设和默认参数。未明确选择图片时，仅 Glass 自动展示浅蓝默认图；用户选中任一预设或恢复默认图片后，所有现有材质都可显示该图，沿用各自原有渲染方式及文字可读性保护（非 Glass 不启用玻璃折射）。自定义图按原有路径加载，明确清除通过 null 持久化；旧版遗漏 artwork 字段或使用旧内置默认 ID 时仍为隐式浅蓝默认图，已选的其他内置 ID 和自定义路径继续可用。项目所有者提供并授权公开再分发本组背景；未提供具体许可证标识，不将其描述为开源许可。

玻璃边缘从窗口实际绘制的浅/深混色、模糊背景缓存采样，使用与根背景相同的有效 alpha。根底色（主窗口渐变、独立窗口单色）和已知工作区/父面板颜色按 alpha 合成后，通过圆角 SDF 的连续法线偏移、衰减、局部亮度驱动的柔和明暗肩部与窄反光绘制。采用语义父层配方而非截取渲染树、桌面或兄弟内容；混色 100% 时不会重新引入原壁纸颜色。密集行保持轻量填充，变更配方或几何才更新边缘缓存。

VT100 屏幕与普通收发框使用同一左右/底部留白，并以实际文字视口测量网格。在 Glass 下默认底板使用自适应深色玻璃涂层，最亮背景也保持终端文字和边框对比度；字符色、选择、光标不使用透明度。非 Glass 仍保持既有不透明深色终端。

### Component transparency

An independent appearance preference adjusts additional surface transparency (0–100%, default 0 preserves the material baseline). It is effective only with loaded visible artwork and normal contrast. The existing Glass layer fills and optical recipe remain independent; conventional materials interpolate only background fills and use the cached original image contrast budget. Dialogs/charts keep higher opacity than cards, terminals retain the contrast-protected dark fill. No element-subtree opacity is introduced.

Device sessions use one window-local cached Cover texture. The workspace, record, composer and dark VT100 viewport target final wallpaper contribution (rather than multiplying ancestor alpha); the per-surface maximum is 45%, 40%, 35% and 25% respectively, multiplied by the component slider and image visibility and capped for contrast. The terminal always retains its dark base and opaque ANSI characters, selection and cursor. The renderer clips the existing texture at the same Cover coordinates without another image decode. Closing/detaching a tab does not create an independent wallpaper preference. At 0% or without visible artwork the original material and terminal appearance remain.

### Whole-window artwork overlay

A loaded visible background image overlays the original window material at one window-local Cover coordinate system, including caption, sidebar, workspace and applicable child windows. It does not replace the native material/provider or enable Glass optics for other materials. Component transparency at 0% retains individual control/card defaults, but the selected image remains visible in the whole-window structural backdrop. Workspace structure uses a thin wash of the original theme token; opaque reading/dialog controls remain protected. Device-session surfaces reuse the same root texture coordinates for their independent safe projection. Missing or cleared images and high contrast retain the exact original material path. Only explicit artwork is visible in ordinary materials; the existing implicit Glass default remains unchanged.

When visible artwork is present, the same component transparency slider also adjusts default and secondary button backgrounds and all closed Select controls. Select, DropdownMenu and standard Popover use a more heavily tinted semi-transparent popup background to preserve readability over underlying rows. The global Kit theme cache includes the loaded-artwork/optics/opacity profile; no wallpaper, high contrast and ordinary 0% retain the original palette. Foreground, selected rows, focus rings, primary/danger/success and active button colors do not inherit opacity.
