# 27 · 旧 GH 协议库复用评估

**结论：优先保留已验证的旧库源码和公开 API，在 Janus 的 L1 用薄适配器接入；不要整套换回旧 manager。** 本文是评估与切换门槛，不表示旧库已 vendoring 或产品已切换。Janus 比对基线 `2974e69`，目录重整 `a83d494`；ComBridge 比对基线 `1e49bcb`。

## 当前实现与等价边界

|范围|Janus 当前|已有证据与差异|
|---|---|---|
|GH3220 µProtocol|未依赖原 crate。采样和差分代码由旧库适配；外层 `gh3220::Decoder`、CRC 分帧、重同步、路由和命令票据是 Janus 实现。|旧格式命令固定向量与界面真机数据已验证。ADT、HR 能解析原始 Frame ID；旧解码器跳过环境光字段，Janus 已输出。压缩 FIFO + AGC 仍未支持，不能说全格式等价。|
|GH3036 / GH RPC|未依赖旧 `rpc` / `gh-rpc`；`rpc/` 和 `gh_rpc/` 根据旧帧、参数及样本格式适配实现。|使用旧库生成的 G、FW、版本消息向量验证不同输入切片下的解码与重编码。旧无功能 ID 时归 0，Janus 保留未知；时间戳差分低字的符号扩展有疑点，必须专测低字高位为 1。没有 GH3036 真机结果。|
|上层行为|配置绑定、路由、命令授权、预览及 ACK、绘图、CSV 由 Janus 自有实现。|CSV 的 136/176 列来自用户声明，不等同旧库/manager 动态表头；这一轮零填充只发生在写文件时。旧 GH RPC manager 的旧 CALL 无 invoke，不能替代 Janus 的回执匹配。|

旧源接口核对：`libs/gh-uprotocol/src/{cmd,frame,data/mod,data/zip}.rs`；`libs/protocol_rust/rpc/src/{frame,package,unpacker,core}.rs` 与 `libs/protocol_rust/gh-rpc/src/{frame_decoder,executor}.rs`。Janus 证据见 `gh3220/samples.rs`、`gh_rpc/tests.rs`、`capabilities/typed_command.rs` 及 [阶段验收](26-yaml-protocol-workspace-execution.md)。

独立验证：旧 `gh-uprotocol` 按原锁文件离线通过 35 项单测、6 项集成测试。旧 `protocol_rust` 离线锁版测试被本机镜像未缓存的开发依赖 `env_logger` 拦住，不能把历史报告当成此次通过。

## 建议迁移顺序

1. **准入**：固定旧仓提交与上游来源，原样留源码、许可证/署名、UPSTREAM 和测试；不得省略第三方通知。µProtocol 声明 `MIT OR Apache-2.0`，其 UPSTREAM 仍要求负责人确认归属及署名；旧 RPC 两个 crate 的清单没有许可证声明，需核对所有者授权后纳入。许可证、依赖和离线测试未解决前不替换发布版。
2. **先接 GH3220 命令与帧**：在 `gh3220/` 的适配器内部使用旧 `cmd`、`Frame` 的编码和单帧校验。Janus 仍负责有界输入、分片、流重同步、显式协议绑定、会话代次和命令许可。先用相同输入比对旧库和现实现，禁止向设备双发。
3. **再接采样**：暂保留 Janus 的流式解码输出。之后对同一离线记录比对功能 ID、Frame ID、掩码、信号/元数据、绝对帧和差分、跨包和丢包恢复。环境光、软 AGC、FIFO 变体和整数边界必须覆盖；旧库少输出字段时，在适配层或最小补丁保留现有能力并记录，不接受悄悄回退。
4. **最后接 RPC**：先接纯帧、值解包和样本模块；核对 32 位低字高位、64 位原始整数、`None` 功能 ID、分片、校验和、方向和回复关联。不要把旧 manager、Tokio executor、自动重试或旧会话状态和 Janus 并挂运行。没有可靠 invoke 的旧固件保持只读预览或禁用；不因替换打开写寄存器、启停、复位或产测。
5. **切换与回退**：L0 仍只传字节；L1 对外保留 `SessionRegistry`、`feed/feed_into`、`preview` 与现有类型；L2 的策略、录制和 L3 UI 不知由哪个实现解码。按协议逐项切换，只允许离线或测试环境并行解码。公开 ID 和版本维持不变，保留单一回退开关，待差分回归与明确获准的同一设备正式界面验收通过再清理旧路径。
