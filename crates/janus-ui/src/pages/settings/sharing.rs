//! In-process rehearsal only. The grant has no serialization, transport or file capability.
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub(super) mod desktop;
use super::visual::word;
use super::*;
use std::time::{Duration, Instant};
#[derive(Default)]
pub(super) struct Preview {
    pub open: bool,
    ttl: usize,
    expires: Option<Instant>,
    shown: bool,
}
const MINUTES: [u64; 3] = [15, 30, 60];
impl Preview {
    fn active(&self, now: Instant) -> bool {
        self.expires.is_some_and(|deadline| now < deadline)
    }
    fn grant(&mut self, now: Instant) {
        self.expires = Some(now + Duration::from_secs(MINUTES[self.ttl] * 60));
        self.shown = false;
    }
    fn revoke(&mut self) {
        self.expires = None;
        self.shown = false;
    }
    fn query(&self, now: Instant, en: bool) -> Option<&'static str> {
        self.active(now).then_some(word(en,"演示快照 r1 · [0, 3) · 有效 15 点，均值 12，极差 8。第 2 桶不足 5 点，已隐藏，结果不完整。","Demo r1 · [0, 3) · 15 valid points, mean 12, range 8. Bucket 2 has fewer than 5 points and is hidden. Results are incomplete."))
    }
}
#[inline(never)]
pub(super) fn panel(t: &Tokens, ui: &Preview, en: bool, cx: &mut Context<JanusApp>) -> Div {
    let now = Instant::now();
    let active = ui.active(now);
    let mut panel = div().flex().flex_col().gap(px(space::SM)).child(
        regular_button(Button::new("mcp-preview"))
            .label(if active {
                word(en, "MCP · 模拟授权中", "MCP · Mock grant active")
            } else {
                word(en, "MCP · 离线只读演示", "MCP · Offline read-only demo")
            })
            .neutral_outline()
            .on_click(cx.listener(|app, _, _, cx| {
                let p = &mut app.preferences.sharing;
                p.open = !p.open;
                cx.notify();
            })),
    );
    if !ui.open {
        return panel;
    }
    panel = panel
        .child(note(
            t,
            word(en,"仅内置演示数据，不共享真实快照。未安装或启动服务，无外部访问。","Built-in data only. No real snapshots, service or external access."),
        ))
        .child(kv_row(t, word(en,"预览范围","Scope"), word(en,"演示快照 r1 · 通道 A · 3 个聚合桶","Demo r1 · Channel A · 3 buckets")))
        .child(note(
            t,
            word(en,"真实授权需核对接收方；撤销不能追回已经交付的结果。","Verify the recipient before real sharing. Revoking cannot recall delivered results."),
        ));
    if active {
        panel = panel.child(
            div()
                .flex()
                .gap(px(space::SM))
                .child(
                    regular_button(Button::new("mcp-test"))
                        .label(word(en, "模拟只读查询", "Test read-only query"))
                        .neutral_outline()
                        .on_click(cx.listener(|app, _, _, cx| {
                            let p = &mut app.preferences.sharing;
                            p.shown = p.active(Instant::now());
                            cx.notify();
                        })),
                )
                .child(
                    regular_button(Button::new("mcp-revoke"))
                        .label(word(en, "撤销", "Revoke"))
                        .neutral_outline()
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.preferences.sharing.revoke();
                            cx.notify();
                        })),
                ),
        );
        if ui.shown
            && let Some(value) = ui.query(Instant::now(), en)
        {
            panel = panel.child(note(t, value));
        }
    } else {
        if ui.expires.is_some() {
            panel = panel.child(note(
                t,
                word(
                    en,
                    "已过期，查询被拒绝，不自动续期。",
                    "Expired. Queries denied. No automatic renewal.",
                ),
            ))
        }
        panel = panel.child(
            div()
                .flex()
                .gap(px(space::SM))
                .child(choice(
                    "ttl",
                    if en {
                        "Preview duration"
                    } else {
                        "预览时长"
                    },
                    &MINUTES.map(|n| {
                        if en {
                            format!("{n} min")
                        } else {
                            format!("{n} 分钟")
                        }
                    }),
                    ui.ttl,
                    cx,
                    |p, i| p.sharing.ttl = i,
                ))
                .child(
                    regular_button(Button::new("mcp-grant"))
                        .label(word(en, "模拟授权此包", "Simulate grant"))
                        .neutral_outline()
                        .on_click(cx.listener(|app, _, _, cx| {
                            let p = &mut app.preferences.sharing;
                            let now = Instant::now();
                            if p.active(now) {
                                return;
                            }
                            p.grant(now);
                            let duration = Duration::from_secs(MINUTES[p.ttl] * 60);
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(duration).await;
                                let _ = this.update(cx, |_, cx| cx.notify());
                            })
                            .detach();
                            cx.notify();
                        })),
                ),
        );
    }
    panel
}
#[cfg(test)]
mod tests {
    use super::{Duration, Instant, MINUTES, Preview};
    #[test]
    fn mock_grant_is_off_by_default_expires_and_revokes() {
        let mut p = Preview::default();
        let now = Instant::now();
        assert!(p.query(now, false).is_none());
        p.grant(now);
        assert!(p.query(now, true).unwrap().starts_with("Demo r1"));
        assert!(p.query(now, false).unwrap().starts_with("演示快照 r1"));
        assert!(p.query(now + Duration::from_secs(899), true).is_some());
        assert!(p.query(now + Duration::from_secs(900), true).is_none());
        p.revoke();
        assert!(p.query(now, false).is_none());
        assert!(!p.shown);
        assert_eq!(MINUTES.iter().max(), Some(&60));
    }
}
