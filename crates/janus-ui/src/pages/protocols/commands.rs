//! Only service-issued query tickets can leave this workspace.
use super::*;
use gpui_kit::ClipboardItem;
use janus_services::{TypedPhase, TypedPreview, TypedStatus, profile::Profile};
#[derive(Default)]
pub(super) struct Queries {
    factory: factory_job::Draft,
    csv_preference_failed: bool,
    stats_baseline: Option<(Lease, (u64, u64))>,
    page: usize,
    grid_width: std::rc::Rc<std::cell::Cell<f32>>,
    clocks: std::collections::BTreeMap<
        String,
        Entity<gpui_kit::component::date_picker::DatePickerState>,
    >,
    functions: std::collections::BTreeMap<String, Vec<u8>>,
    choices: std::collections::BTreeMap<String, u32>,
    inputs: std::collections::BTreeMap<String, Entity<InputState>>,
    focus: Option<&'static str>,
    output: std::collections::BTreeMap<String, (u64, Option<u8>)>,
    ticket: Option<TypedPreview>,
    previous: std::collections::VecDeque<(TypedStatus, String)>,
    sent: Option<(u64, String)>,
    expanded: Option<u64>,
}
impl Queries {
    pub(super) fn guard_factory_close(&mut self, service: &janus_services::AppService) -> bool {
        let guarded = self.factory.guard_close(service);
        if guarded
            && let Ok(schema) = janus_services::command_schema::builtin("gh-uprotocol")
            && let Some(index) = schema.pages.iter().position(|page| page.id == "factory")
        {
            self.reset();
            self.page = index;
        }
        guarded
    }
    pub(super) fn page_title(&self, protocol: &str, en: bool) -> Option<&'static str> {
        let page = janus_services::command_schema::builtin(protocol)
            .ok()?
            .pages
            .get(self.page)?;
        Some(if en { &page.title_en } else { &page.title })
    }
    pub(super) fn reset(&mut self) {
        self.focus = None;
        self.ticket = None;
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
        TypedPhase::Rejected => wf(l, "设备拒绝", "Device rejected"),
        TypedPhase::SentWithoutReply => {
            wf(l, "已发送 · 未确认执行", "Sent · execution unconfirmed")
        }
        TypedPhase::Matched => wf(l, "应答匹配", "Matched"),
        TypedPhase::Failed => wf(l, "失败", "Failed"),
        TypedPhase::TimedOut => wf(l, "超时", "Timed out"),
        TypedPhase::Cancelled => wf(l, "已取消", "Cancelled"),
    }
}
pub(super) fn history(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let mut out = stack().gap(px(space::SM));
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
                    "{} · {}",
                    janus_services::command_schema::builtin(tab.lease.binding.protocol.id)
                        .ok()
                        .and_then(|schema| schema
                            .pages
                            .iter()
                            .flat_map(|page| &page.rows)
                            .find(|r| r.capability.as_deref() == Some(s.id.as_str())))
                        .map(|r| if app.language == Language::English {
                            r.label_en.as_str()
                        } else {
                            r.label.as_str()
                        })
                        .unwrap_or(tab.lease.binding.protocol.name),
                    phase(&s.phase, app.language)
                ),
                t,
            ))
            .child(
                regular_button(Button::new(format!("typed-show-{id}-{rid}")))
                    .label(if expanded {
                        w("收起", "Collapse")
                    } else {
                        "TX / RX"
                    })
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, _, cx| {
                            if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                                tab.queries.expanded = (!expanded).then_some(rid);
                                cx.notify();
                            }
                        },
                    )),
            );
        if expanded {
            let bytes = format!(
                "TX: {} · RX (value): {}",
                if tx.is_empty() { "—" } else { tx },
                s.value.as_deref().map(hex).unwrap_or_else(|| "—".into())
            );
            line = line.child(
                regular_button(Button::new(format!("typed-copy-{id}-{rid}")))
                    .label(w("复制", "Copy"))
                    .on_click(crate::JanusApp::window_listener(cx, {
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
#[path = "factory_job.rs"]
pub(super) mod factory_job;
#[path = "schema_form.rs"]
mod schema_form;
pub(super) use schema_form::{initialize, render};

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
}
