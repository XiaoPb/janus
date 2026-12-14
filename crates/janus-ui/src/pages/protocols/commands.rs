//! Only service-issued query tickets can leave this workspace.
use super::*;
use gpui_kit::ClipboardItem;
use janus_services::{TypedPhase, TypedPreview, TypedStatus, profile::Profile};
#[derive(Default)]
pub(super) struct Queries {
    command: Option<String>,
    kind: Option<u8>,
    ticket: Option<TypedPreview>,
    error: Option<String>,
    previous: std::collections::VecDeque<(TypedStatus, String)>,
    sent: Option<(u64, String)>,
    expanded: Option<u64>,
}
impl Queries {
    fn reset(&mut self) {
        self.ticket = None;
        self.error = None;
    }
    fn remember(&mut self, s: TypedStatus) {
        if self
            .previous
            .front()
            .is_none_or(|(p, _)| p.request_id != s.request_id)
        {
            let bytes = self.tx(&s);
            self.previous.push_front((s, bytes));
            self.previous.truncate(15);
        }
    }
    fn tx(&self, s: &TypedStatus) -> String {
        self.sent
            .as_ref()
            .filter(|(id, _)| *id == s.request_id)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}
fn parameter(id: &str, v: u8, lang: Language) -> String {
    let w = |z, e| wf(lang, z, e);
    let label = match (id, v) {
        ("gh3220.version", 1) => w("固件", "Firmware"),
        ("gh3220.version", 10) => "Demo",
        ("gh3220.version", 11) => w("虚拟寄存器", "Virtual register"),
        ("gh3220.version", 12) => "Bootloader",
        ("gh3220.version", 14) => w("协议", "Protocol"),
        ("gh3220.version", 15) => w("支持功能", "Features"),
        ("gh3220.version", 16) => w("驱动", "Driver"),
        ("gh3220.version", 17) => w("芯片", "Chip"),
        ("gh3220.version", 18) => w("算法", "Algorithm"),
        ("gh3220.debug_status", 0) => "INT",
        ("gh3220.debug_status", 1) => "RST",
        ("gh3220.debug_status", 2) => "SPCS",
        ("gh3220.debug_status", 3) => "SPDO",
        ("gh3220.debug_status", 4) => w("连接", "Link"),
        ("gh3220.debug_status", 16) => w("状态", "Status"),
        _ => return format!("0x{v:02X}"),
    };
    format!("0x{v:02X} · {label}")
}
fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|v| format!("{v:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
fn phase(p: &TypedPhase, l: Language) -> &'static str {
    match p {
        TypedPhase::Queued => wf(l, "排队中", "Queued"),
        TypedPhase::Transmitted => wf(l, "已发送 · 等待应答", "Sent · awaiting reply"),
        TypedPhase::Matched => wf(l, "应答匹配", "Matched"),
        TypedPhase::Failed => wf(l, "失败", "Failed"),
        TypedPhase::TimedOut => wf(l, "超时", "Timed out"),
        TypedPhase::Cancelled => wf(l, "已取消", "Cancelled"),
    }
}
pub(super) fn history(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let mut out = stack().gap_2();
    let q = &tab.queries;
    let id = tab.id;
    let current = app.service.typed_status(tab.lease.binding).map(|s| {
        let bytes = q.tx(&s);
        (s, bytes)
    });
    let last = current.as_ref().map(|(s, _)| s.request_id);
    for (s, tx) in current.iter().chain(
        q.previous
            .iter()
            .filter(|(s, _)| Some(s.request_id) != last),
    ) {
        let rid = s.request_id;
        let expanded = q.expanded == Some(rid);
        let mut line = row()
            .flex_wrap()
            .child(hint(
                format!(
                    "#{rid} · {} · {} · {} ms",
                    s.id,
                    phase(&s.phase, app.language),
                    s.elapsed_ms
                ),
                t,
            ))
            .child(
                Button::new(format!("typed-show-{id}-{rid}"))
                    .label(if expanded {
                        w("收起", "Collapse")
                    } else {
                        "TX / RX"
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                            tab.queries.expanded = (!expanded).then_some(rid);
                            cx.notify();
                        }
                    })),
            );
        if expanded {
            let bytes = format!(
                "TX: {} · RX (value): {}",
                if tx.is_empty() { "—" } else { tx },
                s.value.as_deref().map(hex).unwrap_or_else(|| "—".into())
            );
            line = line.child(
                Button::new(format!("typed-copy-{id}-{rid}"))
                    .label(w("复制", "Copy"))
                    .on_click(cx.listener({
                        let bytes = bytes.clone();
                        move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(bytes.clone()))
                        }
                    })),
            );
            out = out.child(line);
            for part in bytes.split_whitespace().collect::<Vec<_>>().chunks(16) {
                out = out.child(plain(part.join(" ")));
            }
        } else {
            out = out.child(line);
        }
    }
    out
}
pub(super) fn render(
    app: &JanusApp,
    tab: &Tab,
    p: &Profile,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = tab.lease.binding;
    let q = &tab.queries;
    let id = tab.id;
    let mut card = panel(t)
        .gap_2()
        .child(heading(w("设备命令", "Device commands")));
    let mut options = p
        .commands
        .iter()
        .map(|c| {
            (
                c.id.clone(),
                format!(
                    "{} · {}{}",
                    c.group,
                    c.label,
                    if c.disabled_reason.is_some() {
                        w("（不可发送）", " (disabled)")
                    } else {
                        ""
                    }
                ),
            )
        })
        .collect::<Vec<_>>();
    options.sort_by(|a, b| a.1.cmp(&b.1));
    let mut line = row().flex_wrap().child(div().w(px(300.)).child(select(
        format!("typed-command-{id}"),
        w("命令", "Command"),
        w("选择命令", "Select command"),
        q.command.clone(),
        options,
        move |app, v, _, cx| {
            if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                let q = &mut tab.queries;
                q.reset();
                q.kind = None;
                q.command = Some(v);
                cx.notify();
            }
        },
        cx,
    )));
    let Some(c) = p
        .commands
        .iter()
        .find(|c| Some(&c.id) == q.command.as_ref())
    else {
        return card.child(line).child(history(app, tab, t, cx));
    };
    if !c.options.is_empty() {
        let options = c
            .options
            .iter()
            .map(|v| (*v, parameter(&c.id, *v, app.language)))
            .collect();
        line = line.child(div().w(px(155.)).child(select(
            format!("typed-param-{id}-{}", c.id),
            w("参数", "Parameter"),
            w("选择参数", "Choose parameter"),
            q.kind,
            options,
            move |app, v, _, cx| {
                if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                    let q = &mut tab.queries;
                    q.reset();
                    q.kind = Some(v);
                    cx.notify();
                }
            },
            cx,
        )));
    }
    let busy = app
        .service
        .typed_status(b)
        .is_some_and(|s| matches!(s.phase, TypedPhase::Queued | TypedPhase::Transmitted));
    let locked = busy
        || c.disabled_reason.is_some()
        || (!c.options.is_empty() && q.kind.is_none())
        || app.service.capabilities(b.device_id).is_none();
    let expired = q.ticket.as_ref().is_some_and(TypedPreview::is_expired);
    let preview_only = b.protocol.id != "gh-uprotocol";
    line = line
        .child(
            Button::new(format!("typed-preview-{id}"))
                .label(w("预览编码", "Preview bytes"))
                .disabled(locked)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !app.binding_open(b) {
                        return;
                    }
                    if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                        let q = &mut tab.queries;
                        q.reset();
                        if let Some(cmd) = &q.command {
                            match app.service.prepare_typed(b, cmd, q.kind) {
                                Ok(ticket) => q.ticket = Some(ticket),
                                Err(err) => q.error = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    }
                })),
        )
        .child(
            Button::new(format!("typed-submit-{id}"))
                .primary()
                .label(w("确认发送", "Confirm send"))
                .disabled(preview_only || locked || expired || q.ticket.is_none())
                .on_click(cx.listener(move |app, _, _, cx| {
                    if preview_only || locked || expired || !app.binding_open(b) {
                        return;
                    }
                    let desk = &mut app.protocol_panel.live.desk;
                    if desk.active != Some(id) {
                        return;
                    }
                    if let Some(tab) = desk.lookup(id) {
                        let q = &mut tab.queries;
                        if q.ticket.as_ref().is_some_and(TypedPreview::is_expired) {
                            cx.notify();
                            return;
                        }
                        if let Some(ticket) = q
                            .ticket
                            .take()
                            .filter(|p| p.binding() == b && Some(p.id()) == q.command.as_deref())
                        {
                            let bytes = hex(ticket.bytes());
                            if let Some(s) = app.service.typed_status(b) {
                                q.remember(s);
                            }
                            match app.service.submit_typed(ticket) {
                                Ok(rid) => q.sent = Some((rid, bytes)),
                                Err(err) => q.error = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    }
                })),
        );
    card = card.child(line);
    if let Some(reason) = &c.disabled_reason {
        card = card.child(hint(reason.clone(), t));
    } else if preview_only {
        card = card.child(hint(
            w(
                "GH3036 仅供预览，固件应答格式未核定。",
                "GH3036 preview only: firmware response format not verified.",
            ),
            t,
        ));
    }
    if let Some(ticket) = &q.ticket {
        card = card.child(plain(format!(
            "TX · {} {} ms · {}",
            w("应答超时", "Response timeout"),
            ticket.timeout_ms(),
            hex(ticket.bytes())
        )));
    }
    if expired {
        card = card.child(hint(
            w(
                "发送预览已过期，请重新预览。",
                "Send preview expired. Preview again.",
            ),
            t,
        ));
    }
    if let Some(error) = &q.error {
        card = card.child(plain(error.clone()));
    }
    card.child(history(app, tab, t, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_history_is_bounded_and_does_not_mix_tx() {
        let mut q = Queries::default();
        for request_id in 1..=20 {
            q.sent = Some((request_id, format!("tx{request_id}")));
            q.remember(TypedStatus {
                id: "gh3220.version".into(),
                phase: TypedPhase::Matched,
                request_id,
                elapsed_ms: 20,
                value: Some(vec![0x11]),
            });
        }
        assert_eq!(q.previous.len(), 15);
        assert_eq!(q.previous.front().unwrap().1, "tx20");
        assert_eq!(q.previous.back().unwrap().1, "tx6");
        q.sent = None;
        assert!(q.tx(&q.previous[0].0).is_empty());
    }
    #[test]
    fn options_do_not_assume_protocol_compatibility() {
        assert_eq!(
            parameter("gh3220.version", 1, Language::English),
            "0x01 · Firmware"
        );
        assert_eq!(parameter("gh3036.version", 1, Language::English), "0x01");
        assert_eq!(
            parameter("gh3220.debug_status", 1, Language::English),
            "0x01 · RST"
        );
    }
}
