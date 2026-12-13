//! Choice menus never open a connection. Commit only into the originating draft.
use super::super::models::BAUD_RATES;
use super::*;
#[derive(Clone)]
struct Form {
    kind: &'static str,
    row: usize,
    session: Option<(u64, u64)>,
    field: Entity<InputState>,
    busy: bool,
    advanced: bool,
    en: bool,
}
pub(super) fn editor_controls(
    e: &Editor,
    kind: &'static str,
    row: usize,
    busy: bool,
    en: bool,
    cx: &mut Cx<'_>,
) -> Div {
    Form {
        kind,
        row,
        session: None,
        field: e.values[0].1.clone(),
        busy,
        advanced: true,
        en,
    }
    .render(&e.opts, cx)
}
pub(super) fn session_controls(s: &Session, f: &Fields, en: bool, cx: &mut Cx<'_>) -> Div {
    Form {
        kind: s.kind,
        row: s.target,
        session: Some((s.id, s.epoch)),
        field: f.config.clone(),
        busy: !s.online || s.config_epoch != s.epoch,
        advanced: f.tools.advanced,
        en,
    }
    .render(&s.staged, cx)
}
impl Form {
    fn apply(
        &self,
        key: Option<OptionKey>,
        index: usize,
        app: &mut JanusApp,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let ui = &mut app.devices_ui;
        let (k, row) = (self.kind, self.row);
        if self.busy || ui.active_tab(k) != self.session.map(|(id, _)| id) {
            return;
        }
        let p = if let Some((id, epoch)) = self.session {
            let Some(s) = ui.mock.sessions.get_mut(&id) else {
                return;
            };
            if s.panel != Some(Panel::Config)
                || s.epoch != epoch
                || s.config_epoch != epoch
                || !s.online
                || s.kind != k
                || s.target != row
            {
                return;
            }
            s.discard = false;
            s.config_error = "";
            &mut s.staged
        } else {
            if ui
                .mock
                .land
                .get(k)
                .is_none_or(|l| l.selected != row || l.pending.is_some())
            {
                return;
            }
            let Some(e) = ui.editors.get_mut(&(k, row)) else {
                return;
            };
            if e.values[0].1 != self.field {
                return;
            }
            &mut e.opts
        };
        if let Some(key) = key {
            if p.options(k, row).contains(&key) {
                p.select(key, index)
            }
        } else if matches!((k, row), ("uart", _) | ("ble", 3))
            && let Some(baud) = BAUD_RATES.get(index)
        {
            self.field
                .update(cx, |field, cx| field.set_value(baud.to_string(), w, cx));
        }
        cx.notify();
    }
    fn render(&self, p: &Profile, cx: &mut Cx<'_>) -> Div {
        use OptionKey::*;
        let mut bar = line();
        let en = self.en;
        let tr = |zh, eng| if en { eng } else { zh };
        if matches!((self.kind, self.row), ("uart", _) | ("ble", 3)) {
            let baud = self.field.read(cx).value().parse::<u32>().ok();
            let current = BAUD_RATES.iter().position(|&n| Some(n) == baud);
            bar = bar.child(self.menu(
                None,
                tr("常用波特率", "Baud presets"),
                BAUD_RATES.iter().map(u32::to_string).collect(),
                current,
                cx,
            ));
        }
        for &key in p.options(self.kind, self.row) {
            if !self.advanced && !matches!(key, Bits | Parity | Stop) {
                continue;
            }
            let (label, values, current): (&str, &[&str], usize) = match key {
                Bits => (
                    tr("数据位", "Bits"),
                    &["5", "6", "7", "8"],
                    p.bits.saturating_sub(5) as usize,
                ),
                Parity => (
                    tr("校验", "Parity"),
                    if en {
                        &["None", "Even", "Odd"]
                    } else {
                        &["无", "偶", "奇"]
                    },
                    p.parity,
                ),
                Stop => (
                    tr("停止位", "Stop"),
                    if p.bits == 5 {
                        &["1", "2", "1.5"]
                    } else {
                        &["1", "2"]
                    },
                    p.stop,
                ),
                Flow => (
                    tr("流控", "Flow"),
                    if en {
                        &["None", "RTS/CTS", "XON/XOFF"]
                    } else {
                        &["无", "RTS/CTS", "XON/XOFF"]
                    },
                    p.flow,
                ),
                RxFraming => (
                    tr("接收分帧", "RX framing"),
                    if en {
                        &["Raw blocks", "Lines · LF"]
                    } else {
                        &["原始块", "按行 · LF"]
                    },
                    p.line_rx as usize,
                ),
                Retry => (
                    tr("重连", "Reconnect"),
                    if en {
                        &["Manual", "Confirm first"]
                    } else {
                        &["手动", "需确认"]
                    },
                    p.retry as usize,
                ),
                Auth => (
                    tr("身份", "Identity"),
                    if en {
                        &["Anonymous", "System credential"]
                    } else {
                        &["匿名", "系统凭据"]
                    },
                    p.auth as usize,
                ),
                Dtr => ("DTR", &[], p.dtr as usize),
                Rts => ("RTS", &[], p.rts as usize),
                Keepalive => (tr("保活", "Keepalive"), &[], p.keepalive as usize),
                Tls => ("TLS", &[], p.tls as usize),
            };
            if values.is_empty() {
                let form = self.clone();
                bar = bar.child(
                    Checkbox::new(format!("profile-{:?}-{key:?}", self.field.entity_id()))
                        .label(label)
                        .checked(current == 1)
                        .disabled(self.busy || (key == Rts && p.flow == 1))
                        .on_change(cx.listener(move |app, checked: &bool, w, cx| {
                            form.apply(Some(key), *checked as usize, app, w, cx)
                        })),
                );
            } else {
                bar = bar.child(self.menu(
                    Some(key),
                    label,
                    values.iter().map(|v| v.to_string()).collect(),
                    Some(current),
                    cx,
                ));
            }
        }
        bar
    }
    fn menu(
        &self,
        key: Option<OptionKey>,
        label: &str,
        values: Vec<String>,
        current: Option<usize>,
        cx: &mut Cx<'_>,
    ) -> AnyElement {
        let title = if key.is_some()
            && let Some(v) = current.and_then(|i| values.get(i))
        {
            format!("{label} · {v}")
        } else {
            label.to_owned()
        };
        let button = Button::new(format!("profile-{:?}-{key:?}", self.field.entity_id()))
            .small()
            .label(title.clone())
            .accessibility_label(title)
            .child(Icon::new(IconId::Expand).size(px(14.)));
        if self.busy {
            return button.disabled(true).into_any_element();
        }
        let view = cx.entity().downgrade();
        let form = self.clone();
        button
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                for (i, value) in values.iter().enumerate() {
                    let form = form.clone();
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(value.clone())
                            .checked(current == Some(i))
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |app, cx| form.apply(key, i, app, w, cx));
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}
