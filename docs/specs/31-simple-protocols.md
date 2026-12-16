# 31 · 通用行协议的表单与保存契约

[内置声明](../../crates/janus-protocols/src/simple_schema.yaml) 对应 [L1 校验器](../../crates/janus-protocols/src/simple_schema.rs) 和 [SessionRegistry](../../crates/janus-protocols/src/session.rs) 中的四种通用行格式。其余四种见[波形协议](../guides/realtime-waveforms.md)；配置示例见[八种格式使用指南](../guides/protocol-usage.md)。声明只描述解析草稿，不允许脚本、原始包、任意路径或隐式发包。

|协议 ID|pattern|mapping|function|
|---|---|---|---|
|plain-text|无|无；键值行如 temp=23.5，左侧作通道，右侧须为有限数值|PlainText|
|line-delimited|1–16 字节字面分隔符，默认逗号，支持 `\t`；不是带引号转义的 CSV 语法|映射留空时有限数字按原列生成零起点的 `chN`；一基映射（如 `1:temp,3:note:text`）仅修改指定列，`:text` 不生成数字通道，空列仍计位置|Delimited|
|line-regex|最多 4096 字节，默认 `^(.+)$`|例如 `(?<t>.+)` 对应 `t:temp`，或按组号 `1:temp`|Regex|
|json-lines|最多 1024 字节的 RFC 6901 指针，默认 `/value`，空指针指根|单个数值通道，默认 value，最长 128 字节；不转换带引号的数字|JsonLines|

- 分隔和正则映射最长 4096 字节，最多 32 项。每项 `来源:别名[:number或text]`，省略类型为 number。列序号 1–256；正则组从 1 开始，也可引用实际存在的命名组。别名去首尾空白、非空、不重复、无控制字符，最多 128 字节。由 LineDecoder 最终检查组名、大小和编译限制。
- UI 通过 builtin(id) 取得字段和双语名称。parse(id, pattern, mapping) 生成 Rule；纯文本传两个空串。Line 使用 SessionRegistry::open_config；Json 使用 SessionRegistry::open + NumericMapping。先验证完整草稿，失败不替换当前绑定；每个会话/代次单独解码。选择协议、预览和编辑不触发发送或写盘。
- 保存根目录取自应用已生效的记录设置。function 是经过白名单校验的单一目录段，作为 `<记录目录>/<function>/*.csv` 的分类名，不能使用任意输入、接收通道名或 JSON 路径拼目录。文件命名、分段、防覆盖、写入错误与停止排空由 L2 负责，L1 不接触文件。仅编辑表单不会开启录制。新绑定成功后按现有分类默认录制，可从设备协议 Tab 停止或再次开始。
- 验证：`cargo test -p janus-protocols simple_schema` 覆盖默认声明打开、非法声明拒绝、映射/指针和越界项。实际 UI 绑定、录制文件及串口收发须独立验收。

## 显示排序与录制

来源顺序是实时数据源下拉、通道选择器、默认图例和数据表的基准：分隔符按物理列，正则按捕获或匹配位置，波形标签和纯文本键值按各自流内首次出现；JustFloat 和固定长度二进制按记录位置。缺失值不重排已有列。JSON Lines 只有一个数值映射。

分组 GH 数据以绑定生效的功能 CSV 配置为排序依据：录制的可绘制字段依照实际 CSV 表头的相对顺序，未录制但可绘制的字段按首次出现追加；元数据和诊断列不进入默认图例。通用逐字段 CSV 沿用发出的记录顺序，不是宽表表头，不应用分组 GH 的规则。

## 保存规则与本机验收

录制复用 GH 的后台写入、分段、先同步再发布和不覆盖规则。CSV 编码 UTF-8、换行 CRLF，表头固定 `TimeMs,Field,Value,Text`：每个已解析字段一行，保留小数；只有文本的行数值填 0，数值行的文本列为空。键和值按 CSV 安全转义，非法或未匹配的配置行不落盘。切换绑定或录制起点前的半行不会混进新文件。路径为 `<记录目录>/<分类>/<分类>-<设备>-<协议>-<UTC时间>.csv`。四种分类是 PlainText、Delimited、Regex、JsonLines。分隔符实时界面按物理列排列；底层事件和逐字段 CSV 仍保持原有输出顺序，先输出显式映射（配置顺序），再输出自动列（原始列顺序）；自动别名与显式别名冲突时追加下划线直至唯一。已保存的显式别名和映射语法保持有效，其他有限数字列也会自动出现。分隔符解码每行最多支持 256 列，逐字段 CSV 可保存可解析的列；设备快捷绘图最多显示 32 路，不能据此判断录制字段被截断。JSON Lines 可在设备 Tab 试解、修改和应用指针及通道，旧 UART 草稿文件格式不保存 JSON 映射（当前仅为会话配置）。

此前 Windows COM9/COM10 验证的四种模式各生成一个文件，共 11 行：Delimited 4、Regex 2、PlainText 3、JsonLines 2。包含无数据不建文件、旧半包不跨绑定、启动前/停止后不写、错误行不落盘和字符转义。Windows 正式界面另用分号、`1:temp,3:hum` 完成试解、绑定、显式录制和停止；COM10 实收 `read LF`，有效两行生成四个字段，写入 `temp=-1.5, hum=42, temp=7, hum=9`，无效行未保存。
