//! View leases are independent of device lifetime. Closing a tab never disconnects a device.
use super::*;
use crate::state::navigation::Tabs;
use janus_services::SessionKey;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lease {
    binding: StreamBinding,
    session: SessionKey,
    route: String,
}
impl Lease {
    pub(super) fn read(app: &JanusApp, b: StreamBinding) -> Option<Self> {
        if !app.binding_open(b) || b.protocol.id == "raw" {
            return None;
        }
        Some(Self {
            binding: b,
            session: app.service.session_key(b.device_id)?,
            route: app.service.protocol_route(b).ok()?,
        })
    }
    fn valid(&self, app: &JanusApp) -> bool {
        Self::read(app, self.binding).as_ref() == Some(self)
    }
}
pub(super) struct Tab {
    id: u64,
    lease: Lease,
    title: String,
}
#[derive(Default)]
pub(super) struct Desk {
    next: u64,
    confirm: Option<StreamBinding>,
    active: Option<u64>,
    tabs: Vec<Tab>,
}
impl Desk {
    pub(super) fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }
    pub(super) fn open(&mut self, lease: Lease, title: String) {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.lease == lease) {
            self.active = Some(tab.id);
            return;
        }
        self.next += 1;
        self.active = Some(self.next);
        self.tabs.push(Tab {
            id: self.next,
            lease,
            title,
        });
    }
    fn close(&mut self, id: u64) {
        self.tabs.retain(|tab| tab.id != id);
        if self.active == Some(id) {
            self.active = None;
        }
    }
}
impl ProtocolPanel {
    pub(crate) fn protocol_tabs(&self) -> Tabs {
        let desk = &self.live.desk;
        Tabs::from_items(
            desk.tabs
                .iter()
                .map(|tab| (tab.id, tab.title.clone()))
                .collect(),
            desk.active,
        )
    }
    pub(crate) fn select_protocol(&mut self, id: Option<u64>) {
        self.live.preview = None;
        let desk = &mut self.live.desk;
        desk.active = id.filter(|id| desk.tabs.iter().any(|tab| tab.id == *id));
    }
    pub(crate) fn close_protocol(&mut self, id: u64) {
        self.live.desk.close(id);
    }
}
pub(super) fn list(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let mut card = panel(t)
        .gap_2()
        .child(heading(w("已绑定设备", "Bound devices")));
    let names = targets(app);
    let mut any = false;
    for b in app.service.protocol_bindings() {
        let Some(lease) = Lease::read(app, b) else {
            continue;
        };
        any = true;
        let name = names
            .iter()
            .find(|(k, _)| *k == b)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| format!("#{}", b.device_id));
        let display = name.clone();
        let groups = app.service.gh_groups(b).unwrap_or_default().len();
        let rx = app
            .service
            .protocol_summary(b)
            .ok()
            .and_then(|s| s.last_rx_ms)
            .map(|n| format!("{n} ms"))
            .unwrap_or_else(|| "—".into());
        let id = b.device_id;
        let line = row()
            .flex_wrap()
            .child(
                Button::new(format!("open-bound-{id}"))
                    .outline()
                    .label(name)
                    .tooltip(lease.route.clone())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if lease.valid(app) {
                            app.protocol_panel.live.preview = None;
                            app.protocol_panel
                                .live
                                .desk
                                .open(lease.clone(), display.clone());
                            cx.notify();
                        }
                    })),
            )
            .child(hint(
                format!(
                    "{} v{} · {} {} · {} {}",
                    b.protocol.name,
                    b.protocol.version,
                    groups,
                    w("功能", "functions"),
                    w("最后接收", "Last RX"),
                    rx
                ),
                t,
            ))
            .child(div().flex_1())
            .child(
                Button::new(format!("locate-bound-{id}"))
                    .label(w("定位", "Locate"))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if app.binding_open(b) {
                            let e = &mut app.protocol_panel.live;
                            e.target = Some(b);
                            e.field = None;
                            e.choose(b.protocol.id, window, cx);
                            cx.notify();
                        }
                    })),
            );
        let confirm = app.protocol_panel.live.desk.confirm == Some(b);
        let mut line = line.child(
            Button::new(format!("unbind-{id}"))
                .label(if confirm {
                    w("确认解绑", "Confirm unbind")
                } else {
                    w("解绑", "Unbind")
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    if !app.binding_open(b) {
                        return;
                    }
                    let e = &mut app.protocol_panel.live;
                    if !confirm {
                        e.desk.confirm = Some(b);
                    } else if e.desk.confirm.take() == Some(b) {
                        match app.service.unbind_protocol(b) {
                            Ok(raw) => {
                                e.applied.remove(&id);
                                if e.target == Some(b) {
                                    e.target = Some(raw);
                                    e.field = None;
                                    e.choose("plain-text", window, cx);
                                }
                                if let Some(v) = app.views.get_mut(&id) {
                                    v.plot_generation = raw.generation;
                                    v.channels.clear();
                                    v.latest_plot = None;
                                    v.plot_samples = 0;
                                    v.plot_points.clear();
                                }
                            }
                            Err(error) => e.feedback = Some(error.to_string()),
                        }
                    }
                    cx.notify();
                })),
        );
        if confirm {
            line = line.child(
                Button::new(format!("cancel-unbind-{id}"))
                    .label(w("取消", "Cancel"))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.protocol_panel.live.desk.confirm = None;
                        cx.notify();
                    })),
            );
        }
        card = card.child(line);
    }
    if !any {
        card = card.child(hint(
            w(
                "请先连接设备并应用协议。",
                "Connect a device and apply a protocol first.",
            ),
            t,
        ));
    }
    card
}
pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = tab.lease.binding;
    let top = panel(t)
        .gap_2()
        .child(plain(tab.title.clone()))
        .child(plain(format!(
            "{} v{} · r{}",
            b.protocol.name, b.protocol.version, b.generation
        )));
    let mut root = stack().w_full().gap_3().child(top);
    if !tab.lease.valid(app) {
        return root.child(plain(w("会话已失效 · 只读", "Session expired · Read only")));
    }
    if b.protocol.id == "gh-uprotocol" {
        root = root.child(
            panel(t)
                .child(heading(w("实时绘图", "Live plots")))
                .child(app.function_buttons(b, app.language == Language::English, cx)),
        );
    }
    if let Ok(s) = app.service.protocol_summary(b) {
        root = root.child(
            panel(t)
                .child(heading(w("接收统计", "Receive statistics")))
                .child(plain(format!(
                    "{} {} · {} {} · {} {}",
                    w("记录", "Records"),
                    s.records,
                    w("控制帧", "Control"),
                    s.replies,
                    w("错误", "Errors"),
                    s.errors
                ))),
        );
    }
    root
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reuse_requires_exact_route_epoch_and_binding() {
        let mut d = Desk::default();
        let service = janus_services::AppService::default();
        let l = Lease {
            binding: StreamBinding {
                device_id: 1,
                transport: janus_services::TransportType::Serial,
                generation: 1,
                protocol: service.protocol_catalog()[0],
            },
            session: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            route: "a".into(),
        };
        d.open(l.clone(), "same".into());
        d.open(l.clone(), "renamed".into());
        assert_eq!(d.tabs.len(), 1);
        let mut next = l.clone();
        next.session.epoch += 1;
        d.open(next, "same".into());
        let mut next = l.clone();
        next.binding.generation += 1;
        d.open(next, "same".into());
        let mut next = l.clone();
        next.route = "b".into();
        d.open(next, "same".into());
        assert_eq!(d.tabs.len(), 4);
        d.close(2);
        assert_eq!(d.active, Some(4));
        d.close(4);
        assert!(d.current().is_none());
        d.open(l, "same".into());
        assert_eq!(d.active, Some(1));
    }
}
