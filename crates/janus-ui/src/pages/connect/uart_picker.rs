use super::super::device_mock::Landing;
use super::*;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};

type Ports = SearchableVec<String>;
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
    let items = SearchableVec::new((0..targets("uart").len()).map(label).collect::<Vec<_>>());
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
        .gap_3()
        .child(
            Icon::new(IconId::Uart)
                .size(px(17.))
                .text_color(rgb(t.accent)),
        )
        .child(text(if en { "Port" } else { "串口" }, t.ink));
    if let Some(state) = &ui.port_picker {
        bar = bar.child(
            div().flex_1().min_w_0().child(
                Select::new(state)
                    .id("uart-port-picker")
                    .accessibility_label(if en { "Serial port" } else { "串口" })
                    .placeholder(if en { "Select a port" } else { "选择串口" })
                    .empty(move |_, _| {
                        div().p_3().text_sm().child(if en {
                            "No matching ports"
                        } else {
                            "没有匹配的串口"
                        })
                    })
                    .search_placeholder(if en {
                        "Port, chip or VID:PID"
                    } else {
                        "搜索串口、芯片或 VID:PID"
                    })
                    .disabled(busy)
                    .w_full()
                    .h(px(34.)),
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
