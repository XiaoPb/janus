//! In-process rehearsal only. The grant has no serialization, transport or file capability.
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
    fn query(&self, now: Instant) -> Option<&'static str> {
        self.active(now).then_some("演示快照 r1 · [0, 3) · 有效 15 点，均值 12，极差 8。第 2 桶不足 5 点，已隐藏，结果不完整。")
    }
}
#[inline(never)]
pub(super) fn panel(t: &Tokens, ui: &Preview, en: bool, cx: &mut Context<JanusApp>) -> Div {
    let now = Instant::now();
    let active = ui.active(now);
    let mut panel = div().flex().flex_col().gap_2().child(
        Button::new("mcp-preview")
            .label(if active {
                "MCP · 模拟授权中"
            } else {
                "MCP · 离线只读演示"
            })
            .outline()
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
            "仅内置演示数据，不共享真实快照。未安装或启动服务，无外部访问。",
        ))
        .child(kv_row(t, "预览范围", "演示快照 r1 · 通道 A · 3 个聚合桶"))
        .child(note(
            t,
            "真实授权需核对接收方；撤销不能追回已经交付的结果。",
        ));
    if active {
        panel =
            panel.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("mcp-test")
                            .label("模拟只读查询")
                            .outline()
                            .on_click(cx.listener(|app, _, _, cx| {
                                let p = &mut app.preferences.sharing;
                                p.shown = p.query(Instant::now()).is_some();
                                cx.notify();
                            })),
                    )
                    .child(Button::new("mcp-revoke").label("撤销").outline().on_click(
                        cx.listener(|app, _, _, cx| {
                            app.preferences.sharing.revoke();
                            cx.notify();
                        }),
                    )),
            );
        if ui.shown
            && let Some(value) = ui.query(Instant::now())
        {
            panel = panel.child(note(t, value));
        }
    } else {
        if ui.expires.is_some() {
            panel = panel.child(note(t, "已过期，查询被拒绝，不自动续期。"))
        }
        panel = panel.child(
            div()
                .flex()
                .gap_2()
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
                    Button::new("mcp-grant")
                        .label("模拟授权此包")
                        .outline()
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
        assert!(p.query(now).is_none());
        p.grant(now);
        assert!(p.query(now + Duration::from_secs(899)).is_some());
        assert!(p.query(now + Duration::from_secs(900)).is_none());
        p.revoke();
        assert!(p.query(now).is_none());
        assert!(!p.shown);
        assert_eq!(MINUTES.iter().max(), Some(&60));
    }
}
