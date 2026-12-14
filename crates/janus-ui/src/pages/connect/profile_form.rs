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
// Input::h sets the multiline editor height only. Style the actual
// single-line frame, without changing the theme's text metrics.
pub(super) fn parameter_input(state: &Entity<InputState>) -> Input {
    Styled::h(Input::new(state), px(34.)).w_full()
}

// Wrap pairs independently: a wide card never produces a third column,
// and a lone field (or a narrow window) gets the entire row.
pub(super) fn field(label: &str, control: impl IntoElement) -> Div {
    col()
        .flex_1()
        .min_w(px(164.))
        .max_w_full()
        .gap(px(6.))
        .child(div().text_sm().child(label.to_owned()))
        .child(control)
}
pub(super) fn row() -> Div {
    div().flex().flex_wrap().w_full().gap(px(14.)).items_start()
}

fn ordered_options(p: &Profile, kind: &str, index: usize, advanced: bool) -> Vec<OptionKey> {
    use OptionKey::*;
    let mut keys = p.options(kind, index).to_vec();
    keys.retain(|key| advanced || matches!(key, Bits | Parity | Stop | Flow));
    keys.sort_by_key(|key| match key {
        Bits => 0,
        Stop => 1,
        Parity => 2,
        Flow => 3,
        RxFraming | Retry | Auth => 4,
        Dtr | Rts | Tls | Keepalive => 5,
    });
    keys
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
        let mut bar = col().gap(px(14.));
        let mut fields = Vec::new();
        let mut checks = Vec::new();
        let en = self.en;
        let tr = |zh, eng| if en { eng } else { zh };
        if matches!((self.kind, self.row), ("uart", _) | ("ble", 3)) {
            let baud = self.field.read(cx).value().parse::<u32>().ok();
            let current = BAUD_RATES.iter().position(|&n| Some(n) == baud);
            let label = tr("波特率", "Baud rate");
            fields.push(field(
                label,
                parameter_input(&self.field)
                    .aria_label(label)
                    .disabled(self.busy),
            ));
            let presets = tr("常用波特率", "Baud presets");
            fields.push(field(
                presets,
                self.menu(
                    None,
                    presets,
                    BAUD_RATES.iter().map(u32::to_string).collect(),
                    current,
                    cx,
                ),
            ));
        }
        for key in ordered_options(p, self.kind, self.row, self.advanced) {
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
                checks.push(
                    Checkbox::new(format!("profile-{:?}-{key:?}", self.field.entity_id()))
                        .label(label)
                        .checked(current == 1)
                        .disabled(self.busy || (key == Rts && p.flow == 1))
                        .on_change(cx.listener(move |app, checked: &bool, w, cx| {
                            form.apply(Some(key), *checked as usize, app, w, cx)
                        })),
                );
            } else {
                fields.push(field(
                    label,
                    self.menu(
                        Some(key),
                        label,
                        values.iter().map(|v| v.to_string()).collect(),
                        Some(current),
                        cx,
                    ),
                ));
            }
        }
        let mut fields = fields.into_iter();
        while let Some(first) = fields.next() {
            bar = bar.child(row().child(first).children(fields.next()));
        }
        if !checks.is_empty() {
            bar = bar.child(line().gap(px(18.)).min_h(px(30.)).children(checks));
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
        let value = current
            .and_then(|i| values.get(i))
            .map(String::as_str)
            .unwrap_or(if self.en { "Custom" } else { "自定义" });
        let button = Button::new(format!("profile-{:?}-{key:?}", self.field.entity_id()))
            .w_full()
            .h(px(34.))
            .justify_between()
            .label(value.to_owned())
            .accessibility_label(format!("{label}: {value}"))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairs_frame_fields_and_keeps_all_advanced_choices() {
        use OptionKey::*;
        for (kind, index) in [
            ("uart", 0),
            ("ble", 3),
            ("ble", 0),
            ("tcp", 0),
            ("tcp", 1),
            ("mqtt", 0),
        ] {
            let profile = Profile::sample(kind, index);
            let basic = ordered_options(&profile, kind, index, false);
            if matches!((kind, index), ("uart", _) | ("ble", 3)) {
                assert_eq!(basic, [Bits, Stop, Parity, Flow]);
            } else {
                assert!(basic.is_empty());
            }
            let all = ordered_options(&profile, kind, index, true);
            let supported = profile.options(kind, index);
            assert_eq!(all.len(), supported.len());
            assert!(supported.iter().all(|key| all.contains(key)));
            assert!(all.starts_with(&basic));
        }
    }
}
