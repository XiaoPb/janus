# v0.6.8 代理 Modbus 写入与模拟器 / Agent Modbus writes and simulator

## 合同与迁移

- `mcp_resident/store.rs` 保留原存储文件及 token 验证方式，schema2 使用 u32；schema0 保留低14位，schema1 保留低16位，超旧 u16 范围拒绝。新位16（写）及17（模拟器）均需独立启用，全部等级预设默认关闭。旧快照不能产生新 grant。
- `lua_connect.rs` 的可写 Modbus lease 与旧只读 lease 分离；不附加、不提升已有设备。`modbus_read.rs` 远程 ticket 分离人工手动预览，冻结 owner、session epoch、目标、值及截止时间。主界面显示可信来源类型、会话编号及实际连接对端，弹窗一次消费；本地批准结果记入 app log（仅票据/会话/代际/结果/已入队请求号，无目标地址或原始值）。L0 最终入队再次检查权限/时限。不自动重试；若精确旧事务结果不可取得，报告 `outcome_unknown`，不能把 submitted 当匹配。
- `mcp_resident/typed.rs` 提供 10 个新工具，具体参数见 [MCP 工具目录](../help/modules/mcp-tools.md)。Lua 1.3 新 Worker 握手拒旧二进制；原 Lua 源码可继续执行，新增授权单独勾选。详见 [Lua API](../guides/lua/zh-CN/api.md)。
- 模拟器单实例归属、回环、内存表长最多4096、分页256、客户端最多4；默认不允许网络写，只有本机用户能更改；不桥接真实设备。撤销/期限/脚本停止释放本 owner 的资源，其他会话不被关闭。

## Verification boundaries / 验收范围

- Migration fixtures: old full-bit snapshots, malformed masks, new independent scope persistence, trust retained. / 旧全位快照、非法掩码、新独立位保存和信任保留。
- Authorization fixtures: different owners, expiry, cancellation, stale session, consumed ticket, matching write responses and final queue deadline. / 不同所有者、超时、取消、旧代际、一次性票据、精确回应和最终入队截止时间。
- Local software integration: loopback Modbus TCP simulator, only local human confirmation, actual Worker and MCP contract, default memory-only simulator isolation. / 隔离本机软件端验证，不对生产设备写入；不宣称物理串口、RS485 时序与真实设备认证。
- No test result is implied by this checklist. Record actual command, SHA, platform, pass/fail and limitations separately. / 此清单不等于实测结果，以实际回归和发布记录为准。

English references: [MCP tools](../help/modules/mcp-tools.en.md) · [Lua API](../guides/lua/en/api.md) · [Modbus guide](../help/modules/protocols.en.md).

### Local acceptance / 本机验证

- Windows Release workspace `cargo test --release --workspace --all-features --locked`, software-only tests: 73 test targets, 1867 passed, 0 failed, 70 ignored (UI 947/0/20); ignored hardware/public-endpoint tests were not enabled. Real packaged-compatible Worker binary and offscreen GPUI HostLink fixture separately exercised typed local TCP/UDP (including actual simulated FC6 result, local-value table and listener release). Actual MCP 2-client loopback exercised FC5/6/15/16 with before-confirm and exact memory readback, revoke/controlled-wall expiry bound to owner and no pre-confirm wire bytes. The primary-window GPUI fixture exercised real Review, Reject and Confirm clicks against software TCP. No physical-device write performed.
- 本次仅本机 Windows Release、实际软件回环及离屏 GPUI 控件；不代表实物 RS485、物理串口写入或 Linux/macOS 真机验收。三平台正式 CI 仍需通过。日志仅记录本机票据、会话、代际、入队/拒绝结果，不记录发送值、地址、凭据。
