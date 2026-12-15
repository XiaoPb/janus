# 30 · GH RPC / GH3036 命令覆盖与验收顺序

基线 `d4c1927`：[schema](../crates/janus-protocols/src/gh_rpc/schema.yaml) 7 页 32 行（1 预览、18 未开放、4 接收、9 本地）。下表是契约审查和待验收项，**不表示已编译、已发包或已通过串口/真机测试**。

## 依据与分层

- [锁版 Rust 命令定义](../third_party/protocol_rust/gh-rpc/src/commands.rs) 7–53 行列出 20 个 Key。当前页面按 16 个主机请求、4 个接收入口分组；另有派生查询和流程，不将 32 行当 32 条发送命令。
- 对照本机 `E:\Code\Goodix\gh3038q_v3.3.0\modules\lierda\gh3036_sdk\gh_protocol\`：H = `gh_rpc_functions.h` 的 wrapper、detail、GHRPC_return 及 gh_static_nodes；C = `gh_protocol_cmd.c` 默认 weak 实现。实际工程可覆盖 weak 函数，构建宏也会改变行为。特别是 H 还注册 FW 为升级入口，不等于用户授权发起升级。
- UI 仅声明有意义的参数；L1 用锁版编码、校验类型与长度，L2 管绑定代次、会话、路由、唯一调用序号、分片顺序及超时。仅在相应帧实际携带 Key 时校验 Key；不能把分片 ACK、通知、写入串口完成当成业务成功。无返回值的调用只报告发送状态，不能凭空加返回值或盲重试。
- 先核固件与旧工具向量，再逐项接 UI → 服务 → 编码 → COM9 → COM10 独立有状态对端 → 回填。每阶段留存提交、原始收发、对应状态、 UI 证据和异常样本；缺依据项单列，不扩大到物理设备。

## 1 · 先做只读

|行 ID|契约|验收或阻塞|
|---|---|---|
|version|GH3X_GetVersion，u8 类型 → u8 数组；H 13–22，C 101–175|类型下拉；最长按 wrapper 的 150 B 核对，处理尾零、空值和非法类型|
|algorithm_versions|复用上行同一版本 Key，不新增操作码|HR、HRV、SpO2、NADT 按固件版本基值加各自偏移；算法未启用字符串不当作版本号|
|link_status|get_chip_link_status，u8 → d8 数组；H 292–315，C 236–247|该实现忽略 type，取寄存器 0000 与 4B4A 比较，相等返回单个 0；非零不能当作连接正常|
|reg_read|GH3X_RegsReadCmd，u16 地址、d32 数量 → u16 数组；H 63–72，C 218–229|限定正数且不超过 200 字及具体包长限制；校验允许地址、设备空闲、数组长度与请求一致|

## 2 · 时间、启停与控制

|行 ID|契约|验收或阻塞|
|---|---|---|
|timestamp|gh_timestamp_set，u32；C 63–69|确认发送时取当前时间，手选日期时间则固定；先核纪元、单位及范围，不把毫秒截断塞入 u32|
|time|gh_time_set，u32 + d8 小时偏移；C 70–79|显示时区，非整小时偏移不得静默截断；DEMO 用 set_time，EVK 分支仅 set_timestamp，不能承诺偏移生效|
|switch|GH3X_SwFunctionCmd，u32 功能位 + u8 控制；C 349 起|后端映射多选，非零掩码，0 启动；确认停止与原启动匹配。含 ADT 可能仅启动 ADT，以实际采样另验|
|chip_ctrl|GH3X_ChipCtrl，u8；C 254–280|唤醒、休眠、软/硬复位枚举；硬复位受宏控制，连接断开非成功回执|
|work_mode、low_power|GHSetWorkModeCmd 为 u8；gh_low_power_cmd 为 u32 + u8；C 446–455|默认函数体空，须确认目标实现。可核打包，不以模拟状态证明固件有效|

## 3 · 寄存器和配置

|行 ID|契约|验收或阻塞|
|---|---|---|
|reg_write|GH3X_RegsWriteCmd，u16 数组；C 196–216|只处理首对地址和值，按单对校验并独立回读。DEMO 地址 FFFE 另触发日志操作，不开放为普通写|
|bit_write|GH3X_RegBitFieldWriteCmd，u16 地址、u8 LSB、u8 MSB、u16 值|0 ≤ LSB ≤ MSB ≤ 15 且值适配宽度；C 249–252 只记日志，缺目标实现|
|bit_list|GH3X_RegsBitFieldWriteCmd，u16 数组|C 231–234 仅日志，元素布局未确认，不拼猜测数组|
|load_config|本地文件选择、预览及校验|空表、非法地址、奇数个字、超容量在首包前拦截|
|download、reg_list、download_sequence|download_config(u8) 与 GH3X_RegsListWriteCmd(u16 数组)，C 41、282–326|仅由完整流程触发：0 清索引 → 分批地址和值 → 1 提交。该版本最多 300 对，超出会被丢弃。失败停发，不补结束、不承诺回滚。DEMO/EVK 异步投递不等于生效|

## 4 · 产测、上行与本地工具

|行 ID|契约|验收或阻塞|
|---|---|---|
|factory_set、factory_get、factory_job|F_SetMode(u8)、F_GetMode(u8) → u16 数组；H 365–411，C 478 起|会话独占，按 1–6 名称选项、结果长度和项目检查；H 缓冲 20 字，C 默认含固定示例值，不能证明实测或合格。作业为本地流程，不是第三个 Key|
|data、event、frame|G、Event 为 u8 数组，F 为 u8 数组与 u32|独立注入、连续与交错上行；核对功能、Frame ID、时间、通道、图表和 CSV；不触发额外命令|
|firmware|FW，u8 数组；H 232–241、C 456–462|本页面被动展示；参考 EVK 可调用 IAP，禁止把消息显示、测试注入或普通查询变为发送升级包|
|transport、session、csv|现有设备、会话和采集服务|核实绑定代次、收发计数、当前文件状态；不要拿主机状态冒充芯片测量|
|factory_files、thresholds、evaluation、references、monitor|本地工具、参考值与独立监测来源|分别验证文件加载、阈值单位范围、统计输入、参考值来源、监测生命周期；缺服务时列缺口，不自动连接设备|

## 5 · 回归门槛

独立比对旧向量，覆盖错误调用编号、同 Key 迟到、坏校验、拆包、粘包、乱序与重复分片、错误返回、超时、断连、重绑和重复点击。回环只证实 PC 端链路；标注未执行、单测、串口、原生 UI 和目标固件证据，不互相替代。

## 已验证的 Windows 结果

- Janus 正式串口服务走 COM9，独立测试端走 COM10，共 22 次交换、13 个 Key；验证普通 CALL、SEND 的最终 Return、错调用号、错误回执、无回执发布、寄存器读写，以及六批 50 对的配置下载。第 301 对拒绝；下载期间不能混入普通查询或裸发。结束后独立读取 `0x1234` 得 `0x5678`。
- Windows 正式 UI 在同一虚拟串口对端验证版本显示 `V01`，完成「开始下载 → 写入本批（1/300）→ 结束下载」后读回 `0x5678`，而不是只根据发送状态判断生效。两种时间行都默认电脑当前时间，原生选择器可选日期和时分秒；显式选择只改变预览，不产生请求。
- 普通 CALL 在线上没有 invoke：目前单飞、按 Key 及返回类型/长度匹配，超时后隔离，不能声称可区分任意重复的同 Key 同形迟到消息。Secure SEND 只以正确 Key、唯一调用号和最终 Return 配对；分片 ACK 不等于完成。配置中断后须重连，不能伪装为设备已回滚。
- 上述结果只适用于隔离的虚拟串口。目标固件的时间纪元、单位、时区语义仍未确认，位域、低功耗和工作模式也不能把旧固件空实现当作真机支持。未连接真机。新接通的动作默认不对普通连接开放。

### 正式会话接入（2026-12-15）

已实现并具备明确契约的 GH RPC 命令不再要求 COM9 测试环境变量，通过当前活动绑定发送；COM9/COM10 全链路回归通过。会话隔离、配置分批、超时和回包校验不变。对端能力缺口（含时钟语义等）不因此自动变成已支持。GH3220_Nordic 是 GH-uProtocol 设备，本次 BLE 结果不算 GH RPC 真机验收。
