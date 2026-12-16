//! Translate only application-owned strings. Never rewrite decoded payloads or session names.
pub(super) fn label(en: bool, key: &'static str) -> &'static str {
    if !en {
        return key;
    }
    match key {
        "自动化" => "Automation",
        "SMP / MCUmgr 升级" => "SMP / MCUmgr upgrade",
        "Goodix 升级" => "Goodix upgrade",
        "SMP 固件包" => "SMP package",
        "Goodix 双区固件" => "Goodix dual-bank firmware",
        "HEX 转换" => "HEX converter",
        "UTF-8 文本与十六进制互转" => "Convert between UTF-8 text and hex bytes",
        "CRC 校验" => "CRC checksum",
        "CRC-16/MODBUS · 低字节先发" => "CRC-16/MODBUS · Low byte first",
        "波特率计算" => "Baud rate",
        "时钟、有效分频与目标偏差" => "Clock frequency, divisor and rate error",
        "计时器" => "Stopwatch",
        "单调时钟 · 暂停不计时" => "Monotonic clock · Excludes paused time",
        "文本编解码" => "Text encoding",
        "UTF-8 ↔ Base64 · HEX 与二进制预览" => "UTF-8 ↔ Base64 · HEX and binary preview",
        "记录与回放" => "Recording and replay",
        "会话记录入口 · 只读虚拟源" => "Session recording and read-only replay",
        "任务队列" => "Job queue",
        "模拟进度、日志与安全取消" => "Simulated progress, logs and cancellation",
        "固件升级" => "Firmware update",
        "模拟预检 · 未接入" => "Preflight simulation · No device access",
        "产测" => "Factory test",
        "GH3220 离线产测" => "GH3220 Offline Factory Test",
        "分项结果示例 · 未接入" => "Sample test results · No device access",
        "回环测试" => "Loopback",
        "RTT 与丢包示例 · 未接入" => "Sample RTT and loss · No device access",
        "批量命令" => "Batch commands",
        "有限循环预览 · 未接入" => "Bounded loop preview · No device access",
        "文本 → HEX" => "Text → HEX",
        "HEX → 文本" => "HEX → Text",
        "文本 → Base64" => "Text → Base64",
        "Base64 → 文本" => "Base64 → Text",
        "前往会话记录" => "Open session recorder",
        "独立模拟 · 仅在此窗口推演，不发送命令或生成文件。" => {
            "Simulation only. No commands are sent and no files are created."
        }
        "文件有效" => "Valid file",
        "型号匹配" => "Model matches",
        "协议支持" => "Protocol supported",
        "供电正常" => "Stable power",
        "MTU 达标" => "MTU supported",
        "可恢复" => "Recovery available",

        "创建模拟任务" => "Create mock job",
        "查看模拟队列" => "View mock queue",
        "下一步" => "Next step",
        "模拟故障" => "Simulate failure",
        "模拟断线" => "Disconnect",
        "工具箱" => "Toolbox",
        "本地工具离线计算。所有任务均为示例，不访问设备或记录文件。" => {
            "All calculations run locally. Sample jobs do not access devices or recorded files."
        }
        "‹ 工具目录" => "‹ All tools",
        "本地工具输入" => "Tool input",
        "结果" => "Result",
        "无法转换" => "Conversion failed",
        "CRC-16/MODBUS · 初值 FFFF · 反射多项式 A001 · 异或输出 0000" => {
            "CRC-16/MODBUS · Initial FFFF · Reflected polynomial A001 · XOR out 0000"
        }
        "暂停" => "Pause",
        "开始" => "Start",
        "继续" => "Resume",
        "归零" => "Reset",
        "模拟队列 · 写任务独占目标。仅安全点可取消，中断后不自动重发。" => {
            "Mock queue · Writes lock the target. Cancel only at safe points. Interrupted writes are not retried."
        }
        "模拟取消" => "Cancel mock job",
        "只打开目标记录面板或选择目标，不自动启动录制。" => {
            "Choose a session to open its recorder. Recording will not start automatically."
        }
        "离线回放 · 固定测试段" => "Offline replay · Sample segment",
        "虚拟源只读，不发送历史 TX；数值样本仍须经协议解码。真实文件校验未接入。" => {
            "Read-only source. TX is never sent. Samples require a decoder. Real file validation is unavailable."
        }
        "原始 · 校验通过" => "Raw · Verified",
        "文本" => "Text",
        "仅索引" => "Index only",
        "仅有 .idx 索引，缺少配套的 .bin 原始数据，无法回放。" => {
            "Only the .idx index is available. Replay requires the matching .bin data."
        }
        "缺索引" => "No index",
        "尾部损坏" => "Bad tail",
        "未知版本" => "Unknown version",
        "第 3 条索引越界，仅保留前 2 条可信记录。原段未改动。" => {
            "Index entry 3 is out of bounds. Only the first two records are trusted. The source is unchanged."
        }
        "帧" => "Frame",
        "重新查看" => "Replay again",
        "只读回放" => "Start read-only replay",
        "下一帧" => "Next frame",
        "目标" => "Target",
        "模拟板 01" => "Demo board 01",
        "样本固件" => "Sample firmware",
        "demo.bin · 测试板 A" => "demo.bin · Test board A",
        "模拟协议 / MTU" => "Protocol / MTU",
        "示例通道 · 247" => "Demo channel · 247",
        "模拟供电 / 恢复" => "Power / recovery",
        "USB · 支持回退" => "USB · Rollback supported",
        "预检" => "Preflight",
        "通过 · 仅允许模拟" => "Passed · Simulation only",
        "请逐项确认下方条件" => "Confirm each check below",
        "计划" => "Plan",
        "bench.ini · 目录未选择" => "bench.ini · No folder selected",
        "复测 / CSV" => "Retest / CSV",
        "未测 · 未导出" => "Not tested · Not exported",
        "回环端 02" => "Loopback 02",
        "序号 / 包长" => "Sequence / packet size",
        "吞吐 / 超时" => "Throughput / timeouts",
        "6.4 kB/s · 0 次" => "6.4 kB/s · 0 timeouts",
        "丢包" => "Packet loss",
        "8 ms · 单程 4 ms 为估算" => "8 ms · Estimated one-way: 4 ms",
        "消息端 03" => "Message endpoint 03",
        "脚本" => "Script",
        "test.yaml · 3 轮上限" => "test.yaml · Up to 3 rounds",
        "参数" => "Parameters",
        "步骤 1" => "Step 1",
        "查询状态" => "Query status",
        "步骤 2" => "Step 2",
        "断言响应 · 失败即停止" => "Check response · Stop on failure",
        "文本仅供阅读：RX 中 · TX A，不含可验证的字节边界。" => {
            "Text only: RX 中 · TX A. Byte boundaries cannot be verified."
        }
        "回放样本" => "Replay sample",
        "选择样本" => "Select sample",
        "缺少索引，请选择带有配套 .idx 文件的样本。" => {
            "Missing index. Choose a sample with a matching .idx file."
        }
        "版本不兼容，请选择版本 1 的样本。" => {
            "Unsupported version. Choose a version 1 sample."
        }
        "未找到可验证的帧，请选择其他样本。" => {
            "No verified frames. Choose another sample."
        }
        "排队" => "Queued",
        "运行中" => "Running",
        "已完成" => "Completed",
        "失败" => "Failed",
        "中断" => "Interrupted",
        "已取消" => "Cancelled",
        "模拟队列已满，未创建任务。" => "Mock queue is full. No job created.",
        "目标已被占用，请先完成或取消原任务。" => {
            "Target is busy. Complete or cancel its current job first."
        }
        "任务不存在。" => "Job not found.",
        "60% · 写入分片，独占目标，尚未到取消点" => {
            "60% · Writing a chunk. Target locked until a safe point."
        }
        "0% · 等待固件升级释放目标" => {
            "0% · Waiting for the firmware job to release the target"
        }
        "回环" => "Loopback",
        "100% · 收到 100/100，RTT 8 ms" => "100% · Received 100/100, RTT 8 ms",
        "50% · 第 2 项超限，后续未测" => {
            "50% · Second check out of range. Remaining checks not run."
        }
        "25% · 离线，不重发" => "25% · Offline. No retry.",
        "20% · 已停止，保留结果" => "20% · Stopped. Results retained.",
        "尚未到安全点或任务已结束。" => {
            "Job finished or no safe cancellation point yet."
        }
        "已在安全点取消，不重发。" => "Cancelled at a safe point. No retry.",
        "Base64 格式或填充错误。" => "Invalid Base64 data or padding.",
        "请输入完整的 HEX 字节对。" => "Enter complete pairs of hex digits.",
        "无效 HEX 字符。" => "Invalid hex character.",
        "请输入 1–4096 字节。" => "Enter 1–4096 bytes.",
        "结果不是有效 UTF-8。" => "The result is not valid UTF-8.",
        "ASCII 模式只接受 ASCII 字符。" => "ASCII mode only accepts ASCII characters.",

        "请完成全部升级预检。" => "Complete all firmware checks first.",
        "不支持的模拟任务。" => "Unsupported simulation.",
        "第 1 轮 / 1" => "Round 1 / 1",
        "第 1 轮 / 2" => "Round 1 / 2",
        "第 1 轮 / 3" => "Round 1 / 3",
        "预检通过 · 等待下一步" => "Preflight passed · Ready for the next step",
        "任务已结束。" => "Job already finished.",
        "60% · 模拟写入中，等待分片边界" => {
            "60% · Simulating a write. Waiting for a chunk boundary."
        }
        "90% · 分片完成，等待模拟校验" => {
            "90% · Chunks complete. Awaiting verification."
        }
        "第 2 轮 / 2" => "Round 2 / 2",
        "第 2 轮 / 3" => "Round 2 / 3",
        "第 3 轮 / 3" => "Round 3 / 3",
        "100% · 模拟校验通过，未写入设备" => {
            "100% · Verification passed. No device writes."
        }
        "100% · 噪声 7 / 偏差 4，均通过" => "100% · Noise 7 and deviation 4 passed",
        "100% · 100/100，RTT 8 ms，零超时" => "100% · 100/100, RTT 8 ms, no timeouts",
        "100% · 有限轮次完成，断言通过" => "100% · All rounds and checks passed",
        "链路中断 · 保留已完成结果，不自动重发" => {
            "Disconnected. Results retained. No automatic retry."
        }
        "噪声 7 通过；偏差 8 超限；复测未测" => {
            "Noise 7 passed. Deviation 8 failed. Retest not run."
        }
        "步骤 2 断言失败，停止后续轮次" => "Step 2 failed. Remaining rounds stopped.",
        "第 7 包超时 · 99/100，丢包 1%" => "Packet 7 timed out · 99/100, 1% loss",
        "模拟校验失败 · 停止流程，需手动恢复" => {
            "Verification failed. Stopped for manual recovery."
        }
        _ => key,
    }
}
#[cfg(test)]
mod tests {
    use super::super::{
        CATALOG,
        jobs::{JobApi, MockJobs},
    };
    use super::label;
    #[test]
    fn english_tool_catalog_and_queue_keep_chinese_source_values() {
        for (tool, name, description) in CATALOG {
            assert!(!name.is_empty() && !label(true, name).is_empty());
            assert_ne!(label(true, name), name);
            if matches!(
                tool,
                super::super::Tool::Automation | super::super::Tool::Factory
            ) {
                assert!(description.is_empty());
            } else {
                assert_ne!(label(true, description), description);
            }
            assert_eq!(label(false, name), name);
        }
        for job in MockJobs::default().jobs() {
            for value in [job.name, job.log, job.status()] {
                assert_ne!(label(true, value), value);
            }
        }
        assert_eq!(label(true, "未知版本"), "Unknown version");
        assert_eq!(
            label(true, "请输入完整的 HEX 字节对。"),
            "Enter complete pairs of hex digits."
        );
    }
}
