# 43 · RTT 实施与验收边界

本文件是 `feature/rtt` 的实施说明；不代表正式版、三平台或真实硬件已经验收。

## 本机 J-Link 桥接

- 在侧栏独立的「RTT」入口点「连接 RTT」，单独打开 RTT 会话标签。当前界面连接已运行的 J-Link 调试会话提供的本机桥接。界面固定地址 `127.0.0.1`，端口默认 `19021`、可在 1–65535 内修改；底层只接受数字回环地址和非零端口。不解析主机名、不连接远端，不安装或切换驱动。
- 第一阶段只处理默认 RTT 通道 0。RX/TX 保留原始字节，包括 `00`、`0D`、`FF`；TCP 读块不是协议帧，也不是固件写入边界。
- 不发送 Telnet 协商或 SEGGER 配置串。SEGGER 仅在连接初期解释配置串，逾时会将其视为下行字节；桥接不会把配置串用作探测或补发；首次发送等待初始配置窗口结束，不阻塞接收。
- 关闭只断开 Janus 自己的连接，不关闭 IDE、停止调试器、重置或刷写目标。重连是显式的新会话，不重放之前的 TX。套接字写成功不等于固件接收或确认。
- RTT 是独立设备类型，不作为普通 TCP 连接配置或 TCP 授权的候选条目。独立 J-Link 会话可用不同端口并行打开；同一本机端口不重复连接。不同时使用两个读取器消费同一 RTT 通道。

## USB 直连

- 生产路径使用 `probe-rs 0.32.0`。进入 USB 直连时自动枚举探针，也可手动刷新；仅在用户点击后读取通道或连接，不会周期性扫描探针。使用默认权限附加用户指定芯片与核，不主动重置、烧录、解除保护或更换驱动。
- 控制块默认 Auto，也可输入 4 字节对齐的手工地址，或读取 ELF/AXF 中的 `_SEGGER_RTT`。地址与描述符须落在所选核心的 RAM 中。
- Up/Down 可分别禁用或选择实际编号，稀疏编号不是数组下标。通道探查只读元数据。联网后的发送成功只表示字节写入选定 Down 缓冲区；满缓冲区最多等待 500ms，超时报已写字节，不自动重放。
- 一支探针同一时间只打开一个 USB 直连会话，单会话可同时比较多条 Up 通道，但只选一条主 Up 接入解析和录制；一条 Down 用于发送。与桥接共用设备页、原始收发和会话生命周期。实际探针、驱动、目标核仍需独立实测。

## 后续实施

1. **定位：**支持 Auto（候选优先，未命中才搜索所选核心允许的 RAM）、快速定位（仅候选）、ELF/AXF 和手工地址。
2. **多通道：**同一探针多 Up 监看已由单一后端轮询并按通道分发；下行一次指定一个通道，后续硬件验收需覆盖稀疏编号和大流量。
3. **上层接入：**以设备会话复用收发和录制；协议、波形与 VT100 复用会话路径；USB defmt 使用 ELF 解码视图，原始数据不被替换；Lua 可按手动授权使用已连接会话；MCP 使用独立权限接入已打开的会话，不继承 TCP 授权，也不替代操作者打开探针，不因 L0 可收发就视为全部已支持。
4. **平台：**桥接用系统 TCP；直连逐台确认 Windows USB 驱动适配、Linux udev 权限和 macOS 真机行为。Janus 不自动替换 J-Link 驱动或申请管理员权限。

## 后置验收

| 场景 | 判定 |
| --- | --- |
| 无硬件回环 | 绑定临时回环端口，检查 RX/TX 二进制、任意分块、EOF/错误、重复连接和非回环拒绝。 |
| J-Link + nRF54L15 DK | 用明确启用 RTT 的固件和已运行的调试会话先验证只读；再用确认能识别固定测试载荷的固件验证 Down 0。 |
| 并行与恢复 | IDE 保持连接；关闭 Janus 后 IDE 不受影响；断开调试会话后 Janus 正确显示断开；人工重连不重放。 |
| 直连与跨平台 | 分别记录 OS、探针、驱动、目标/核、固件版本和 Up/Down 结果，不用回环代替硬件证明。 |

[P0 回环工具与命令](../../tests/rtt-bridge.md) · [SEGGER 桥接说明](https://kb.segger.com/J-Link_RTT_TELNET_Channel) · [probe-rs 探针准备](https://probe.rs/docs/getting-started/probe-setup/)

## USB Direct throughput regression and acceptance

- The previous default J-Link rate was 400 kHz and the transport waited 10 ms for commands before every RX read, even with pending ring data. On a fake ready backlog of 160 alternating-channel chunks, only 74 chunks arrived in 800 ms before the fix.
- Default Auto; manual values 100–50000 kHz; configure via probe-rs before RTT (J-Link SWD after normal attach, other probes before attach); reject unsupported rates rather than silently lowering them. The channel catalog key includes the chosen speed. The transport polls commands once per iteration; after useful RX/TX it immediately polls again, yields after 16 productive iterations, and waits 10 ms only when idle. A full Down ring retains the bounded 500 ms write deadline; no automatic replay or unbounded userspace queue.
- Baseline is separate from Janus: the NCS 3.0.0 nRF54L15DK fixture has 3 Up/2 Down; vendor J-Link requested 4 MHz (later DLL readback reported 2 MHz) 30 s at 500 Hz per waveform/binary stream measured 14989 frames per stream, zero internal sequence gaps, zero additional target drops/skip counters. Vendor 400 kHz 5 s had 184 extra binary drops; this is not Janus evidence.
- For authorized physical A/B use the ignored `rtt::tests::physical_rtt_fixture_benchmark` in the transport test binary. Explicit `JANUS_RTT_PHYSICAL=approved`, `JANUS_RTT_SERIAL`, `JANUS_RTT_CHIP`, `JANUS_RTT_ELF`, `JANUS_RTT_SPEED_KHZ` (auto or explicit kHz), `JANUS_RTT_DURATION_SECS` (5–30), `JANUS_RTT_PUMP=legacy|adaptive`, and a new absolute `JANUS_RTT_OUTPUT` directory are required. Optionally set `JANUS_RTT_LOCATION=auto|quick|manual`; otherwise the fixture uses ELF/AXF. The benchmark reads 3 Up, uses Down0 benign fixture mode commands, records raw streams and compares target counters between FAST/NORMAL, then attempts restoring normal and closes. Never run in CI or while another debugger owns the probe. On this known fixture adaptive Auto requires detected max 2000 and actual 1000, zero measured target drops and sequence gaps; adaptive manual 1000/2000 and supported 4000 also require zero. 400 and legacy runs report losses rather than silently ignoring them.

The probe-rs 0.32 J-Link GET_SPEEDS response depends on the physical interface, which is selected during normal attach; the generic Probe API disallows rate changes after attachment. Use the public ArmDebugInterface/DapProbe control for J-Link SWD and validate its reported rate. Never bypass an unsupported-rate check. Vendor J-Link may accept a requested 4000 kHz without guaranteeing it actually runs at that rate.

### Windows real-hardware A/B

All rows below used Janus probe-rs transport (not vendor DLL), the same PCA10156/nRF54L15 CPUAPP synthetic 500 Hz per Up1/Up2 fixture, matching ELF, 3 Up/2 Down, and the explicitly selected J-Link serial. Rates were applied after normal SWD attachment and checked with DAP's reported speed. Firmware drop deltas and internal host sequence gaps matched in these windows; no new scheduler skips. Earlier disconnected-ring drops were excluded.

| Requested kHz | Pump | Target window | Up1 frames | Up2 frames | Up1/Up2 new drops and gaps |
| --- | --- | ---: | ---: | ---: | ---: |
| 400 | legacy | 10.065 s | 3034 | 3361 | 1997 / 1660 |
| 400 | adaptive | 10.212 s | 3286 | 3662 | 1820 / 1434 |
| 1000 | legacy | 10.060 s | 5015 | 5025 | 0 / 0 |
| 1000 | adaptive | 30.064 s | 15032 | 15022 | 0 / 0 |
| 2000 | legacy | 10.096 s | 5031 | 5041 | 0 / 0 |
| 2000 | adaptive | 30.030 s | 14997 | 15000 | 0 / 0 |
| 4000 | either | not connected | – | – | probe-rs rejected requested rate |

At 400 kHz the adaptive reader improved observed throughput from approximately 301/334 frames/s to 322/359 frames/s while the fixture still produced about 500 frames/s/channel. The 1000 kHz adaptive run measured approximately 500 frames/s/channel for 30 seconds with no measured new target-ring drops or internal sequence gaps. The 2000 kHz adaptive run also sustained about 500 frames/s/channel over 30.030 s with zero measured drops/gaps/skips. These are supported operating points on this test probe for this workload, not a guarantee for arbitrary probes, platforms, larger records, or UI processing. The legacy reader could also sustain this particular load at 1000 kHz; the separate fail-first backlog regression proves the avoidable wait across a ready backlog. A 4 MHz request was rejected by probe-rs both before and after establishing the physical SWD interface; do not bypass it. A subsequent vendor-DLL check explicitly returned 2000 kHz for a 4000 kHz request, establishing that the prior high-rate vendor result used approximately 2 MHz, not 4 MHz. Therefore the probe-rs rejection of 4 MHz on this OB is consistent with its supported clock.

### Native Janus GUI follow-through

An isolated Release GUI candidate was exercised with the physical nRF54L15 DK at a manually selected 1000 kHz. During the FAST-to-NORMAL target window of 210.296 seconds, the fixture accepted 105147 Up1 waveform frames and 105139 Up2 binary frames (approximately 500 frames/s per stream); target-reported drop and scheduler-skip counter deltas were zero. Actual preserved capture file sizes, verified from the files, were 33714 bytes (.dat), 5675 bytes (.idx) and 37419 bytes (.log). These file sizes are **not** per-channel host frame counts: the transport may chunk multiple frames into one event. Exact host stream sequence/gap checks remain the separate 30-second harness measurement above. Raw evidence is preserved in the operator's Janus RTT acceptance directory.

### Software regression boundaries

The old RTT guide replaced the mandatory bilingual use anchor with a J-Link Bridge heading while the embedded help index still referenced the original anchor. Both the 936a17e baseline and the initially edited documents failed the same read-only heading check; the existing headings have now been restored in the two help documents, without modifying the help index.

A separate pre-existing MQTT MessagePack regression remains outside this change: the branch's defmt-decoder 1.2.0 dependency enables serde_json/arbitrary_precision through Cargo feature unification, and rmp-serde serializes the JSON number in the old MQTT format test as an array containing the decimal string rather than the expected numeric value. The raw MQTT test failed at received_format.rs:222 ("rx": ["42"] rather than "rx": 42). Cargo manifests, lockfile and MQTT source are unmodified by this RTT fix. This needs a separate approved mitigation and regression; it is not evidence of an RTT wire loss.

### Automatic debug rate selection

The library does not expose J-Link GET_SPEEDS publicly. After ordinary SWD attach, use only its public DAP set_speed interface: binary search the application range 100–50000 kHz (at most 16 speed configuration attempts; no target ring reads during probing). A success must report the requested rate exactly; only UnsupportedSpeed narrows the range, all other errors terminate immediately. A maximum equal to the app ceiling is labeled at least that rate, not an unrestricted hardware maximum. The first operating rate is max/2 clamped to 100–4000 kHz. At that rate read the same selected RTT control block twice without consuming Up data; compare static channel numbers/names/capacities, not dynamic offsets. Recoverable probe communication timeout/parity/wait/read errors permit a bounded lower-rate retry to 100 kHz; target not found, permission, malformed control block, wrong address/core, or changed catalog fail closed without arbitrary memory scans, resets, unlocks, or ring mutation. Explicit manual rate tries once and rejects mismatch. Other probes try conservative 1000/400/200/100 only on explicit UnsupportedSpeed, report actual negotiated rate and no known maximum. The default user-facing field is Auto and the report displays the actual rate and known maximum; a bounded metadata check is not proof of lossless live streaming.

### Auto physical acceptance after implementation

Using the same uniquely identified PCA10156 fixture and matching ELF, the actual probe-rs transport was tested twice after closing and reconnecting. Requested=Auto, maximum=2000 kHz, actual=1000 kHz, ceiling=false, normal post-attach SWD configuration. Each row compares target-accepted frame counts to decoded per-channel host observations within the measured target window (both matched exactly).

| Mode | Duration | Up1 accepted/observed | Up2 accepted/observed | Target drop, internal gaps and scheduler skips |
| --- | ---: | ---: | ---: | --- |
| Auto, first connection | 30.064 s | 15030 | 15020 | 0 |
| Auto, reconnect | 30.045 s | 15012 | 15022 | 0 |
| Manual 2000 kHz | 10.031 s | 4999 | 5009 | 0 |
| Manual 4000 kHz | connection rejected | – | – | unsupported; zero sends, no rate downgrade |

The two Auto runs decoded 60084 frames in 60.109 seconds with no measured new ring drops, sequence gaps, or scheduler skips. The manual run reported exactly 2000 kHz and did not claim a probe maximum. All runs restored the fixture to normal mode and released the probe; the unsupported-rate run never established an RTT session. These are physical Windows results for this fixture, not universal link guarantees; cross-platform hardware coverage is still separate.

### Final Auto GUI acceptance

The exact isolated Release candidate was exercised against the already approved physical PCA10156 board. The USB Direct form opened with Auto as its default; reading channels displayed Auto, actual 1000 kHz and probe maximum 2000 kHz. A direct connection attempt with manual 4000 kHz showed the precise red error `open failed: probe does not support debug speed 4000 kHz` and created no session. Returning the field to Auto opened the three-Up session with the accessible caption `RTT nRF54L15 · 1000/2000 kHz`; Down0 ping produced the live received PONG at local time 01:03:19.870. The test disconnected and left the Auto setup page ready for another explicit connection. No unsupported-rate fallback, firmware reset or flashing was performed during this GUI acceptance.

Final Release regression: transport 83 passed / 8 ignored; services 223 passed / 3 ignored; RTT-specific transport 14 passed / 1 physical ignored, then manually gated physical runs separately passed; RTT UI 3/3 and embedded Help 10/10; full UI 741 passed / 11 ignored / 1 known pre-existing MQTT MessagePack failure described above. Strict Release Clippy for transport and UI all features passed. The actual hardware benchmark executable used for Auto and manual comparisons has SHA-256 B6151D0A89CC998079770FBAAF64DF1BD8666DA8119A16E400A82E31B8901DE2.


### USB control block discovery

Auto is the default. Both Auto and Quick locate first verify at most eight distinct candidates in selected-core non-alias RAM: an exact chip database entry, the optional SEGGER Cortex-M vector hint (VTOR table offset `0x20`, encoded address plus two), the last successfully validated address for the same serial-identifiable probe/chip/core in this process, and applicable RAM bases. Both read the magic and verify static metadata twice; multiple matches in this phase are an error. A confirmed candidate ends discovery without a RAM search, so this does not guarantee uniqueness outside the candidate list.

Only a clean miss in Auto falls back to scanning selected-core, non-alias RAM. The scanner respects explicit probe-rs ranges (intersects with those maps; exact-only or explicitly empty range settings provide no fallback range). Each range starts with two aligned 4 KiB reads, then grows to blocks of up to 16 KiB after a miss. A 15-byte host overlap covers identifiers split across reads. RAM search immediately returns the first block with a complete descriptor extent and two consistent metadata reads; it does not check for additional blocks, so firmware with multiple blocks should use a matching ELF/AXF or an explicit address. Reads or metadata validation errors are reported instead of pretending a block was validated. Each attempt reads at most 4 MiB and launches no new read after 15 seconds. Quick locate never scans. ELF/AXF and manual address selection remain exact and never fall back. Firmware-linked addresses are not universal chip defaults. See [SEGGER RTT detection](https://kb.segger.com/RTT#Control_block_detection) and [J-Link RTT Viewer](https://kb.segger.com/J-Link_RTT_Viewer).

Historical Windows nRF54L15 DK USB acceptance (original scan-only Auto): the native setup page resolved Auto, ELF, AXF (same fixture ELF contents with an AXF extension), and manual `0x20001100` to the same verified block. Each hardware benchmark enumerated 3 Up / 2 Down, received PONG, and compared accepted versus observed high-rate frames for approximately five seconds. Across all four runs, 20,143 frames matched with zero new firmware drops, sequence gaps, or scheduler skips. The fixture was returned to its normal rate and the probe released.
Historical candidate-only Windows nRF54L15 DK acceptance at the original Auto SWD rate (1000 kHz): three fresh processes each checked one candidate and gave the fallback because this fixture links the block at `0x20001100` without a usable vector hint. Candidate validation took 6.042–6.627 ms, excluding probe attachment and speed setup. After a matching ELF was validated in the same process, Auto checked two candidates, resolved `0x20001100` in 127.063–131.586 ms, and received PONG in all three runs. Independent ELF, AXF (the same ELF bytes with an .axf extension), and manual-address runs also received PONG. Across the six measured windows, 30,265 frames matched with zero new drops, gaps, or scheduler skips. No firmware was changed. A fresh process does not retain the address.

## Explicit local reset and fresh reconnect (v0.6.8)

Ordinary attach, inspection, fallback and reconnect remain non-resetting. Reset is available only for a live session with actual probe-rs target-reset capability and local one-shot confirmation. SEGGER Native and J-Link Bridge have no verified reset contract and remain unavailable. Recheck the exact session generation, effective backend, probe, target, core and RTT metadata before admission; reject busy or queued work and seal the old session. The operation may interrupt execution and change RAM, but never flashes firmware. No MCP/Lua reset or self-confirmation.

A confirmed reset and clean old-session release are separate prerequisites for opening a fresh session. Preserve old disconnected tab history, never replay data or restore old automation, recording or remote authorization. Closing the old tab suppresses a pending reconnect, not a reset already dispatched. Loss of acknowledgement, ambiguous outcome or reconnect failure never triggers a second automatic reset. Distinguish actual reset result, old release and fresh connection in diagnostics.

Acceptance: hardware-free tests exercise unsupported capability, stale confirmation, busy/queued admission, single reset invocation, backend mismatch, cancellation before dispatch, unknown reset/close outcome and no repeat or replay. The previously authorized nRF54L15 lab fixture can prove physical reset only by matching the exact selected probe, chip, core and firmware/ELF; first require its genuine 3Up/2Down metadata and TICK/wave/binary data, record pre-reset uptime/counters, then execute one confirmed reset and clean close, open a fresh independent session, verify new uptime/counter rollback and fresh PING/PONG plus waveform/binary RX, and release the probe. Without definitive new boot evidence, report acknowledgement and reconnect only, not independently proven reset. No physical fixture run in ordinary CI, and no Native/Bridge physical acceptance from mocks.

Physical system-reset experiment (Windows, probe-rs 0.32, authorized nRF54L15 fixture, one request): the existing confirmed RTT session accepted the SDK reset request and retired; the same probe reopened with a fresh session and the expected channel directory. The independent reboot-uptime check failed. A separate ordinary connection (no additional reset, no firmware change) roughly 117–119 s later observed live PONG uptime 4,228,041 and 4,228,430 ms, proving the target application continued its older uptime rather than a fresh boot. Both test connections released the probe. SDK acknowledgement plus reconnect is not physical reset verification. The locked default Cortex-M reset sequence may return when the DHCSR reset status is clear without observing its assertion. Nordic's documented soft reset erratum [63] is a potential device-specific factor; its exact conditions and silicon revision were not established. Do not automatically retry a target reset or alter firmware, power, or wiring based on this result.

## Explicit system versus hardware reset method

The initial physical observation motivates distinct local choices, not automatic escalation. System reset invokes the locked probe-rs current attached core method; Probe hardware reset request uses the reviewed actual typed J-Link/ST-Link driver's raw target-reset API after dropping RTT/core/debug session while retaining the exact probe Claim. The raw probe is reopened once by exact identity, without target attach, and final deadline/cancellation gates precede the single hardware request. No automatic fallback from one method to another; all prior busy, local-confirmation, lease, no-replay and release guards remain.

The hardware method only establishes an API operation against the selected probe. J-Link ResetTarget sends a probe command, ST-Link sends NRST_PULSE, and locked probe-rs 0.32 CMSIS-DAP discards DAP_ResetTarget status/execute (the [Arm command](https://arm-software.github.io/CMSIS-DAP/latest/group__DAP__ResetTarget.html) may select a device-specific sequence or none), so CMSIS-DAP is excluded; electrical line continuity and target firmware reboot are separate observations. Nordic [erratum 63, Revision 1](https://docs.nordicsemi.com/r/bundle/errata_nrf54l15_rev1/page/err/nrf54l15/rev1/latest/anomaly_l15_63.html) and [Revision 2](https://docs.nordicsemi.com/r/bundle/errata_nrf54l15_rev2/page/err/nrf54l15/rev2/latest/anomaly_l15_63.html) document incomplete soft reset coincident with specific power-domain transitions and recommend a pin reset instead of a CTRL-AP soft reset. This does not prove that anomaly occurred here. The official [DK RESET button route](https://docs.nordicsemi.com/r/bundle/ug_nrf54l15_dk/page/ug/nrf54l15_dk/program_debug/reset_button.html?contentId=GFWFrp8sAjHX5~~kxSGfdQ) uses the debugger and SWD by default. Actual electrical continuity, physical board revision, solder/wiring changes or repeated physical reset are not claimed. Hardware fixtures must demonstrate independent fresh boot evidence before claiming reset, not just SDK acceptance and reconnection.

Physical hardware-reset experiment (one authorized J-Link request on the same identified nRF54L15 DK fixture): before PONG uptime 5,646,778 ms; reset receipt confirmed and old session retired, but the immediately reopened directory lacked selected channels and the open failed. A separate ordinary connection with no reset 32,343–33,842 ms after the test ended reported TICKs from 2 to 32,002 ms and fresh advancing PONG uptime 32,980 and 33,362 ms; required 3 Up / 2 Down and exact fixture data were present. This independently verifies a reboot, not immediate automatic reconnect. Probe release was explicit. Official PCA10156 board schematics (0.9.1 and 1.0.0) show the onboard SWD3 reset route via RESET/R3 to the SoC, with a distinct external P19 route; actual local wiring/revision was not electrically measured. No firmware, power or wiring modifications, no further reset.

The corrected flow waits the saved user-selected initial delay (default 1500 ms, 0–60000 ms) from confirmed request acknowledgement and actual old-resource retirement. The immutable local confirmation binds delay, method, device and epoch. Wait is cancel-aware, off the UI thread, and never repeats a reset. A fresh normal probe-rs attach on the exact pinned address then polls only bounded RTT metadata for at most 5 seconds, at 20 ms intervals, requiring two consistent catalogs containing all originally selected Up/Down channels. A missing marker or incomplete valid catalog is startup progress, not a license to scan elsewhere; malformed descriptors, wrong address, permission or other fatal errors are not silently retried. No ring data is consumed while waiting. Tests model delayed readiness, permanent absence and cancellation without resetting hardware; no final automatic reconnect end-to-end physical retest is claimed.
