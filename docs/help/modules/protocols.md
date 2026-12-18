# 设备协议与 CSV 录制

## 入口与操作

1. 连接设备，打开 **设备协议 → 协议绑定**，选中目标会话和协议。TCP 服务端要选实际收发的客户端会话。BLE 要指定一条协议 RX 路径和一条 TX 路径；用服务 UUID 和特征 UUID 一起确认，不能只看特征名称。
2. 先确定设备发出的是 UTF-8 行文本还是原始二进制，再填写规则。支持试解的协议可先在页面或协议标签内输入样本。文本框会补行尾时，输入框里直接粘贴正文；连接上传输的原始字节必须有真实行尾。HEX 试解按字节对输入，不要把十六进制字符当成设备发送的数据。
3. 点击 **应用绑定**；如在会话侧栏设置波形，保存也可绑定。已绑定设备列表可重新打开相应协议标签。试解不会发命令、改变绑定或写 CSV。修改并应用规则会建立新的解析状态；旧缓冲不会和新规则拼接。
4. 从设备或绘图页打开实时图，选同一会话和功能；用图内的通道下拉框选择曲线。按需要在协议标签的录制区停止或重启 CSV；原始收发日志在终端另开。

## 选择解析器

| 设备实际发送 | 选择 | 可以得到什么 |
| --- | --- | --- |
| 人可读日志，偶有一项 `键=数值` | 纯文本 | 原行文字；完整的键值行产生单通道数值 |
| 每行列次序固定，如 `1,,3,ok` | 分隔符 | 按列映射，数值或文本；未映射的数值列自动命名 |
| 日志带前缀、单位或可选字段 | 正则表达式 | 显式映射捕获组，可同时保留数值和文字 |
| 每行一份 JSON 文档 | JSON Lines | 每条绑定按 JSON Pointer 提取一个 JSON 数值 |
| 一行多个裸数或波形标签，或需自动取正则匹配 | 波形文本／波形正则 | 多通道数值；可直接绘图 |
| 连续的小端 float32 带固定尾标 | JustFloat | 从一条有效记录得到一组数值 |
| 固定字节布局，字段宽度/端序预先已知 | 二进制波形 | 将每条记录中的整数、浮点字段直接变成通道 |
| 匹配 GH 固件或设备提供通用 RPC 帧 | GH µProtocol／GH RPC／RPC | 相应二进制帧；两种 GH 专用模式还提供设备命令和已知样本解析 |

协议只决定如何解释收到的字节，不改变串口波特率、BLE 通知订阅或连接角色。终端的 HEX 和文本编码切换是展示/发送设置，不会把收到的非 UTF-8 字节自动转换为协议可解析的 UTF-8。

## 文本协议

这些格式按实际 LF（`0A`）提交一行，也接受 CRLF（`0D 0A`）；单独 CR 不提交一行。行可以跨多个传输块。行正文最多 64 KiB；非法 UTF-8、超长或未终止的半行不会产生数值点。超长行跳过到下一个 LF 再从新行恢复。

- **纯文本（`plain-text`）**：可直接用默认的整行规则，也可先选择正文。`temp=23.5` 产生 `temp` 数值点。仅将完整一行用第一个 `=` 一分为二，去除两侧空白，键不能为空或含控制字符；值必须是有限十进制数，可用小数或指数。`Boot OK` 没有 `=`，是普通日志；`temp=23.5 C` 或 `a=1,b=2` 不是有效数值行。
- **分隔符（`line-delimited`）**：默认逗号，也可用 `|`、`::` 或输入字面 `\t` 表示 Tab。按字面分隔，**不是 CSV 引号解析器**；双引号不保护其中的逗号。空列保留其位置。映射从 1 开始，用逗号分隔条目：`1:temperature,3:state:text`；第三段省略或写 `number` 即数值，`text` 保留值的原文字。空映射不会阻止解析，未映射的有限数值自动命名为 `ch0`、`ch1`、……。例：输入 `23.5,,OK,7`，上述映射输出 `temperature=23.5`、文本 `state=OK`、数值 `ch3=7`；空第 2 列不产生点，也不左移第 4 列。最多 256 列、32 条显式映射。已映射字段不存在或值格式错误时会报诊断，但其他可解析字段仍可输出。纯字母缺值与按字段名的配置见末尾验收矩阵。
- **正则表达式（`line-regex`）**：使用 Rust regex，匹配同一行，只取第一次匹配的捕获组，再按 `组号或组名:别名[:number 或 text]` 配置。组号从 1 开始，组 0 不能映射，至少配置一条；别名保持唯一。示例表达式 `^T=(?<t>-?[0-9]+[.][0-9]+)C,(.+)$`，映射 `t:temp,2:tag:text`，输入 `T=-3.5C,bench` 得到数值 `temp=-3.5`、文本 `tag=bench`。不加 `^`/`$` 可匹配行内片段；不匹配的整行没有输出，声明但未参与匹配的捕获组报缺字段。不支持回溯引用或环视，不跨行匹配。
- **JSON Lines（`json-lines`）**：每个 LF 结束的行是一份独立 JSON 值，不支持多行美化后的 JSON。配置 JSON Pointer 和一个通道名；默认 `/value` → `value`。`/sensors/0/t` 配合 `{"sensors":[{"t":23.5}]}` 可得到 `23.5`；数组索引从 0 开始，`~1` 代表字段名里的 `/`，`~0` 代表 `~`，空路径选择根值（例如 `42`）。只接受有限的 JSON **数字**；`"23.5"`、布尔、`null`、对象/数组或不存在的路径都不会生成点。不要写 JSONPath（如 `$.value`）。

## 波形协议

### 波形文本与波形正则

两者使用 UTF-8，CR、LF、CRLF 都能结束记录；空行忽略，正文最多 4096 字节。波形值必须有限；每个绑定最多 32 个不同通道名。

- **波形文本（`wave-text`）**：裸数按逗号、分号、空格或 Tab 分隔，从 `CH1` 编号。`1,2.5,-3e-1` 对应 `CH1=1, CH2=2.5, CH3=-0.3`。`adc=0x3FF temp:-0b101` 则以标签命名，输出 `adc=1023` 和 `temp=-5`。标签以字母或下划线开头，后续可用字母、数字、下划线、点或连字符，最长 128 字节。也支持唯一首前缀 `pid:1,2,3`（仍为 `CH1–CH3`）；不接受一般裸数/标签混合、重复标签、尾部分隔符或空字段。要保留空列位置请用分隔符协议。
- **波形正则（`wave-regex`）**：只有表达式，不配置列映射。含捕获组时，仅取第一次匹配的各组；命名组用名称，匿名组按原组位置命名。例：`T=(?<temp>[-\d.]+)C H=(\d+)%` 匹配 `T=24.5C H=60%`，得到 `temp=24.5` 和 `CH2=60`。未参与匹配的可选组保持缺失、不前移；已捕获但不是有限数值则该行不产点。没有捕获组时，取每个不重叠匹配，依次命名 `CH1`、`CH2`……；默认表达式适合简单小数，指数和带进制前缀的数据请写包含其完整字面量的表达式。允许捕获的数值语法与波形文本一致，包括带符号 0x/0b。

### JustFloat 与二进制波形

- **JustFloat（`justfloat`）**：一帧是 1–32 个小端 IEEE-754 float32，再接 4 字节尾标 `00 00 80 7F`。绑定起始遇到的第一个尾标**只用于同步**，其之前的内容不输出；可先发单独尾标。完整可复现样本 `00 00 80 7F 00 00 28 42 00 00 80 7F` 输出 `CH1=42`。帧数据必须非空且能被 4 整除；无穷大、NaN、超长或损坏的一帧不绘图，下一个尾标重新确定边界。尾标本身不是浮点数据；没有 CRC 或长度字段，不能可靠识别不改变长度的损坏。
- **二进制波形（`wave-binary`）**：记录字段按字节紧密排列，没有平台对齐、隐式补齐、校验和或变长头。端序默认小端；`<` 设小端，`>` 或 `!` 设大端，对后续字段生效。字段前可加重复次数，例如 `<3h`。有效负载最多 256 字节、最多 32 个输出字段；`x` 只跳字节，不分配通道。可选同步头是 0–16 个十六进制字节，可用空格分隔，头不算入有效负载。每条记录都应带头；无头时连接后的第一字节必须是第一条记录起点，有头也仅在记录边界尝试恢复，不会验证载荷是否损坏。

| 记录字符 | 数据类型 |
| --- | --- |
| `b/B`、`h/H` | 有符号／无符号 8、16 位 |
| `i/I`、`l/L`、`q/Q` | 有符号／无符号 32、32、64 位 |
| `f/d` | IEEE-754 32／64 位浮点，必须有限 |
| `x` | 跳过 1 字节 |

例：布局 `<hhHf`、同步头 `AA 55`，接收 `AA 55 FF FF 02 00 03 00 00 00 28 42` 得 `CH1=-1, CH2=2, CH3=3, CH4=42`。此例数据 10 字节，整帧 12 字节。绘图统一转成 `f64`；超出 53 位有效精度的 64 位整数可能舍入，需逐位保真请另存原始字节。

## GH 与通用 RPC

### GH µProtocol（GH3220）

- 二进制格式是 `AA 11 | 命令 1 字节 | 负载长度 1 字节 | 负载 | CRC-8`。负载最多 233 字节，完整帧最多 238 字节；CRC 覆盖 CRC 前的全部字节（多项式 0x07、初值 0xFF）。分段的传输块可合成同一帧；长度/CRC 错误不会变成采样点。
- `0x0B` 为采样数据。8 字节包头提供功能 ID、数据类型位图、32 位大端通道位图、包类型和数据长度。通道数来自位图中置位数（全零按 1），不是最高位编号。数据类型位图的 0–6 位依次表示加速度、算法、AGC、环境光、陀螺、电容和温度；陀螺要求加速度位同时存在。每条采样记录带 8 位 Frame ID；可接收未压缩、套件定义的压缩及拼接数据，压缩增量需要有效基准；发生序号缺口时等待新的绝对帧。字段由设备标志决定，不会从剩余字节猜测。常见功能 ID 如 1 对应 HR、6 对应 SPO2、7 对应 ECG；功能编号不同于通道编号。
- 常见数据含 RAW（未压缩时 32 位大端字中取低 24 位）、可选环境光/电容/温度（无符号大端 24 位）、加速度/陀螺（大端有符号 16 位三轴）、打包 AGC（未压缩时为小端 32 位）、算法及标志；FIFO 包的标识和 AGC 是诊断元数据，默认不作为实时曲线。该格式不携带采样时钟。
- 版本 `0x19`、事件 `0x16`、功能信息 `0x2C` 与采样记录分开，未知命令不当作样本。设备支持的控制项由协议页提供，如版本、功能、采样设置、寄存器；写入或启停只在用户明确执行时发出。异常应先检查固件模式、帧头/CRC 和 BLE 实际收发特征。

### GH RPC 与 RPC

- 共用二进制外层 `AA 11 | 体长度 1 字节 | 帧体 | 校验 1 字节`，校验为帧体各字节加和取低 8 位，**不是** GH µProtocol 的 CRC-8。体内有类型标记、1–31 字节 key，以及按标记出现的调用号/非末片索引和参数。接收整帧最多 259 字节，发送构造最多 240 字节。
- **通用 RPC（`rpc`）** 识别这层帧边界、校验与 key，参数仍是原始字节；不会推断设备响应或产生 GH 波形。**GH RPC（`gh-rpc`）** 额外识别 GH key，校验索引分片，并按 GH 类型头解包小端 8/16/32/64 位有符号、无符号整数以及 64 位浮点位模式，支持标量和数组。未知 key 不会因外层校验通过而被当成样本。分片以相同 key 和调用号分组，索引从 0 开始且连续，末片无索引；乱序、超 64 KiB 或五秒未完成的分组不作为完整回复解码。
- `G` 采样参数必须是单个无符号 8 位数组；内部按 varint/ZigZag 和字段规定恢复增量，增量状态从每份完整的 `G` 数据重新开始。每条记录有 Frame ID，按标志可有功能 ID、设备时间戳、槽配置及 RAW、IPD、加速度、算法、标志、AGC。设备时间单位取决于固件，不能用到达时间替代；用于内置 GH3036 功能投影/录制的记录需要可识别的功能 ID。版本/控制响应不是采样。
- 两种 GH 模式的命令类型、校验和上报内容不同；不能仅凭帧头相同互换，也不可把 RPC 调用号当作安全认证。

## 绘图与 CSV 录制

- 只绘制当前模式成功提取的数值字段；标签用原始列、捕获位置、记录字段或设备首次出现的顺序。缺失值是空缺，不自动变成波形上的 0；协议错误、事件或版本响应也不会形成采样点。要对照实时时间和编号，注意 **接收时间、设备时间戳、Frame ID** 是不同概念。
- 新绑定支持 CSV 的协议时默认准备录制。等第一条有效记录写入才出现文件；GH 可选择要录制的功能，按内置或已加载配置的列映射保存。设备协议页显示写入状态与目录。路径来自设置的存储根目录，文件写入 `data/<功能>/`，名称包含功能、设备、协议、UTC 时间戳，必要时加分段号。停止后等待写入结束再打开正式 CSV；未完成的 `.csv.partial` 与最终文件不同。
- 通用文本及波形协议 CSV 表头是 `TimeMs,Field,Value,Text`：每个已接收字段分别占一行，同一条样本多个字段可共用 `TimeMs`（本机接收时刻的 Unix 毫秒）；数值填 `Value`，文本填 `Text` 且数值栏为 0。GH 则按功能写宽表，一条样本一行；列顺序由对应配置决定，未出现的已配置数值列可补 0，不代表设备测到了 0。

例如，分隔符样本 `23.5,,OK,7` 可能得到以下字段（时间仅示意）：

```csv
TimeMs,Field,Value,Text
1700000000123,temperature,23.5,
1700000000123,state,0,OK
1700000000123,ch3,7,
```

## 注意事项

- **试解成功但没有实时曲线**：确认设备实际送到了同一会话和 RX，规则已应用，行尾/同步字节是实际字节；JustFloat 需要第一个尾标同步。选中同一解析源，再勾选实际出现的数值通道。
- **数值杂乱、错位或丢行**：先看终端 HEX 原始字节，再对照端序、符号位、字段宽度、空列、单位和帧头/尾。发生断线、数据缺口或改绑时不要拼接前后残片；二进制无头或损坏后不能自动保证重同步。
- **想保留可复核的逐字节证据**：另外开启设备原始收发录制。解析 CSV 不保存完整帧、校验字节、失败消息或原始二进制，不能用来无损重建整个数据流。

![设备协议与记录界面](../images/protocols.jpg)

## 混合日志验收矩阵

以下功能适用于包含混合日志解析的新版构建。旧版安装包若没有「分隔格式」或「前缀处理」控件，需要升级后才能配置。首次保存新版草稿会把旧草稿复制到新格式；旧版文件保留不变，回退时仍能打开旧草稿。

同一条 **分隔符**（`line-delimited`）规则只能选择一种映射方式。在 **分隔格式** 选 **按列** 或 **按字段名**，再在 **前缀处理** 选择要解析的正文。

- **按列**（按列位置，默认，兼容旧规则的列映射）：仍以从 1 开始的列号映射。空列保留位置；中间某列没有值不会让右侧列左移。
- **按字段名**：适合字段出现顺序可变的日志。在 **字段映射** 里按逗号分条，格式为 `键:别名[:值个数][:number 或 text]`，默认 1 个数值；`state:status:text` 声明一个文本值。键区分大小写，以 ASCII 字母或下划线开头，可包含数字、下划线、点或连字符。正文接受 `key=值`、`key:值`、`[key]:值` 或 `[key]=值`。标量输出别名，固定长度的多值字段按 `别名_ch0`、`别名_ch1`……输出。字段之间可用逗号或空格、Tab 分隔；一个字段的多个槽用逗号分隔，槽数必须与声明一致。若最后一槽为空，要再加一个分隔逗号，例如两槽的 `raw:1,,`。未配置的键会跳过，不会占用已配置字段的槽；未出现的已配置键不会补值。至少出现一个已配置键才输出这一帧；同一个已配置键不能重复。
- **前缀处理**：默认 **整行**。若日志头有固定标记，选 **标记之后** 并填写 **前缀标记**。解析器取第一个完全匹配的标记之后的正文并去掉两端空白。若日志头结构变化，选 **正则捕获**，在 **载荷正则** 中写含命名捕获组 `payload` 的表达式，只解析捕获的正文。找不到标记、未匹配或未捕获到正文时跳过该行，不回退到整行，也不把日志时间戳当成通道。
- **数值槽**：先按有限十进制数解析，`0`、`-0` 和指数写法都是真实数值。一个预期数值的槽为纯 ASCII 字母（例如 `ld`，不包括 `NaN`、`Inf`、`Infinity`）或为空时，保留该槽位置但不输出数值点、不补成 0；同帧其他有效字段继续输出。显式 `text` 槽中的 `ld` 保留为文字。原始收发记录不变。

纯文本、波形文本和 JSON Lines 也支持 **前缀处理**，提取正文后仍按各自规则解析。正则表达式和波形正则可以直接将前缀写进匹配模式，不另套一层选择器；为避免把启动日志当波形，默认的无标签空白分隔行要求首槽是数值；例如 `1 ld 2` 可解析，而 `boot 123` 或 `ld 1 2` 跳过。显式正文选择、带标签或使用逗号／分号的行可以保留开头的字母缺值。二进制协议不做文本前缀处理。

下列均为合成验证输入，不来自设备日志。试解可直接粘贴正文，设备实发的每行仍需要 LF 或 CRLF。

¹ 日期前缀正则：

```regex
^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+\]\s*(?<payload>[+-]?\d+,.*)$
```

| 协议 | 规则 | 输入（行尾未显示） | 预期结果 |
| --- | --- | --- | --- |
| `line-delimited` | 按列，映射 `1:left,2:right` | `31,ld` | `left=31`；无 `right` 点 |
| `line-delimited` | 同上 | `NA,LD` | 保留一帧，没有数值点 |
| `line-delimited` | 同上 | `0,1e-3` | `left=0`，`right=0.001` |
| `line-delimited` | 按列，映射 `1:state:text,2:value` | `ld,-1.2e3` | 文本 `state=ld`，数值 `value=-1200` |
| `line-delimited` | 按字段名，映射 `raw:raw:3,flag:flag` | `[flag]=0, misc:9, [raw]:1,ld,3` | 按映射顺序得到 `raw_ch0=1`、`raw_ch2=3`、`flag=0`；没有 `raw_ch1`，跳过 `misc` |
| `line-delimited` | 同上 | `flag=5` | 只有 `flag=5`，不补 `raw` |
| `line-delimited` | 按列，字面标记 `DATA:`，映射 `1:left,2:right` | `[12:34] STATUS DATA: 31,ld` | 只有 `left=31`，不解析时间戳 |
| `line-delimited` | 按列，正则 `^.*? DATA[ ]+(?<payload>.*)$`，同一映射 | `[12:34] DATA 0,1e-3` | `left=0`，`right=0.001` |
| `line-delimited` | 同一正则 | `[12:34] STATUS 0,1e-3` | 无匹配，不解析整行 |
| `line-delimited` | 按列，日期前缀正则¹，映射 `2:device_time:text` | `2026-01-02 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31` | `ch0=31`、`ch2=-166`、`ch11=8760262`；`device_time` 保留正文里的日期原文；无 `ch10` 点 |
| `line-delimited` | 按列，标记 `[HRV]`，映射留空 | `00> [00:00:43.490,339] <dbg> driver: sensor: [GH][D][HRV] 440, 338, 0, 0, 25, 2` | 仅 `ch0`–`ch5`，中间两个 0 保留 |
| `line-delimited` | 按字段名，标记 `DATA`，映射 `hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2` | `DATA hrv_fi=302,gs=0,ld,2,CF:0,3,GF=ld,ld,raw:101,102,` | `gs_ch0=0`、`gs_ch2=2`、`raw_ch0=101`、`raw_ch1=102`；跳过 `CF`，`gs_ch1` 和 `GF` 两槽没有点 |
| `line-delimited` | 同上，所有数值槽缺失 | `DATA hrv_fi=ld,gs=ld,ld,ld,GF=ld,ld,raw:ld,ld` | 保留一帧，所有数值通道留空 |
| `line-delimited` | 同上，下一条有效数据 | `DATA hrv_fi=303,gs=1,2,3,GF=8,ld,raw:104,105` | `GF_ch0=8`，`GF_ch1` 仍为空；其他通道维持原名和槽位 |
| `line-delimited` | 普通分隔符，COM9↔COM10，标记 `DATA ` | `INFO 900,1` → `DATA 31,ld` → `DATA NA,ld` → `DATA 0,1e-3` | 忽略 INFO；共 3 帧，中间帧全缺测；CSV 只有 `left=31`、`left=0`、`right=0.001` 三条数值记录 |
| `plain-text` | 纯文本，标记 `DATA:` | `uptime=10` → `DATA: x=ld` → `DATA: x=0` | 忽略未标记行；一帧缺测，后一帧 `x=0` |
| `wave-text` | 波形文本，标记 `DATA:` | `boot 123` → `DATA: ld,2e2,0` → `DATA: ld;MISSING` | 第一行无匹配；第二行 `CH2=200`、`CH3=0`；最后一帧全缺测 |
| `json-lines` | JSON Lines，标记 `DATA:`，指针 `/x` | `boot {"x":3}` → `DATA: {"x":0}` → `DATA: {"x":"ld"}` | 忽略未标记行；数字 `0` 入图；JSON 字符串仍不是数值 |

### 补齐的样本与边界用例

| 协议 | 配置或场景 | 输入 | 预期结果 |
| --- | --- | --- | --- |
| `line-delimited` | 按列，映射 `1:value` | `ld,0` → `ld,ld` → `-1.2e3,2` | 首帧只有 `ch1=0`；次帧全缺测；末帧 `value=-1200`、`ch1=2`。 |
| `line-delimited` | 按列，HRV 正则含 `payload` | `[HRV] 440,338,ld,0,25,2` → `[HRV] AlphabeticalPlaceholderLongerThanThirtyTwoCharacters,,MISSING` → `[HRV] ` | 首帧 `ch2` 留空、`ch3=0`；第二帧全缺测；第三行未匹配。 |
| `line-delimited` | 按字段名：固定槽 `raw:raw:2` | `raw=1,`；`raw=1,2,3`；`raw=1,2 raw=3,4` | 分别因槽不足、槽过多、同键重复报 `InvalidField`。 |
| `line-delimited` | 按字段名：方括号键与空格边界 | `#[ch_num]:1, [all_num]:3, [ch_id]:6, [rawdata]:344075, [ipd_pa]:3691520 [agc_info]:2621440` | 取 `#` 之后，6 个字段均可读；`ipd_pa` 与 `agc_info` 可只用空格分开。 |
| `line-delimited` | 按字段名：顺序变化、空槽、未知键 | `[raw]=ld,3.5e1 GF=4,NA gs=1,,0 hrv_fi=-7` → `[hrv_fi]:ld raw:ld,NA,` → `CF:0,3` | 首帧 `raw_ch1=35`、`GF_ch0=4`、`gs_ch0=1`、`gs_ch2=0`、`hrv_fi=-7`；次帧全缺测；最后未匹配。 |
| `line-regex` | 命名捕获，`x:x,y:label:text,z:z` | `info TAG ld,ld,9` → `info TAG 0,ld` → `unmatched` | 首帧 `z=9`，两帧都保留文本 `label=ld`；次帧 `x=0`；第三行未匹配。 |
| `wave-regex` | 两个位置捕获，全部允许字母或数字 | `junk` → `TAG ld,1` → `TAG ld,missing` → `TAG 0,2` | 忽略首行；后续依次只有 `CH2=1`、全缺测、`CH1=0` 与 `CH2=2`。 |
| `wave-text` | 整行，无标签空白分隔 | `boot ready` → `boot 123` → `ld 1 2` → `1 ld 2` → `1 NA 2` | 前三条无匹配；后两帧各有 `CH1=1`、`CH3=2`，不补 `CH2`。 |
| `plain-text` | UTF-8、CRLF 与跨包 | `温度=25.5\r\n hr = 72\nready\n` | 穷举各字节切分点，两条样本加一条文本提示均保持原顺序。 |
| `plain-text` | 非有限值、坏字段与编码错误后恢复 | `x=NaN` → `=9` → `x=inf` → 无效 UTF-8 → `x=7` | 前四条不生成样本；下一条生成 `x=7`。断流时半帧不拼到下条。 |
| `line-delimited` | 旧版列映射与别名 | `23.5,,OK,7` | 第 2 槽为空，第 3 槽可按文本映射，末列仍是 `ch3=7`。 |
| `json-lines` | 流式 JSON、换行与 JSON Pointer | JSON 每行独立；数值字段、错误行、合法后续行 | 切包不会丢帧，坏行不产生数值，后续有效 JSON 独立生效。 |
| `wave-text` | 旧有标记与数值混合语法 | `1,2,3`；`ADC=0x3FF temp = -0b101`；`1,,3`；`1,y:5` | 分别为三路、`ADC=1023` 与 `temp=-5`、`CH1=1` 与 `CH3=3`；最后的混合语法不出帧。 |
| `wave-regex` | 命名及位置捕获、全匹配模式 | `T=23.5C H=45%`；`ADC=0xFF y=-5`；`x2` → `1x3` | 前两例分别得 `T=23.5/CH2=45`、`CH1=255/CH2=-5`；最后缺首捕获也不改变 `zz`、`aa` 的顺序。 |
| `justfloat` | 同步尾标与恢复 | LE `f32(1)` → `01 02` → `NaN` → 512 个 `04` → LE `f32(-2.5)`；各段后接 `00 00 80 7F` | 第一段仅同步；错误长度、非有限量和超长段不出数值；正常末段输出 `CH1=-2.5`。 |
| `wave-binary` | 同步头 `AA 55`，布局 `>2h<xBf`；无头 `bB` | `00 AA AA 55 FF FE 00 01 02 00 00 00 80 3F`；`FF FF` | 第一例跳过前噪声与填充，结果 `[-2,1,0,1]`；第二例区分有符号 `-1` 和无符号 `255`。 |
| `gh-uprotocol` | GH3220 绝对帧、压缩帧、分片与回复 | 参考向量；切包、坏 CRC、序号跳变、绝对帧重同步（见索引） | 校验错误与帧丢失不产生伪样本；重新收到有效绝对帧后独立恢复。 |
| `gh-rpc` | GH RPC `G` 与类型化回复 | 分片、变长数、增量、NUL 字节、无符号低位（见索引） | 仅完整且类型正确的载荷生成样本；按原始字节保留二进制字段。 |
| `rpc` | 通用 RPC 封帧与恢复 | 参考向量覆盖每个切分点、坏校验、乱流和长度上限 | 保留键和不透明参数；坏帧不吞掉后续合法帧，不尝试按 GH 样本解码。 |
| `wave-text` / `justfloat` | 本机 TCP：两会话分别切包；随后重绑 | `a:2,b:3\rb:4`；`00 00 80 7F 00 00 28 42 00 00 80 7F` | 文本两帧，二进制 `CH1=42`；重绑后旧来源不可读，新来源初始无数据。 |

### 协议测试用例完整索引

以下四表共列 **255 个具名用例**，包含早期用例，一个测试函数一行。范围包括所有核心协议测试，以及协议会话、CSV 录制、配置、Lua 协议接口、协议页面和独立测试端。不是 Janus 全项目的测试总数。可用表内测试名和模块／目标定位源码，查看全部测试数据和参数组合；上面的样本为脱敏等价输入。共用层测试不绑定某一种线协议。

独立测试端逐一检查 8 种模式的数据会变化：`plain`、`delimited`、`regex`、`json-lines`、`wave-text`、`wave-regex`、`justfloat`、`wave-binary`。这不是 8 种格式都连接了实体设备。

#### 核心解析、封帧与声明: `janus-protocols` (127)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| `gh-uprotocol` | `event_fifo_and_cascade_limits` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `mode_and_sampling_formats_are_distinct` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `operations_reject_cross_profile_and_bad_lengths` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `register_wire_and_evidence` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-rpc` | `call_replies_are_strict_arrays` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `config_batch_is_one_frame_and_requires_its_own_return` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `invalid_requests_never_encode` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `secure_reply_is_not_ack_or_error` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `opened_functions_accepts_sdk_zero_prefix_but_not_query_echo` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_disabled_references_are_not_send_capabilities` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_golden_queries_and_strict_returns` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_locked_exact_legacy_endianness_and_dual_modes` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` | `typed_command_register_read_checks_echo_direction_length_and_crc` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` | `typed_command_register_table_is_bounded_by_legacy_fifty_pair_batches` | `capabilities::typed_command` | 自动化夹具 |
| `gh-rpc` | `typed_command_rpc_returns_need_final_direction_invoke_type_and_count` | `capabilities::typed_command` | 自动化夹具 |
| `plain-text` | `damaged_frames_never_yield_numbers_or_join_across_gaps` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `encoding_accepts_one_line_only` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `every_split_of_utf8_crlf_and_multiple_samples_is_equivalent` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `exact_versions_and_isolated_instances` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `malformed_preframed_input_never_injects_channels` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `overflow_discards_until_delimiter_not_just_the_prefix` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `preframed_and_streamed_samples_agree_without_losing_channel_identity` | `codec_fixtures` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `editable_function_masks_can_only_come_from_the_semantic_catalog` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `every_catalog_command_has_a_builtin_row_and_all_controls_are_declared` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `layout_load_does_not_grant_missing_or_unverified_capabilities` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `version_limits_and_yaml_features_are_checked_before_loading` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `every_wire_bit_is_selectable_or_preserved_as_unknown` | `function_mask::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `named_masks_are_protocol_specific` | `function_mask::tests` | 自动化夹具 |
| `gh-rpc` | `binary_keys_and_noncanonical_array_keys_remain_lossless` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `groups` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `indexed_chain_wraps_but_is_bounded` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `legacy_fixtures` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `orphan_tail_blocked_across_chunks` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `poisoned_routes_bounded_and_reset` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `sample_delta_keeps_unsigned_low_word_and_unknown_id` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `typed_wire_vectors_preserve_nul_and_binary_arrays` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `validation` | `gh_rpc::tests` | 自动化夹具 |
| `gh-uprotocol` | `header_bits` | `gh3220::data::tests` | 自动化夹具 |
| `gh-uprotocol` | `plain_record` | `gh3220::data::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_doc_example` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_negative_delta` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_with_tags` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `labels_require_exact_function_and_index_and_never_imply_units` | `gh3220::labels` | 自动化夹具 |
| `gh-uprotocol` | `all_declared_groups_keep_sparse_ordinals_and_omit_unreported_fields` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `alternate_absolute_delta_packets_reseed_without_changing_layout` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `compressed_agc_padding_and_invalid_layout` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `delta_wrap_loss_crc_and_reseed` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `loss_on_one_function_does_not_poison_another_baseline` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `mixed_envelopes_preserve_error_order` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `plain_reference_field_order_and_splits` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `plotted_channels_exclude_identifiers_and_register_words` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `soft_agc_flag_is_only_metadata_for_compressed_non_ecg` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `splice_sequence_recovery_and_signed_result` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `strict_lengths_fifo_and_event_no_ack` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `zipped_ambient_is_absolute_and_agc_delta_is_not_raw` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `adapter_keeps_distinct_runtime_and_monitor_limits` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `adapter_queries_match_pre_vendor_bytes_and_reject_other_shapes` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `all_splits_and_coalescing` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `crc_failure_rescans_embedded_reply_without_rewriting_bytes` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `explicit_read_is_not_a_reply` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `noise_bad_length_crc_and_back_to_back_traffic` | `gh3220::tests` | 自动化夹具 |
| `json-lines` | `fragmented_json_and_recovery` | `json_lines::tests` | 自动化夹具 |
| `json-lines` | `validate_mapping_and_commands` | `json_lines::tests` | 自动化夹具 |
| `line-delimited` | `aliases_and_automatic_names_never_share_a_channel` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `automatic_projection_bounds_entire_rows` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `byte_splits_and_empty_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `configuration_bounds` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `delimited_aliases_overlay_numeric_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `delimited_metadata_preserves_physical_order_without_changing_raw_events` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `dense_rows_stop_atomically_and_recover` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `malformed_fields_do_not_shift_or_drop_siblings` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `name_and_total_schema_bytes_are_bounded_before_trimming` | `line_rules::tests` | 自动化夹具 |
| `line-regex` | `named_and_indexed_only_first_match` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `ordered_schema_keeps_late_and_aliased_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `projected_text_bytes_checked_before_copying` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `recover_overflow_utf8_and_eof` | `line_rules::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `both_drivers_cancel_before_send_and_after_first_ack` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_legacy_whole_file_size_and_signed_marker_supported` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_normal_wire_vector_and_address_overflow` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_rejected_end_never_reports_completion` | `ota::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `invalid_offsets_failure_codes_and_mismatched_hash_rejected` | `ota::tests` | 自动化夹具 |
| SMP/MCUmgr OTA | `mcuboot_tlv_digest_covers_header_payload_and_protected_fields` | `ota::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `timeout_corruption_and_wrong_ack_never_advance_or_retry` | `ota::tests` | 自动化夹具 |
| SMP/MCUmgr OTA | `unsigned_mcuboot_structural_inspection_is_not_authentication` | `ota::tests` | 自动化夹具 |
| `plain-text` | `a_line_split_across_packets_is_delivered_once` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `complete_lines_are_split_on_lf` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `crlf_is_normalised_to_a_single_break` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `encode_appends_a_newline_only_when_missing` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `flush_returns_the_trailing_partial_line` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `non_utf8_bytes_are_replaced_instead_of_panicking` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `oversized_lines_are_emitted_and_counted_as_dropped` | `plain_text::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `attachments_preserve_interleaved_columns` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `profile_legacy_repack_preserves_zero_and_high_timestamp` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `project_rows_no_fabricated_time_or_zero` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `reject_yaml_expansion_and_authority_changes` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_query_and_allowlist` | `profile::tests` | 自动化夹具 |
| `gh-rpc` | `typed_command_rpc_requires_secure_return_not_request` | `profile::tests` | 自动化夹具 |
| `rpc` | `builder_defaults_and_wire_limits` | `rpc_frames` | 自动化夹具 |
| `rpc` | `checksum_and_layout_errors_recover_without_swallowing_next_header` | `rpc_frames` | 自动化夹具 |
| `rpc` | `independent_streams_and_gaps` | `rpc_frames` | 自动化夹具 |
| `rpc` | `legacy_vectors_at_every_split` | `rpc_frames` | 自动化夹具 |
| `line-delimited` | `malformed_selectors_and_named_schema_do_not_open_and_token_scans_are_bounded` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `mapped_missing_sample_is_not_a_global_error_or_a_dropped_frame` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `named_fields_skip_unknown_and_keep_stable_tuple_positions` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `prefixed_columns_keep_original_physical_positions` | `session::mixed_log_tests` | 自动化夹具 |
| `line-regex` / `wave-regex` / `wave-text` | `regex_missing_is_sparse_and_explicit_text_is_not_filtered` | `session::mixed_log_tests` | 自动化夹具 |
| `plain-text` / `wave-text` / `json-lines` （解析）; `wave-binary` / `justfloat` / `gh-uprotocol` / `gh-rpc` / `rpc` （拒绝） | `selected_codec_grammars_remain_distinct_and_binary_rules_rejected` | `session::mixed_log_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_commands_preserve_identity_and_partial_state` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_faults_are_ordered_and_do_not_hide_next_frame` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `exact_config_and_version` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` | `gh_function_info_is_not_a_reply_or_sample` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `gh_samples_keep_function_order_sparse_channels_and_missing_values` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `line_budget_spans_all_internal_chunks` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `previews_cannot_cross_protocols` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `rows_retain_mixed_fields_and_do_not_cross_streams` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `streaming_chunks_preserve_all_rows` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `bindings_never_share_partial_bytes_or_paths` | `session::tests` | 自动化夹具 |
| `rpc` / `gh-rpc` | `exact_identity_and_typed_rpc` | `session::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `all_forms_open_registered_decoders` | `simple_schema::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `rejects_changes_to_closed_contract` | `simple_schema::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `strict_drafts_and_one_based_columns` | `simple_schema::tests` | 自动化夹具 |
| `wave-text` | `channel_budget_is_per_session_and_does_not_renumber` | `waveform::tests` | 自动化夹具 |
| `justfloat` | `float_sync_drops_first_segment_and_recovers` | `waveform::tests` | 自动化夹具 |
| `wave-binary` | `packed_layouts` | `waveform::tests` | 自动化夹具 |
| `wave-regex` | `regex_modes` | `waveform::tests` | 自动化夹具 |
| `wave-regex` / `justfloat` / `wave-binary` | `source_order_of_optional_wave_regex_and_numbered_formats` | `waveform::tests` | 自动化夹具 |
| `wave-text` | `text_styles_reject_mixed_or_diagnostic_lines` | `waveform::tests` | 自动化夹具 |

#### 设备会话、CSV 与持久化: `janus-services` (69)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| `gh-uprotocol` | `gh_function_info_stays_out_of_rows_and_clears_with_binding` | `app_service::protocol::tests` | 自动化夹具 |
| `gh-uprotocol` | `gh3220_uses_custom_v2_csv_source_keys_not_header_labels` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `live_snapshot_fields_follow_dynamic_arrival_not_spelling` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `protocol_history_evicts_old_rows_without_counting_parser_errors` | `app_service::protocol::tests` | 自动化夹具 |
| `gh-rpc` | `rpc_live_order_matches_recorded_csv_and_handles_late_fields` | `app_service::protocol::tests` | 自动化夹具 |
| `line-delimited` | `sparse_delimited_fields_follow_binding_column_order` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `text_bytes_can_evict_history_long_before_the_record_limit` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `protocol_revision_is_atomic_per_device_and_preserves_raw_packets` | `app_service::serial_tests` | 自动化夹具 |
| `plain-text` | `protocol_uses_selected_service_even_for_identical_characteristic_uuids` | `ble_protocol_paths` | 模拟 BLE（`ble-native`） |
| `gh-uprotocol` | `gh3220_pair` | `gh3220_uart` | 虚拟串口验收（本轮未重跑） |
| `gh-uprotocol` | `gh3220_peer` | `gh3220_uart` | 交互测试端（不计默认通过） |
| `gh-uprotocol` | `sdk_vector` | `gh3220_uart` | 自动化夹具 |
| `gh-rpc` | `ghrpc_pair` | `ghrpc_uart` | 虚拟串口验收（本轮未重跑） |
| `gh-rpc` | `ghrpc_peer` | `ghrpc_uart` | 交互测试端（不计默认通过） |
| `gh-rpc` | `independent_version` | `ghrpc_uart` | 自动化夹具 |
| 共用层（无单一协议） | `caller_timeout_quarantines_a_late_wire_reply` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `cancelling_an_outstanding_query_rejects_a_late_same_kind_response` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `current_uses_bound_mapping_then_configure_uses_a_private_decoder` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `declared_commands_reference_real_executable_capabilities` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `every_descriptor_opens_and_line_rules_remain_local` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `external_script_handles_are_session_local_and_gh_queries_require_a_match` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `repeated_live_bind_keeps_pending_frames_but_rotating_binding_does_not` | `lua_protocol::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `cannot_publish_another_name_or_wrap_at_segment_limit` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `concurrent_writers_claim_unique_segments` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `device_names_preserve_labels_hide_ids_and_share_collision_sequence` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `late_collision_retains_both_files` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `reserved_names_paths_and_addresses_rejected_before_io` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `stable_name_and_no_reuse_of_published_or_stale_files` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `utc_boundary_dates` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `absolute_delta_and_fragment_flags_do_not_change_layout` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `file_in_place_of_root_reports_failure_without_publish` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `function_directory_must_not_be_a_link` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `late_collision_is_publication_failure_not_an_invented_gap` | `protocol_csv::tests` | 自动化夹具 |
| `gh-rpc` | `rpc_integer_round_trip_layout_and_crash_tail_salvage` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `saturated_channel_closes_at_first_gap_and_never_blocks` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `settings_and_function_directories_are_lazy` | `protocol_csv::tests` | 自动化夹具 |
| `plain-text` （模拟） | `no_id_commands_require_preview_confirmation_and_timeout_resync` | `protocol_mock` | 自动化夹具 |
| `plain-text` （模拟） | `plot_consumes_only_current_route_and_revision` | `protocol_mock` | 自动化夹具 |
| `plain-text` （模拟） | `protocol_revision_and_route` | `protocol_mock` | 自动化夹具 |
| 共用层（无单一协议） | `corrupt_unknown_duplicate_or_busy_files_are_not_overwritten` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` | `delimited_profiles_preserve_empty_and_explicit_mappings` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` | `named_drafts_round_trip_and_replace_without_live_state` | `protocol_profiles::tests` | 自动化夹具 |
| 共用层（无单一协议） | `new_catalog_copies_legacy_on_first_save_and_never_overwrites_it` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` / `json-lines` | `prefixed_named_and_json_profiles_round_trip_without_changing_existing_profiles` | `protocol_profiles::tests` | 自动化夹具 |
| `line-regex` | `named_regex_keeps_the_same_row_and_rejects_invalid_configuration` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `named_vectors_live_tcp_preserve_holes_and_csv_records_only_values` | `protocol_service` | 本机 TCP |
| `line-delimited` | `numeric_placeholders_keep_the_whole_sample_cursor_without_zero_filling` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `prefixed_delimited_preview_retains_columns_and_does_not_guess_from_info` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `preview_uses_complete_records_and_discloses_cursor_gaps` | `protocol_service` | 自动化夹具 |
| `line-delimited` / `gh-uprotocol` | `tcp_commands_and_two_bindings_are_isolated` | `protocol_service` | 本机 TCP |
| `gh-uprotocol` / `gh-rpc` | `active_binding_allows_external_stop_and_tracks_only_acknowledged_masks` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `automation_and_protocol_transactions_exclude_each_other_before_submission` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `disconnect_retires_pending_and_legacy_rpc_preview_cannot_bypass_typed_path` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `function_selection_uses_the_current_protocol_and_never_writes` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_cancels_at_request_time_not_delayed_close_time` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_preserves_only_timely_queued_acknowledgements` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_dispatch_emits_exactly_one_known_read_only_call` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_does_not_admit_actual_tcp_or_forged_uart_identity` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_receipt_expires_and_matches_every_identity_part` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `mode_ack_replaces_registration_and_clears_opened_functions_only_on_success` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `rpc_config_reserves_completion_and_quarantines_an_interrupted_begin` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `timeout_then_late_reply_quarantines_even_after_rebind` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `tx_and_notifications_are_not_ack_and_invalid_previews_never_transmit` | `protocol_transaction` | 自动化夹具 |
| `line-delimited` | `mixed_log_pair` | `simple_uart` | COM9↔COM10 虚拟串口（此前实测） |
| `line-delimited` / `line-regex` | `saved_drafts_roundtrip_with_exact_aliases` | `simple_uart` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_pair` | `simple_uart` | 虚拟串口验收（本轮未重跑） |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_ui_peer` | `simple_uart` | 交互测试端（不计默认通过） |
| `wave-text` / `justfloat` | `waveform_tcp_binding_isolation_and_rebind` | `waveform` | 本机 TCP |
| `wave-text` | `waveform_txt_requires_regular_utf8_and_accepts_final_line` | `waveform` | 自动化夹具 |

#### 界面、侧栏与试解: `janus-ui` (52)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| 共用层（无单一协议） | `bound_scene_uses_mock_sources_not_example_data` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `diagnostic_source_is_only_a_unique_uart_rx_binding` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `exact_protocol_scene_routes` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `fixture_expectations_do_not_mutate_real_catalog` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `raw_history_keeps_device_time_and_decode_result_in_separate_columns` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `raw_status_uses_applied_metadata_not_the_fixture` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `sample_validation_skips_invalid_rows_and_recovers_after_lf` | `parity::tests` | 界面回归 |
| `line-delimited` | `mixed_log_editor_round_trips_mode_prefix_and_mapping` | `profile::tests` | 界面回归 |
| 共用层（无单一协议） | `profiles_round_trip_without_changing_field_types_or_order` | `profile::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `lists_are_atomic_and_bounded` | `schema_form::device_form::tests` | 界面回归 |
| `gh-uprotocol` | `factory_reads_are_little_endian_and_session_scoped` | `schema_form::factory_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `multiple_drafts_clear_independently_and_revoke_preview` | `schema_form::function_picker::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `readback_uses_protocol_specific_names_and_only_unknown_count` | `schema_form::function_picker::tests` | 界面回归 |
| `gh-uprotocol` | `catalog_keeps_shared_opcodes_but_not_composite_workflows` | `schema_form::local_readout::tests` | 界面回归 |
| `gh-uprotocol` | `only_passive_readouts_and_only_on_gh3220` | `schema_form::local_readout::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `register_rows_require_explicit_service_gate_and_profile` | `schema_form::register_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `register_values_are_hex_counts_are_decimal` | `schema_form::register_form::tests` | 界面回归 |
| `gh-rpc` | `empty_date_tracks_now_and_custom_date_does_not` | `schema_form::rpc_clock::tests` | 界面回归 |
| `gh-rpc` | `selected_clock_rejects_dst_gap_and_fold_and_keeps_explicit_offset` | `schema_form::rpc_clock::tests` | 界面回归 |
| `gh-rpc` | `rpc_pairs_only_no_cross_profile_reuse` | `schema_form::rpc_form::tests` | 界面回归 |
| `gh-rpc` | `rpc_returns_are_typed` | `schema_form::rpc_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `start_uses_slot_bits_stop_uses_its_own_selection` | `schema_form::sampling_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `choices_and_page_switches_scope_preview_to_one_device` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `empty_options_leave_a_disabled_field_with_no_executable_value` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `only_registered_gh_queries_dispatch_directly` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `output_schema_requires_exact_bounds_and_safe_text` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `readout_requires_matching_request_command_and_argument` | `schema_form::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `only_numeric_protocols_offer_the_waveform_shortcut` | `sidebar::tests` | 界面回归 |
| 共用层（无单一协议） | `sidebar_binding_is_scoped_and_rejects_stale_or_invalid_requests` | `sidebar::tests` | 界面回归 |
| `line-delimited` | `sidebar_mixed_log_requests_validate_payload_rules_before_rebind` | `sidebar::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `defaults_preview_all_registered_forms` | `simple::tests` | 界面回归 |
| `json-lines` | `pointer_and_channel_are_applied` | `simple::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `preview_notice_follows_locale_without_translating_data` | `simple::tests` | 界面回归 |
| 共用层（无单一协议） | `binding_callback_starts_lazy_recording_and_tracks_only_live_paths` | `tests` | 界面回归 |
| 共用层（无单一协议） | `capture_actions_explain_failures_before_the_worker_starts` | `tests` | 界面回归 |
| 共用层（无单一协议） | `capture_path_stays_locked_until_drain_finishes` | `tests` | 界面回归 |
| `line-delimited` | `column_numbers_start_at_one_and_preserve_empty_cells` | `tests` | 界面回归 |
| 共用层（无单一协议） | `csv_permission_error_suggests_changing_folder_without_exposing_raw_details` | `tests` | 界面回归 |
| 共用层（无单一协议） | `escapes_preserve_literal_bytes_and_utf8` | `tests` | 界面回归 |
| 共用层（无单一协议） | `fresh_binding_selects_all_declared_functions_and_reopen_preserves_subset` | `tests` | 界面回归 |
| `line-delimited` | `mixed_log_preview_matches_the_configured_parser_and_preserves_column_positions` | `tests` | 界面回归 |
| `line-delimited` | `named_vector_preview_preserves_field_order_and_skips_only_missing_slots` | `tests` | 界面回归 |
| 共用层（无单一协议） | `only_protocol_presentation_is_localized` | `tests` | 界面回归 |
| 共用层（无单一协议） | `portable_binding_saves_beside_the_executable` | `tests` | 按需界面验收（本轮未重跑） |
| `json-lines` | `prefixed_json_preview_keeps_literal_escape_sequences` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_footer_uses_live_counts_and_omits_empty_diagnostics` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_revision_and_route` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_tab_caption_follows_locale_without_rebinding` | `tests` | 界面回归 |
| `line-regex` | `regexp_supports_names_and_numeric_captures` | `tests` | 界面回归 |
| 共用层（无单一协议） | `reuse_requires_exact_route_epoch_and_binding` | `tests` | 界面回归 |
| 共用层（无单一协议） | `successful_rebind_updates_one_tab_without_inheriting_device_drafts` | `tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `typed_history_is_bounded_and_does_not_mix_tx` | `tests` | 界面回归 |

#### 独立测试服务: `tests/test_protocol_server.py` (7)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| 自动化测试端（非解析协议） | `test_automation_local_tcp` | `test_protocol_server.py` | 本机 TCP |
| 自动化测试端（非解析协议） | `test_automation_responses_and_tick` | `test_protocol_server.py` | 独立测试端 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `test_default_waveforms_move_and_resync` | `test_protocol_server.py` | 独立测试端 |
| `gh-uprotocol` / `gh-rpc` | `test_gh_streams_start_and_stop` | `test_protocol_server.py` | 独立测试端 |
| `gh-uprotocol` | `test_gh3220_fragmented_registers_and_isolation` | `test_protocol_server.py` | 独立测试端 |
| `gh-rpc` | `test_ghrpc_fragmented_version_and_wrong_checksum` | `test_protocol_server.py` | 独立测试端 |
| 自动化测试端（非解析协议） | `test_serial_style_fragmented_reads` | `test_protocol_server.py` | 独立测试端 |
