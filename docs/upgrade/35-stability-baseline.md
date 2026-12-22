# v0.4.3 稳定性基线 / Stability baseline

## 范围与复现

Windows x64，本地 Release all-features 构建；以实际 AppService 和与 UI 相同的全事件订阅（`EventFilter::all()`）进行四路独立 TCP 127.0.0.1 回环测试。每路 512 × 4096 字节，总量 8 MiB，每路校验全部字节与原始 transport event 序号；无串口、BLE、RTT、真实设备或公网连接。发送端同时突发，服务消费者持续读取。每轮以 transport packet 时间到消费事件的时间差统计本地 dispatch 延迟。

```powershell
cargo test --release --locked -p janus-services --all-features --test stability_perf -- --ignored --nocapture
```

独立运行已编译 test executable 三次，在该进程内测吞吐/延迟，Windows 进程 API 定期采样 PeakWorkingSet64 和 TotalProcessorTime，进程墙钟包含启动/退出。数值不是生产 UI 帧率，也不是端到端通信/设备反应或长期内存稳态。

## 实测（2026-12-23，v0.4.3 本地候选）

| Run | 完整数据 MiB | 事件 | 吞吐 MiB/s | dispatch p50 ms | p95 ms | p99 ms | 峰值工作集 MiB | CPU s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 8 | 135220 | 93.30 | 21.484 | 22.311 | 26.310 | 14.22 | 0.094 |
| 2 | 8 | 135222 | 92.85 | 21.497 | 22.487 | 26.450 | 14.14 | 0.141 |
| 3 | 8 | 135212 | 95.93 | 20.856 | 21.486 | 25.468 | 14.28 | 0.141 |

三次均通过，未见该 fixture 中有原始字节缺失或 transport 序号中断。测试适用于未来对比同机器、同工作负载的服务端改动，绝对数值不作为跨平台性能承诺。样本很短，不代表长期收发，不应由此推断无限队列在任意高吞吐下安全。

**待后续验证**：多硬件混合、长时间采集/写盘、UI 拖拽及多窗口帧时间、CPU/RAM 稳态与真实端到端丢包计数，macOS/Linux 实机等。保留本基准为可主动运行的测试，不把机器相关时序阈值作为默认 CI 的不稳定门禁。

## English summary

Three local Release runs of the actual AppService consumed four TCP loopback streams and 8 MiB total each, verifying every original byte and per-session transport event sequence. Throughput was 92.85–95.93 MiB/s, event delivery p95 21.49–22.49 ms, sampled process peak working set 14.14–14.28 MiB. These are short service/dispatch measurements on one Windows machine, not GPUI frame time or hardware throughput. Repeat with the same fixture and machine for meaningful comparisons; multi-device/end-to-end hardware and long-duration memory tests remain separate validation work.
