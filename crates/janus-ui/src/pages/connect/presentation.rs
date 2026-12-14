//! Fixture time origin mirrors the Settings preview: 2026-12-13 13:25:18.427 UTC.
//! Local means the example's UTC+8, not a lookup of machine settings.
pub(super) fn stamp(elapsed: u64, utc: bool, slash: bool, twelve: bool, millis: bool) -> String {
    let time = elapsed
        .saturating_add(48_318_427)
        .saturating_add(if utc { 0 } else { 28_800_000 });
    // Gregorian conversion by civil day, so long-running sessions cross midnight correctly.
    let z = 20_800 + time / 86_400_000 + 719468;
    let era = z / 146097;
    let d = z % 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let day_index = d - (365 * y + y / 4 - y / 100);
    let mp = (5 * day_index + 2) / 153;
    let day = day_index - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + era * 400 + u64::from(month <= 2);
    let sep = if slash { '/' } else { '-' };
    let h = time / 3_600_000 % 24;
    let hour = if twelve { (h + 11) % 12 + 1 } else { h };
    let period = if !twelve {
        ""
    } else if h < 12 {
        " AM"
    } else {
        " PM"
    };
    let precision = if millis {
        format!(".{:03}", time % 1000)
    } else {
        String::new()
    };
    format!(
        "{year}{sep}{month:02}{sep}{day:02} {hour:02}:{:02}:{:02}{precision}{period} {}",
        time / 60_000 % 60,
        time / 1000 % 60,
        if utc { "UTC" } else { "+08" }
    )
}
/// Convert the monotonic driver capture instant rather than timestamping the UI drain.
pub(crate) fn wire_time(capture: std::time::Instant) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_sub(capture.elapsed())
        .as_millis() as u64
}
pub(crate) fn hardware_clock(ms: u64, utc: bool, twelve: bool, millis: bool) -> String {
    let zone = if utc {
        jiff::tz::TimeZone::UTC
    } else {
        jiff::tz::TimeZone::system()
    };
    let offset = jiff::Timestamp::from_millisecond(ms as i64)
        .map(|ts| zone.to_offset(ts).seconds())
        .unwrap_or(0);
    wall_clock(ms, offset, twelve, millis)
}
fn wall_clock(ms: u64, offset: i32, twelve: bool, millis: bool) -> String {
    let ms = (ms as i64 + i64::from(offset) * 1000).rem_euclid(86_400_000);
    let h = ms / 3_600_000;
    let hour = if twelve { (h + 11) % 12 + 1 } else { h };
    let mut s = format!("{hour:02}:{:02}:{:02}", ms / 60_000 % 60, ms / 1000 % 60);
    if millis {
        s.push_str(&format!(".{:03}", ms % 1000));
    }
    if twelve {
        s.push_str(if h < 12 { " AM" } else { " PM" });
    }
    s
}
#[test]
fn hardware_utc_uses_unix_epoch_and_local_time_wraps_midnight() {
    assert_eq!(hardware_clock(0, true, false, true), "00:00:00.000");
    assert_eq!(wall_clock(79_200_123, 28800, true, true), "06:00:00.123 AM");
    assert_eq!(wall_clock(1_000, -3600, false, false), "23:00:01");
}
pub(super) fn tr(english: bool, v: &str) -> &str {
    if !english {
        return v;
    }
    match v {
        "连接串口" => "Open serial",
        "扫描与连接" => "Scan & connect",
        "新建连接" => "New connection",
        "连接代理" => "Connect broker",
        "搜索名称、端口或地址" => "Search by name, port or address",
        "刷新端口" => "Refresh",
        "重新扫描" => "Rescan",
        "默认参数" => "Default settings",
        "未发现可用串口，请检查数据线和驱动后重新扫描。" => {
            "No ports found. Check the cable and driver, then rescan."
        }
        "扫描失败，请刷新端口并检查访问权限" => {
            "Scan failed. Check access permissions, then rescan."
        }
        "所选设备已消失，请重新枚举" => {
            "The selected device was removed. Rescan for ports."
        }
        "已刷新" => "Refreshed",
        "已取消" => "Cancelled",
        "已回填，尚未连接" => "Profile loaded, not connected",
        "未选择串口 · 离线参数草稿 · 不建立连接" => {
            "No port selected · Offline draft only"
        }
        "波特率" => "Baud rate",
        "主机" => "Host",
        "客户端 · 192.0.2.24:9000" => "Client · 192.0.2.24:9000",
        "客户端 · 192.0.2.10:9000" => "Client · 192.0.2.10:9000",
        "客户端 · 127.0.0.1:9001" => "Client · 127.0.0.1:9001",
        "服务端 · 127.0.0.1:9000" => "Listener · 127.0.0.1:9000",
        "绑定地址" => "Bind address",
        "端口" => "Port",
        "超时 (s)" => "Timeout (s)",
        "心跳 (s)" => "Keep alive (s)",
        "代理" => "Broker",
        "客户端 ID" => "Client ID",
        "超时示例" => "Timeout example",
        "旧证书示例" => "Legacy certificate",
        "AT 模块 · 115200 / 8N1" => "AT module · 115200 / 8N1",
        "连接超时，核对地址和端口" => {
            "Connection timed out. Check the address and port."
        }
        "连接超时，请靠近设备重试" => "Connection timed out. Move closer and retry.",
        "TLS 证书校验失败，未发送凭据" => {
            "TLS certificate verification failed. No credentials sent."
        }
        "对端已关闭连接" => "The peer closed the connection.",
        "放弃参数" => "Discard options",
        "模拟重试" => "Retry (mock)",
        "收起检查" => "Hide check",
        "最近 · 点击回填" => "Recent · Select to load",
        "波特率必须为 1–4000000 的整数" => {
            "Baud rate must be an integer from 1 to 4000000."
        }
        "1.5 停止位仅支持 5 数据位" => "1.5 stop bits require 5 data bits.",
        "请填写主机名或地址，不含路径或凭据" => {
            "Enter a host without paths or credentials."
        }
        "端口范围为 1–65535" => "Enter a port from 1 to 65535.",
        "请填写客户端标识" => "Enter a client ID.",
        "凭据模式要求 TLS；请启用证书校验" => {
            "Authentication requires TLS verification."
        }
        "心跳范围 1–65535 秒" => "Keep alive must be 1–65535 seconds.",
        "超时范围 1–120 秒" => "Timeout must be 1–120 seconds.",
        "未发现匹配目标，请刷新或重置筛选。" => {
            "No matching targets. Refresh or clear the filter."
        }
        "停止扫描" => "Stop scan",
        "扫描设备" => "Scan",
        "关闭搜索" => "Close search",
        "搜索" => "Search",
        "恢复列表" => "Restore",
        "模拟空列表" => "No results",
        "扫描错误" => "Scan error",
        "模拟移除" => "Unplug",
        "取消连接" => "Cancel",
        "模拟开始监听" => "Listen (mock)",
        "模拟打开串口" => "Open (mock)",
        "模拟连接" => "Connect (mock)",
        "重置参数" => "Reset",
        "手动配置" => "Custom",
        "连接参数" => "Options",
        "已选中" => "Selected",
        "正在模拟连接…" => "Connecting…",
        "收发记录" => "Log",
        "暂停显示" => "Pause",
        "继续显示" => "Resume",
        "清屏" => "Clear",
        "最新" => "Latest",
        "记录" => "Record",
        "收起选项" => "Hide",
        "显示选项" => "Display",
        "输入发送内容" => "Enter a message",
        "查找 · TX / RX / 文本 / HEX" => "Find · TX / RX / Text / HEX",
        "显示暂停 · 仍在接收" => "Display paused · RX active",
        "HEX 仅允许 0–9、A–F、a–f 和空白字符" => {
            "Use only HEX digits (0–9, A–F, a–f) and whitespace."
        }
        "HEX 需要完整字节（每字节两位，如 41 42）" => {
            "Enter complete HEX bytes (two digits per byte)."
        }
        "内容为空" => "Enter a message first.",
        "会话或发送目标未就绪" => "Session or target not ready.",
        "发布主题不能为空或包含通配符" => "Enter a publish topic without wildcards.",
        "单次发送最多 4096 字节" => "Send up to 4096 bytes per message.",
        "超出当前 MTU 的单次写入上限，未发送" => {
            "Write exceeds the current MTU limit. Nothing sent."
        }
        "确认超时 · 结果未知，不自动重发" => {
            "Acknowledgement timed out. Result unknown; no automatic retry."
        }
        "已提交 · QoS 0 无确认" => "Submitted · QoS 0 has no acknowledgement",
        "已收到 PUBACK · 非业务应答" => "PUBACK received · Not an application reply",
        "已收到 PUBCOMP · 非业务应答" => "PUBCOMP received · Not an application reply",
        "代理已确认 · 非业务应答" => "Broker acknowledged · Not an application reply",
        "ATT 写响应 · 非业务应答" => "ATT write response · Not an application reply",
        "AT 应答 · OK" => "AT response · OK",
        "已写入 · 业务结果未知" => "Written · Application result unknown",
        "已降级" => "downgraded",
        "已确认" => "confirmed",
        "未授权" => "denied",
        "仅当前设备" => "This device only",
        "未读取" => "Not read",
        "读取" => "Read",
        "单次最多" => "Max per write:",
        "Indicate 确认不代表业务应答。切换实例不发送数据。" => {
            "An indication confirms delivery only. Switching instances sends no data."
        }
        "订阅过滤器" => "Subscription filter",
        "提交修改" => "Save changes",
        "取消修改" => "Cancel",
        "模拟未授权" => "Simulate denial",
        "+ 独占一层，# 仅可独占末层；发布主题不能含 + 或 #。" => {
            "Use + for one level and # as the last level only. No wildcards in publish topics."
        }
        "过滤器" => "Filter",
        "请求" => "Req.",
        "授予" => "Granted",
        "模拟 SUBACK" => "Mock SUBACK",
        "修改" => "Edit",
        "退订" => "Unsubscribe",
        "移除" => "Remove",
        "在途消息" => "In flight",
        "已收到 PUBACK" => "PUBACK received",
        "等待 PUBACK" => "Awaiting PUBACK",
        "模拟发布 status" => "Mock publish status",
        "模拟 PUBACK" => "Mock PUBACK",
        "代理确认不代表应用已处理。QoS 0 不等待 PUBACK。" => {
            "Broker ACK does not confirm app processing. QoS 0 does not wait for PUBACK."
        }
        "请先连接代理" => "Connect to the broker first.",
        "过滤器长度应为 1–128 字节" => {
            "Use a filter of 1–128 bytes without null characters."
        }
        "通配符需独占一层，# 只能在最后一层" => {
            "Wildcards must occupy an entire level. Use # only at the end."
        }
        "目标已存在或已移除" => "This filter already exists or was removed.",
        "模拟订阅上限 4 条，请先移除一条" => {
            "Four mock subscriptions allowed. Remove one first."
        }
        "请求失效" => "Request expired.",
        "SUBACK 拒绝 · 该连接仍可发布" => {
            "SUBACK denied · Publishing is still available."
        }
        "等待 SUBACK" => "pending",
        "返回基础参数" => "Basic settings",
        "高级参数" => "Advanced settings",
        "波特率 · 1–4000000" => "Baud rate · 1–4000000",
        "1.5 停止位仅支持 5 数据位 · 硬件流控接管 RTS" => {
            "1.5 stop bits require 5 data bits · Hardware flow controls RTS"
        }
        "连接超时 · 1–120 秒" => "Connection timeout · 1–120 s",
        "GATT · 按服务与特征实例选择读写，重连后重新发现" => {
            "GATT · Select a service and characteristic. Rediscover after reconnecting."
        }
        "控制串口波特率" => "Control port baud rate",
        "AT 命令 · CRLF · 异步事件独立显示" => {
            "AT commands · CRLF · Separate asynchronous events"
        }
        "端口 · 1–65535" => "Port · 1–65535",
        "发布主题 · 不允许通配符" => "Publish topic · No wildcards",
        "身份与 TLS · 系统凭据引用 · 不记录密码或私钥" => {
            "Identity & TLS · System credentials · No password or private key logging"
        }
        "证书链与主机名校验 · 系统信任库" => {
            "Verify certificate chain and hostname · System trust store"
        }
        "明文模式不可携带身份凭据" => "Plaintext connections cannot use credentials.",
        "超时与分帧 · LF 最大 4096 B · 原始块保留读取边界" => {
            "Timeout & framing · LF limit 4096 B · Raw mode preserves read boundaries"
        }
        "TCP 读取边界不是消息边界，断线不补发。" => {
            "TCP reads are not messages. No automatic resend after disconnect."
        }
        "流控与分帧 · LF 最大 4096 B · 切换分帧清除半帧" => {
            "Flow & framing · LF limit 4096 B · Changing framing discards partial frames"
        }
        "配置草稿 · 未建立连接" => "Draft settings · Not connected",
        "当前：" => "Current: ",
        "超时" => "Timeout",
        "心跳" => "Keep alive",
        "保活 开" => "Keepalive on",
        "保活 关" => "Keepalive off",
        "TLS 开" => "TLS on",
        "TLS 关" => "TLS off",
        "写入与通知" => "Writes & notifications",
        "单次上限" => "Write limit",
        "PHY 由系统管理" => "System-managed PHY",
        "放弃未应用的参数修改？" => "Discard unapplied changes?",
        "数值超出允许范围，请检查参数" => "Value out of range. Check the settings.",
        "会话已变化，请重新打开参数" => "Session changed. Reopen settings.",
        "参数" => "Settings",
        "重连" => "Reconnect",
        "断开" => "Disconnect",
        "显示 HEX" => "View: HEX",
        "显示文本" => "View: Text",
        "显示时间" => "Show time",
        "仅接收" => "RX only",
        "行尾：无" => "EOL: None",
        "行尾：LF" => "EOL: LF",
        "行尾：CR" => "EOL: CR",
        "行尾：CRLF" => "EOL: CRLF",
        "换行：开" => "Wrap on",
        "换行：关" => "Wrap off",
        "跟随：开" => "Follow on",
        "跟随：关" => "Follow off",
        "模拟掉线" => "Lose link",
        "模拟发送超时" => "Simulate timeout",
        "取消模拟超时" => "Reset timeout",
        "接入 / 切换对端" => "Change peer",
        "模拟对端断开" => "Simulate peer disconnect",
        "停止监听" => "Stop listening",
        "重新监听" => "Restart listening",
        "本地监听" => "Local listener",
        "对端已关闭 · 监听仍在运行" => "Peer disconnected · Still listening",
        "发现 GATT 服务" => "Discover GATT",
        "切换写入特征" => "Write target",
        "读 2A19" => "Read 2A19",
        "订阅通知" => "Subscribe",
        "取消订阅" => "Unsubscribe",
        "订阅" => "Subscribe",
        "拒绝示例" => "Deny example",
        "保留：开" => "Retain on",
        "保留：关" => "Retain off",
        "等待模拟数据" => "Waiting for simulated data",
        "文本" => "Text",
        "收起" => "Collapse",
        "多行" => "Expand",
        "上条" => "Older",
        "下条" => "Newer",
        "模拟发送" => "Send (mock)",
        "模拟发布" => "Publish (mock)",
        "确认放弃" => "Discard",
        "取消" => "Cancel",
        "应用模拟参数" => "Apply (mock)",
        "取消关闭" => "Cancel close",
        "返回会话" => "Back",
        "重试同步" => "Retry sync",
        "停止记录" => "Stop recording",
        "开始记录" => "Start recording",
        "BIN 故障" => "BIN failure",
        "TXT 过载" => "TXT overload",
        "离线演示 · 未访问设备或网络" => "Offline demo · No device or network access",
        "已断开" => "Disconnected",
        "打开失败" => "Open failed",
        "检查端口" => "Check port",
        "检查证书" => "Check certificate",
        "连接失败" => "Connection failed",
        "TLS · 校验失败" => "TLS · Verification failed",
        "TLS 主机名校验失败：证书与 broker.example.org 不匹配，未发送凭据。" => {
            "TLS hostname mismatch: broker.example.org. No credentials sent."
        }
        "检查证书 · 只读模拟" => "Check certificate · Read-only mock",
        "请核对代理地址和证书中的主机名。未建立连接，未发送凭据。" => {
            "Check the broker address and the certificate hostname. Not connected. No credentials sent."
        }
        "返回收发" => "Back to terminal",
        "COM5 打开失败：访问被拒绝。请检查权限和占用情况。" => {
            "COM5 open failed: access denied. Check permissions and port use."
        }
        "权限不足，检查设备访问权限" => "Access denied. Check device permissions.",
        "已连接" => "Connected",
        "监听中" => "Listening",
        "未记录" => "Not recording",
        "记录中" => "Recording",
        "等待重连" => "Waiting to reconnect",
        "排空中" => "Flushing",
        "已停止" => "Stopped",
        "记录异常" => "Recording error",
        "写入失败" => "Write failed",
        "队列过载" | "队列满" => "Queue full",
        " · 同步失败，请重试" => " · Sync failed, please retry",
        "磁盘满" => "Disk full",
        "同步失败" => "Sync failure",
        "原始（二进制） .bin + .idx" => "Raw binary .bin + .idx",
        "字符串（UTF-8） .txt" => "UTF-8 text .txt",
        "TX · 模拟写入" => "TX · mock",
        "目标目录 · 运行时锁定" => "Folder · locked during recording",
        "仅模拟，不写磁盘。原始数据和文本可能包含敏感内容。" => {
            "Simulation only, no disk writes. Payloads may contain private data."
        }
        "已断开 · 保留日志与发送草稿，重连不自动补发。" => {
            "Disconnected. Draft preserved; no automatic resend."
        }
        _ => v,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parameter_validation_follows_locale() {
        use super::super::profiles::Profile;
        for (kind, target, edit) in [
            ("uart", 0, "baud"),
            ("ble", 3, "baud"),
            ("uart", 0, "stop"),
            ("ble", 0, "seconds"),
            ("tcp", 0, "host"),
            ("tcp", 0, "port"),
            ("mqtt", 0, "client"),
            ("mqtt", 0, "auth"),
            ("mqtt", 0, "seconds"),
        ] {
            let mut profile = Profile::sample(kind, target);
            match edit {
                "baud" => profile.baud.clear(),
                "stop" => {
                    profile.bits = 8;
                    profile.stop = 2;
                }
                "host" => profile.host.clear(),
                "port" => profile.port.clear(),
                "client" => profile.client.clear(),
                "auth" => {
                    profile.auth = true;
                    profile.tls = false;
                }
                "seconds" => profile.seconds.clear(),
                _ => unreachable!(),
            }
            let message = profile.verify(kind, target).unwrap_err();
            assert_eq!(tr(false, message), message);
            assert!(
                !tr(true, message)
                    .chars()
                    .any(|c| ('一'..='鿿').contains(&c)),
                "{kind} {edit}: {message}"
            );
        }
    }
    #[test]
    fn deep_device_panel_labels_follow_locale() {
        for label in [
            "仅当前设备",
            "未读取",
            "读取",
            "单次最多",
            "订阅过滤器",
            "请求",
            "授予",
            "修改",
            "退订",
            "移除",
            "等待 SUBACK",
            "已确认",
            "已降级",
            "未授权",
            "模拟 SUBACK",
            "已收到 PUBACK",
            "等待 PUBACK",
            "通配符需独占一层，# 只能在最后一层",
            "SUBACK 拒绝 · 该连接仍可发布",
        ] {
            assert_eq!(tr(false, label), label);
            assert!(
                !tr(true, label).chars().any(|c| ('一'..='鿿').contains(&c)),
                "{label}"
            );
        }
    }
    #[test]
    fn settings_clock_uses_one_instant() {
        assert_eq!(
            stamp(0, true, false, false, true),
            "2026-12-13 13:25:18.427 UTC"
        );
        assert_eq!(
            stamp(0, false, true, true, false),
            "2026/12/13 09:25:18 PM +08"
        );
        assert!(stamp(10_000_000, false, false, false, true).starts_with("2026-12-14"));
    }
}
