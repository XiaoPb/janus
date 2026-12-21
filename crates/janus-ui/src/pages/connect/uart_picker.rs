use super::super::device_mock::Landing;
use super::*;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

#[derive(Clone)]
pub(super) struct PortChoice {
    pub port: String,
    title: String,
}

impl PortChoice {
    pub(super) fn hardware(info: &janus_services::SerialPortInfo) -> Self {
        let port = info.port_name.clone();
        let clean = |value: Option<&str>| {
            value
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty())
        };
        let product = clean(info.product.as_deref()).and_then(|value| {
            let stripped = value
                .rsplit_once(" (")
                .filter(|(_, suffix)| {
                    suffix.strip_suffix(')').is_some_and(|inner| {
                        inner.eq_ignore_ascii_case(&port)
                            || inner
                                .split_once("->")
                                .is_some_and(|(from, _)| from.eq_ignore_ascii_case(&port))
                    })
                })
                .map_or(value.as_str(), |(head, _)| head);
            (!stripped.eq_ignore_ascii_case(&port) && !stripped.is_empty())
                .then(|| stripped.to_owned())
        });
        let manufacturer = clean(info.manufacturer.as_deref()).filter(|mfg| {
            !mfg.eq_ignore_ascii_case(&port)
                && !product.as_ref().is_some_and(|name| {
                    name.to_ascii_lowercase()
                        .starts_with(&mfg.to_ascii_lowercase())
                })
        });
        let title = std::iter::once(port.as_str())
            .chain(manufacturer.as_deref())
            .chain(product.as_deref())
            .collect::<Vec<_>>()
            .join(" · ");
        Self { port, title }
    }
}

impl SelectItem for PortChoice {
    type Value = String;
    fn value(&self) -> &String {
        &self.port
    }
    fn title(&self) -> gpui_kit::SharedString {
        self.title.clone().into()
    }
}

pub(super) type Ports = SearchableVec<PortChoice>;
pub(super) type Picker = Entity<SelectState<Ports>>;

fn label(i: usize) -> String {
    let target = &targets("uart")[i];
    format!("{} · {}", target.name, target_identity(target.detail))
}

// A filtered row number is not a port identity. Resolve the confirmed value
// against the full enumeration; selection never opens a transport.
fn choose(l: &mut Landing, value: &str) {
    if l.empty || l.pending.is_some() {
        return;
    }
    if let Some(i) = (0..targets("uart").len()).find(|&i| label(i) == value) {
        l.selected = i;
        l.query.clear();
        l.message = "";
    }
}

pub(super) fn sync(ui: &mut DeviceWorkspace, w: &mut Window, cx: &mut Cx<'_>) {
    let land = ui.mock.land.get("uart");
    if land.is_some_and(|l| l.empty) || ui.active_tab("uart").is_some() {
        ui.port_picker = None;
        return;
    }
    let selected = land.map_or(0, |l| l.selected);
    if let Some(state) = &ui.port_picker {
        let value = label(selected);
        if state.read(cx).selected_value() != Some(&value) {
            state.update(cx, |s, cx| s.set_selected_value(&value, w, cx));
        }
        return;
    }
    let items = SearchableVec::new(
        (0..targets("uart").len())
            .map(|i| {
                let title = label(i);
                PortChoice {
                    port: title.clone(),
                    title,
                }
            })
            .collect::<Vec<_>>(),
    );
    let state = cx
        .new(|cx| SelectState::new(items, Some(IndexPath::new(selected)), w, cx).searchable(true));
    cx.subscribe(&state, |app, source, event: &SelectEvent<Ports>, cx| {
        let ui = &mut app.devices_ui;
        if let SelectEvent::Confirm(Some(value)) = event
            && ui.port_picker.as_ref() == Some(&source)
        {
            choose(ui.mock.land.entry("uart".into()).or_default(), value);
            cx.notify();
        }
    })
    .detach();
    ui.port_picker = Some(state);
}

pub(super) fn picker(ui: &DeviceWorkspace, en: bool, busy: bool, t: &Tokens, index: usize) -> Div {
    let mut bar = line()
        .flex_shrink_0()
        .gap(px(space::MD))
        .child(
            Icon::new(IconId::Uart)
                .size(px(control::INLINE_ICON))
                .text_color(rgb(t.accent)),
        )
        .child(text(if en { "Port" } else { "串口" }, t.ink));
    if let Some(state) = &ui.port_picker {
        bar = bar.child(
            div().flex_1().min_w_0().child(
                crate::ui::select_surface(Select::new(state), crate::theme::glass::input_fill())
                    .id("uart-port-picker")
                    .accessibility_label(if en { "Serial port" } else { "串口" })
                    .placeholder("")
                    .empty(|_, _| div())
                    .search_placeholder("")
                    .disabled(busy)
                    .w_full()
                    .h(px(control::FORM)),
            ),
        );
    }
    bar.child(if targets("uart")[index].failure.is_some() {
        text(if en { "Unknown" } else { "状态未知" }, t.warn)
    } else {
        text(if en { "Available" } else { "可用" }, t.ok)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hardware_label_keeps_driver_identity_and_avoids_redundant_suffixes() {
        let mut info = janus_services::SerialPortInfo {
            port_name: "COM9".into(),
            manufacturer: Some("ELTIMA ".into()),
            product: Some("ELTIMA Virtual Serial Port (COM9->COM10)".into()),
        };
        let choice = PortChoice::hardware(&info);
        assert_eq!(choice.value(), "COM9");
        assert_eq!(choice.title(), "COM9 · ELTIMA Virtual Serial Port");
        info.manufacturer = Some("SEGGER".into());
        info.product = Some("JLink CDC UART Port (COM9)".into());
        assert_eq!(
            PortChoice::hardware(&info).title(),
            "COM9 · SEGGER · JLink CDC UART Port"
        );
        info.manufacturer = None;
        info.product = None;
        info.port_name = "/dev/ttyUSB0".into();
        assert_eq!(PortChoice::hardware(&info).title(), "/dev/ttyUSB0");
    }

    #[test]
    fn filtered_selection_is_not_a_connect_or_a_retarget_on_refresh() {
        let mut land = Landing::default();
        choose(&mut land, "COM7 · CP210x · 10C4:EA60");
        assert_eq!(land.selected, 1);
        assert_eq!(land.pending, None);
        land.empty = true;
        choose(&mut land, &label(0));
        land.empty = false;
        assert_eq!(label(land.selected), "COM7 · CP210x · 10C4:EA60");
        choose(&mut land, "COM77");
        assert_eq!(land.selected, 1);
        land.pending = Some((8, 1));
        choose(&mut land, &label(2));
        assert_eq!(land.selected, 1);
    }
}
