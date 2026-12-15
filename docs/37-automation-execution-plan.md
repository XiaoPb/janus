# Janus 设备自动化执行计划

状态：设计待实施，调研基线 master / 1de79d5；已按 OTA 生产接入 193a691 更新互斥边界。以下 API、模块名、容量和验收阈值是建议，不代表已有能力。只规划已连接会话上的自动化，不做操作系统定时任务。先交付不依赖 Lua 的常用路径，再单独启用脚本扩展。

## 1. 参考取舍

| 官方指南 | 借鉴 | Janus 决策 |
|---|---|---|
| [定时发送](https://alithon.com/docs/guides/automatic-send) | 重复、逐行、历史复用、暂停/停止 | 原发送区仍能一键循环；逐行转换成可审阅的序列，不增加第二套计时器 |
| [命令库](https://alithon.com/docs/guides/command-library) | 分组、独立行尾和校验、发送前字节预览、序列快照、分片应答与消费游标 | 会话在启动时明确指定，不跟随前台焦点，不自动连接；按稳定 ID 引用，运行前冻结内容 |
| [自动回复](https://alithon.com/docs/guides/auto-reply) | 四类匹配、最早结束优先、按规则顺序仲裁、分端点、延迟、离线试匹配 | 不采用完整 PCRE，使用受限字节表达式；不把设备输入当指令执行。丢包概率、模拟故障后置 |
| [Lua 自动化](https://alithon.com/docs/guides/script-automation) | Lua 5.4 字节串、发送与等答、帧字段、校验、编辑和定位出错行 | 独立可选扩展；不照搬全局函数或项目格式，不开放主机、任意对端、文件传输和控制线；绘图只输出当前脚本的数值序列 |

## 2. 代码基线与改造位置

以下路径相对 crates/。先编写行为锁定测试，不能从历史 PRD 推断实现。

- L0：janus-transports/src/session.rs 的 Session 是单消费者；SendRequest 包含 route、payload、retain，Route 有 Default/Gatt/Topic，Boundary 有 Stream/Notification/Message。**不得再取一次设备事件流**。UART/TCP 按流；BLE 按服务＋特征隔离，通知默认独立，可为同一个 RX 路由显式启用跨通知拼包；MQTT 每条消息独立，不能拼两条 PUBLISH。
- L1：janus-protocols/src/capabilities/typed_command.rs 复用已注册命令及参数校验；结构化回复沿用原协议事务，不能拿原始 TX 成功替代 ACK。无协议时只使用字节匹配，不强迫绑定。
- L2：janus-services/src/app_service.rs 的 send_request 通过 SessionKey、before_external 校验并返回 RequestId；app_service/commands.rs 走 send_command_request；app_service/mqtt_service.rs 的 mqtt_submit/mqtt_poll 由当前 MQTT 所有者调用，扩展关联编号而非平行消费。event_bus.rs 的 subscribe_bounded 用于观测；运行用有序原始收发副本，检查是否含完整路由和序号，不足就在原分发处补齐。janus-tools/src/loopback.rs 分离 Plan、Driver、Report 的做法可复用，不能把回环等同于设备成功应答。
- L3：janus-ui/src/pages/connect/repeat.rs 已有 Run、100 ms 事件泵、目的地与编码快照、等待自身 TX、防迟到连发；live_network.rs 有 MQTT 目的地检查；terminal_encoding.rs 在 pages/connect 下。不要重写终端，迁移计时和编码至服务/共享纯函数，保留原控件和回归用例。工具入口沿用 pages/tools.rs，选择器复用 pages/choice.rs。

建议新增 janus-tools/src/automation/{model,compile,clock,sequence,matcher,reply,report}.rs（纯逻辑）；janus-services/src/automation/{manager,lease,adapter,store}.rs（会话、持久化和执行）；janus-ui/src/pages/tools/automation/（视图和草稿）；独立 janus-automation-lua（可选进程）。tools 不反向依赖 services，L0/L1 不引入 Lua 或 UI。

## 3. 运行时契约

1. UI 送出 Start{session_key, rx_scope, tx_route, applied_revision, plan_id, revision}。服务读取已应用配置，解析所有引用、编码和匹配式、检查权限/字节上限、锁定目标，任一失败则零发送。Preview 使用相同编译器但永不获取写权。结果为 RunId 和递增 event_seq；快照包含步骤、轮数、已提交/已发送/应答数、起止时间、停止原因。
2. 每会话一个串行执行器；先实现一个主动写任务（定时、序列、规则组、脚本四选一），不同会话可并行。手动一次发送复用同一队列，定时两次之间可插入；等答窗口和独占任务拒绝插写并返回 Busy。协议事务、测速共用入口检查，并接入已有 [OTA](32-ota-integration-plan.md) 会话租约检查，互斥时不抢占、不排队等升级结束后偷发。纯观察、CSV 与绘图继续。所有入口在最终写前再次检查租约、会话代际与路由。
3. 事件流：设备唯一消费者 → L2 递增序号并按会话/路由分支 → 终端、协议和自动化各持独立游标。RX 数据只读；TX/本地回显不参与规则。发送前原子登记 RX 水位及请求关联，暂存快速返回，收到对应 TX 成功再判定；失败丢弃该次暂存。分清 Submitted、Written、Matched、ProtocolAck；GATT 写完成不等于设备命令 ACK，MQTT QoS 0 写完成不等于 Broker 已收到。裸流匹配不是设备因果证明。无回执的写操作只记 Written。
4. Draft → Validating → Running ⇄ Paused → Stopping → Stopped；自然结束 Completed，异常 Failed。暂停冻结剩余间隔，只在安全步骤边界生效；在途写/等答先结束或超时；回复暂停时清空未发队列和残片，恢复以新水位开始。停止优先，撤销未出队项、所有计时器和等待，已交给驱动的写不可撤回，完成/超时后释放租约；旧回调按 RunId 丢弃。
5. 切 Tab、拖至独立窗口、重挂主窗、最小化均不改变运行；关闭视图不等于断开。断连、重连换代、实际路由/编码改变、协议解绑涉及相应任务、强制退出时取消，不自动恢复。普通库编辑只产生下一版本，快捷循环仍沿用原草稿变更停止逻辑。重启仅恢复草稿和历史。
6. 初始预算：每会话待发 64 项且总计 ≤256 KiB、RX 观察窗 64 KiB/路由且会话 ≤1 MiB，单条 ≤64 KiB 并取传输能力更小值；超限拒绝而非截断。断序/Lagged 或匹配窗溢出终止相关任务，绝不把缺口两侧拼成回复。全局有界调度，单会话每秒最多 20 次自动写，自动回复另设每秒 10 次；超限停任务并记原因，不阻塞驱动。均为首轮压测参数。

## 4. 四条用户路径

### 4.1 定时与逐行

快捷循环沿用默认 1000 ms，100–60000 ms、步进 100 ms，首发在一个间隔后，增强设置允许立即首发、总次数或持续至停止。单调时钟，以上次实际完成为起点，慢写和系统睡眠不补发。逐行导入先规范 CRLF/LF，忽略空行但保留正文空格，预览每行最终字节；选择间隔后生成 Send、Wait，最后一行不附加等待。历史只从用户选中记录复制到草稿。绝对日期、Cron 和无人值守开机发送不在首期。

### 4.2 命令与序列

- Command{id, revision, group, name, kind, body, encoding, eol, checksum, note, shortcut}。类型为文本、HEX、已注册协议命令；文本可跟随设备或指定 UTF-8、GBK、GB18030、Big5、Shift-JIS，编码失败精确定位，不替换字符。默认字面文本；显式转义模式才处理 \r、\n、\t、\\、\xHH，最后一种直接插字节。行尾无/LF/CR/CRLF，先编码再追加行尾，最后按选择计算 SUM8、XOR、CRC16/MODBUS（低字节先）；协议命令不重复封帧。HEX 允许空白分隔、必须整字节；手工发送框原 ABC→0ABC 规则不改，快捷循环沿用手工预览，保存进库前必须显式纠正。预览和实际发送共享同一字节对象。
- 库支持分组、排序、搜索、复制回发送框、克隆、删除前引用检查。快捷键仅当前绑定设备窗口生效，编辑器有焦点不触发。序列插入时复制命令快照并记来源版本，手动更新引用才换内容。
- Sequence{steps} 支持 Send、Wait(ms)、Expect(pattern, timeout_ms)、Label、Repeat(label,total)；总次数含首轮，只能回跳到当前步骤上方的标签，禁止无耗时空转、交叉循环或失效标签。首期最多 256 步、嵌套 4 层、展开 10000 步。等待默认 1 s，可设 1–600000 ms，失败默认中止并标记步骤，不隐式重试写设备。条件分支交给 Lua。
- Expect 仅看上次 Send 水位后的数据；首步等答使用启动水位。命中后消费至末端，尾部保留下一个 Expect 使用；新 Send 重置水位。超时、断线、取消、匹配失败分开记录。示例：Send AT+VER? 加 CRLF → Expect VER: → Expect OK → Wait 500 ms；一次 RX 包含两段也应通过。

### 4.3 自动回复

规则字段：启用、优先顺序、RX 路由、模式、模式值、固定回复或命令快照、延迟 0–600000 ms、冷却、命中上限、统计。启用条目不代表启动整组。离线试匹配展示命中范围与拟发字节，不动真实计数。可拖动排序。

- 文本按选定编码精确比较；HEX 中 ?? 表示一字节；通配 ? 为一字节、* 为任意长度；正则用 Rust 字节模式，禁止空匹配、回溯引用和超预算表达式。先实现字面/掩码，再用有上限的流式自动机做通配和正则，按最早结束位置、再按表格顺序确定唯一规则；同一规则同终点取最早起点。流锚点不能把每次读取结束当记录结束。消费命中前缀后继续；单次最多 128 条规则、模式 1 KiB，超限编译失败。
- 延迟发送按到期时间和命中序号排序，发送前校验目标；禁止来自远端的文本被当作脚本或路由。TCP 只回原连接，未提供 peer 标识的多客户端场景不开放；BLE 只写已确认可写 TX；MQTT 仅已订阅的明确源主题与预设目的主题、QoS 0，默认不 retain，不自动订阅、默认忽略 retained 输入并拒绝同主题回送。外部回显仍属于真实 RX；若同一路由连续 3 次在 1 s 内收到自身刚发的完全相同载荷并匹配同一规则，暂停该规则，等待人工恢复。记录冷却抑制和回环熔断，避免双端互答失控。

### 4.4 Lua 可选扩展

采用 [Lua 5.4](https://www.lua.org/manual/5.4/manual.html) 和 [mlua](https://docs.rs/mlua/latest/mlua/struct.Lua.html) 的 lua54 路径，首轮验证 vendored 构建和三端分发。在独立 worker 进程中每次新建 VM；核心只定义任务事件契约，禁用扩展时无 Lua 依赖也能运行前三项。独立进程利于超时终止，但本身不是完整系统沙箱；首期仅运行用户审阅后主动启动的本地脚本。

**管理**：脚本按项目分组，创建、重命名、复制、归档、导入导出 UTF-8 .lua；编辑自动存草稿、检查仅编译文本、保存发布不可变版本、比较与回退。manifest 记录 id、revision、sha256、api_major/minor、输入 schema、能力集、依赖命令版本。不兼容主版本、未知必需 API、散列不符禁止运行；源码变更或导入后清空授权。纯预览只对指定样本运行、TX 进入内存收集器，不能获得真实会话句柄。运行结果按版本、运行 ID、耗时、步骤、用户输出和错误行索引；停止后可重开当时版本。

**API v1 提议**：统一 janus 命名空间。输入来自显式选择的唯一会话与用户填写的有类型参数；输出是发送意图、结构化结果、可选数值点，不回传本机隐私。表内签名为拟定契约，并非兼容 SPU。普通失败返回 nil,{code,line,op}，取消和资源耗尽由宿主强制终止，不能被脚本捕获后继续发送。

| 能力 | 接口与语义 |
|---|---|
| 上下文 | api_version()；context() 只读副本含 transport、encoding、能力；param(name) 限已声明 bool、整数、有限浮点、枚举、文本、字节；now_ms() 单调相对时间；sleep(ms) 可取消 |
| 写 | send(bytes)、send_hex(hex)、send_text(text,eol)、send_command(id) → request_id；前两者不自动追加行尾，后者只允许本次冻结并授权的命令，不能给出任意设备、地址或任意主题 |
| 读 | read(n,ms)、read_line(ms)、read_available() → bytes；expect(mode,pattern,ms) → {bytes,captures}；expect_any(patterns,ms) 增返回 index；clear_rx() 仅移动私有游标。超时默认 1000 ms，原始字节串保留 NUL |
| 处理 | encode/decode、to_hex/from_hex、checksum、verify_checksum；受限 string.pack/unpack；计算与预览同一纯函数 |
| 协议和事件 | 第二阶段 next_frame(filter,ms) → {function_id,frame_id,fields,seq}，只读已绑定协议；on_rx(fn) 与主动 read/expect 互斥，回调串行且有界，on_stop 仅可清理本地结果，不可再发数据 |
| 输出 | result(key,value)、log(level,text) 进受限运行报告，finish(ok,code) 主动结束。后续 plot(series,value) 进独立脚本数据源，不冒充真实协议或触发默认 CSV |

**边界**：[Lua::sandbox](https://docs.rs/mlua/latest/mlua/struct.Lua.html#method.sandbox) 仅适用于 Luau。Lua 5.4 用安全 new_with 显式选择标准库、每次构造无宿主全局回退的白名单环境、仅接受文本块；宿主调用也计入总时限并单独限量（每次运行最多 10000 次）。仅暴露审核过的基础函数和 math/table/string/utf8 子集；不暴露 os、io、package、debug、FFI、require、load/loadfile/dofile、字节码、动态模块、网络、shell、环境变量、任意文件、原生句柄、任意协程和宿主对象。禁用昂贵无界模式操作。默认只算，读/写/协议读分别授权；即使获写权限也不能请求打开设备、修改绑定、OTA、MCP 或跨会话转发。任意原始字节不能可靠判定业务语义，故不对未信任脚本授予实际写权。

每次启动由 L2 建私有 IPC，按运行代际和递增请求号核验；不继承设备句柄。源码 ≤256 KiB，VM 初始限 16 MiB、每 10000 指令检查取消、单次连续计算 ≤100 ms、默认总时长 60 s（可调至 10 min），输出 ≤256 KiB/次，IPC 单帧 ≤64 KiB；Rust 分配另计费。绑定库的 set_memory_limit 与 set_hook 只覆盖相应 VM 和线程，不替代进程看门狗。终止先撤销写入令牌、唤醒全部宿主等待，250 ms 后仍未退出则结束该 worker；失联同样撤租，迟到响应无效。

## 5. UI、入口与持久化

### 5.1 入口分工：设备页快用，工具箱集中管理

保留两个入口，只共用**同一份库、同一套草稿状态和同一个会话执行器**。主导航不增加「自动化」，设备页也不塞进一套完整编辑器。

| 从哪里进 | 页面上放什么 | 点击后的行为 |
|---|---|---|
| UART、BLE、TCP、MQTT 的已连接会话 | 发送区保留快捷循环；展开设备侧栏时，把自动化图标和文字放到「收发设置」，收起时只在既有工具条显示图标，不重复出现 | 快捷循环直接绑定当前会话；自动化入口打开或聚焦现有工作区，并为新草稿预填当前会话和已应用路由。**只预填，不启动** |
| 工具箱 → 自动化 | 一张工具卡，打开一个「自动化」顶层 Tab；再点只聚焦原 Tab。工作区内用一级列表选择功能，不用嵌套 Tab | 无设备也能管理命令、编排、试匹配和试运行样本；实际运行前必须选定会话和路由 |
| 任一入口下的正在运行任务 | 设备状态栏显示当前会话的运行状态，工作区显示进度和停止操作 | 两边看的是同一个 RunId。设备页跳转时若工作区在运行或已有未保存草稿，不覆盖它；只定位相同会话的运行或提示选择要查看的会话 |

在设备上首次点快捷循环，沿用现有参数及明确的启动动作。设备页打开自动化后，UART/TCP 直接显示当前连接目标；BLE 展示现有 TX/RX 路由，MQTT 展示现有发布/订阅主题。无有效路由时停在选择状态，不自动连接或订阅。切换设备 Tab 只切视图，不改变写入目标。关闭、拖出和重挂自动化 Tab 不另起执行器，也不终止运行。

### 5.2 页面线框与操作放置

```text
设备会话
┌─ 原收发工具条 ─────────────── 自动化图标（侧栏收起时）┐
│ 收发记录                                │ 设备侧栏    │
│                                         │ 收发设置    │
│ ─────────────────────────────────────── │ 自动化 ↗    │
│ 发送输入框                         发送 │（展开时）   │
│ 快捷循环：间隔 / 启停                                  │
└─ 状态栏：设备 · 协议 · 自动化状态 ────────────────────┘

工具箱 → 自动化（单一顶层 Tab）
┌─ 已连接会话 [Select] ── 路由 [Select] ── 启动/暂停/停止 ┐
│ 3 栏：功能与分组 │ 5 栏：列表/步骤   │ 4 栏：选中项编辑 │
│ 定时发送         │ 计划、历史        │ 周期、次数       │
│ 命令与序列       │ 命令、序列步骤    │ 参数、字节预览   │
│ 自动回复         │ 规则与优先级      │ 条件、离线试匹配 │
│ Lua 脚本         │ 脚本库            │ 编辑器、运行结果 │
└─ 状态栏：会话 · 状态 · 步骤/次数 · 耗时 ───────────────┘
```

| 工作区区域 | 设计 |
|---|---|
| 顶行 | 12 栏内默认分配会话 4、目的路由 4、操作 4；按钮组靠右。有效空间不足时先将操作独立成行，再将会话和路由改为纵排。无可用会话时不隐藏操作区，只禁用依赖真实设备的动作 |
| 定时与命令/序列 | 定时用 NumberInput；命令用格式 Select、多行输入和实际字节预览；步骤用可排序列表，选中项的参数在右侧编辑。字节预览只用于明确的预览动作，不把系统行写进收发记录 |
| 自动回复 | 中间规则表调整顺序，右侧编辑匹配条件和回复；「试匹配」与「启动」分开。启用单条规则只改变草稿，不自动让设备回复 |
| Lua | 可选扩展可用时才展示入口。采用左 3 栏功能/脚本库、右 9 栏编辑器，参数与用户结果按需展开。离线样本与真实设备运行明确分开；错误定位到行，不输出内部堆栈 |
| 窄窗与运行态 | 窄窗保留主列表，编辑走同页抽屉；焦点回到原项。活动任务的停止操作始终可见。库中继续编辑产生新版本，不修改正在运行的快照 |

遵守 [AGENTS](../AGENTS.md) 与[文案白名单](ui-copy-whitelist.md)：沿用令牌、32 常规高度、Tabler 图标、键盘顺序与焦点恢复。线框文字是文档注释，不作为新增产品文案授权。MQTT 原工作区保持 24 栏，不嵌套新的主栅格。

### 5.3 框架图：两个 UI 入口，同一 L2 执行器

```mermaid
flowchart TB
    subgraph L3["L3 · Janus UI"]
        Device["设备会话：快捷循环、状态"]
        Tool["工具箱：自动化 Tab、配置和运行"]
        Observers["终端、协议页、绘图"]
    end
    subgraph L2["L2 · AppService"]
        Bus["唯一设备事件消费者<br/>RX 按会话、路由、代际分发"]
        Runner["每会话一个执行器<br/>定时 / 序列 / 规则 / 脚本"]
        Store["统一版本库<br/>草稿、快照、运行摘要"]
        Write["共享写入入口<br/>会话、路由和 OTA 租约"]
    end
    subgraph L1["L1 · 协议层"]
        Proto["可选：注册命令与协议事务"]
    end
    subgraph L0["L0 · 设备传输"]
        Transport["UART / BLE / TCP / MQTT"]
    end
    Lua["可选 Lua Worker<br/>不持有设备句柄"]
    Device -->|"指定会话与路由；启停"| Runner
    Tool -->|"指定会话与路由；预览或运行"| Runner
    Tool -->|"编辑与保存"| Store
    Store -->|"已保存版本的运行快照"| Runner
    Runner -->|"同一 RunId 与状态"| Device
    Runner -->|"同一 RunId 与状态"| Tool
    Runner <-->|"受限 IPC：输入、意图和结果"| Lua
    Runner -->|"原始发送"| Write
    Runner -->|"注册命令"| Proto
    Proto -->|"编码后发送"| Write
    Write -->|"校验后送达"| Transport
    Transport -->|"一次取流"| Bus
    Bus -->|"只读原始事件副本"| Runner
    Bus -->|"协议应答"| Proto
    Bus -->|"观察"| Observers
    Proto -->|"结构化应答"| Runner
```

### 5.4 持久化

持久化用项目作用域 automation/v1/library.json 与 scripts/{id}/{revision}.lua，项目缺省时用应用配置中的本地工作区，不放 data/log。定义 schema_version、groups、commands、sequences、rules、scripts；仅稳定 ID 关联，运行态、连接凭据、授权与已连接会话不入导出。导入先校验大小、重复 ID、引用闭包、相对路径和版本，预览冲突后复制或替换；同目录临时文件校验后原子替换，保留上个有效版本，失败不覆盖。历史默认每项目最近 100 次，仅存脱敏摘要；原始内容需显式选择导出。旧快捷循环配置仅迁移间隔与草稿，不迁移运行中标记。

## 6. 实施顺序与验收门槛

| 批次 / 建议提交 | 实施与通过条件 |
|---|---|
| A0 test: 锁定基线 | 复跑重复发送、编码、MQTT、事务与独立窗回归；用假时钟、可控 Transport 和路由事件录制旧行为，确认现有事务入口和 SessionKey 换代位置，锁定现有 OTA 会话租约的互斥行为 |
| A1 feat: 执行器与快捷循环 | 先做 service + 纯状态机，再切换原 UI；每会话事件订阅初值 256 项并叠加字节预算。输入只收当前代际真实 RX，不接回放、日志、旧历史和 UI 屏幕文本。测试卡顿、暂停、超时、重复点击、退出、两会话并行；同一时刻只有一个调度器。失败可在下一次启动退回旧泵，不双发 |
| A2 feat: 库与序列 | 分组、导入导出、预览、步骤编译、消费游标、结果与 UI。验证不可编码字符、奇数 HEX、CRC、末步无效零发送、分片 OK、单个 OK 不通过两个等待、同包两个 OK 可通过、旧 ACK 无效、超时不重发 |
| A3 feat: 回复 | 先离线匹配再开真实开关。测试重叠模式、优先级、半帧换代、同名异端点、BLE 多 UUID、MQTT 消息边界、冷却和双端回声、断开后无迟发。编译拒绝空匹配，所有分片组合结果一致 |
| A4 spike/feat: Lua | 先做无设备 worker 与权限测试，后接只读，再接显式写。死循环、内存猛增、读等待停止、畸形 IPC、旧回调、跨设备、导入自动执行、禁用库、扩展缺失、worker 崩溃均不影响 UI 和其他会话；无扩展构建独立通过 |
| A5 test/docs: 集成 | 按下方矩阵收证，更新项目索引、API 清单、配置迁移、三端记录与用户手册；扩展分别开关构建，按层分类提交。未通过的传输能力不宣称可用 |

- 基础命令：cargo fmt --all -- --check；cargo test --workspace --locked；cargo clippy --workspace --all-targets --locked -- -D warnings；pwsh -NoProfile -File scripts/check-ui-tokens.ps1。新 worker 上线后补三端独立打包、缺包降级及协议版本不兼容测试。
- 仿真与集成分栏记录：普通 CI 用假时钟及本地 TCP、MQTT fixture，验证每次 wire bytes、顺序、路由、无重复及解绑后零新增写入。显式专项用 COM9/10 一端发序列一端规则回，反向交换并插入跨包与迟到应答；另测非夹具设备名。真实 BLE 只在另行授权的设备和指令范围验证；不触碰真实升级、公网或其他设备。
- UI 实测：中英文、亮暗、窄宽、100/125/150% 缩放，键盘与拖拽；两个入口互相打开只出现一个工作区；设备入口只预填、不会自动连接或启动；已有草稿不会被另一个设备覆盖。启动后切页、拆窗、关独立窗、回主窗均只有一份任务；检查状态栏及取消后的最后一个 TX 序号。独立审图和实机证据与单元测试分开。
- 记录驱动实际时间与目标时间偏差 p50/p95/max、队列峰值和停止耗时；先做 100 ms 周期连续 1000 次基准，验收不突发、不漏记、不越路由，系统睡眠仅顺延。性能阈值按三端实测确定，不承诺硬实时。
