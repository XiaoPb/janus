use super::*;
use gpui_kit::{
    App, RenderOnce, Subscription, WeakEntity,
    base::Disableable,
    component::{
        combobox::{Combobox, ComboboxEvent, ComboboxState},
        searchable_list::{SearchableListItem, SearchableVec},
    },
};
use janus_services::{GhGroup, SessionKey, StreamBinding, TransportType};

const SELECT_MIN_WIDTH: f32 = 124.;
const MENU_WIDTH: f32 = 260.;
const MENU_MAX_HEIGHT: f32 = 246.;
const TRANSPORT_WIDTH: f32 = 58.;
const DEVICE_WIDTH: f32 = 164.;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Source {
    binding: StreamBinding,
    session: SessionKey,
    route: String,
}

impl Source {
    fn read(app: &JanusApp, binding: StreamBinding) -> Option<Self> {
        if binding.protocol.id == "raw" || !app.binding_open(binding) {
            return None;
        }
        Some(Self {
            binding,
            session: app.service.session_key(binding.device_id)?,
            route: app.service.protocol_route(binding).ok()?,
        })
    }

    fn matches(&self, group: &GhGroup) -> bool {
        self.binding == group.binding && self.session == group.session && self.route == group.route
    }

    fn groups(&self, app: &JanusApp) -> Option<Vec<GhGroup>> {
        let mut groups = app.service.gh_groups(self.binding).ok()?;
        groups.retain(|g| self.matches(g) && g.cursor > 0);
        Some(groups)
    }

    fn name(&self, app: &JanusApp) -> Option<String> {
        let id = self.binding.device_id;
        let kind = match self.binding.transport {
            TransportType::Serial => return app.live_configs.get(&id).map(|c| c.port_name.clone()),
            TransportType::BleNative | TransportType::BleAt => "ble",
            TransportType::Tcp | TransportType::Udp => "tcp",
            TransportType::Rtt => "rtt",
            TransportType::Mqtt => "mqtt",
            TransportType::CsvReplay => return None,
        };
        app.devices_ui
            .tabs(kind, app.language)
            .into_iter()
            .find_map(|(key, name)| {
                (key == id).then_some(match self.binding.protocol.id {
                    "ble-gatt" => format!("{name} · GATT"),
                    "modbus-read" => format!("{name} · Modbus"),
                    _ => name,
                })
            })
    }

    fn fields(&self, app: &JanusApp) -> Vec<String> {
        let Ok(stats) = app.service.protocol_summary(self.binding) else {
            return vec![];
        };
        // One history owns one concrete RX route. Request the current cursor to
        // obtain its field catalog without cloning the ring on every repaint.
        app.service
            .protocol_snapshot(self.binding, stats.records)
            .map(|s| s.fields)
            .unwrap_or_default()
    }
}

fn transport(kind: TransportType) -> &'static str {
    match kind {
        TransportType::Serial => "UART",
        TransportType::BleNative => "BLE",
        TransportType::BleAt => "BLE AT",
        TransportType::Tcp => "TCP",
        TransportType::Udp => "UDP",
        TransportType::Mqtt => "MQTT",
        TransportType::Rtt => "RTT",
        TransportType::CsvReplay => "CSV",
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
enum Value {
    Function(u8),
    Field(String),
}

#[derive(Clone, Eq, PartialEq)]
struct Entry(Value, SharedString);

impl SearchableListItem for Entry {
    type Value = Value;
    fn title(&self) -> SharedString {
        self.1.clone()
    }
    fn value(&self) -> &Value {
        &self.0
    }
}

type Items = SearchableVec<Entry>;
struct PickerState {
    entries: Vec<Entry>,
    input: Entity<ComboboxState<Items>>,
    _subscription: Subscription,
}

fn selected_groups(groups: &[GhGroup], selected: &[Value]) -> Vec<GhGroup> {
    groups
        .iter()
        .filter(|g| selected.contains(&Value::Function(g.function_id)))
        .cloned()
        .collect()
}

fn fits(w: &PlotWorkspace, groups: &[GhGroup]) -> bool {
    !groups.is_empty()
        && groups.iter().filter(|g| w.function_id(g).is_none()).count()
            <= functions::MAX_TABS.saturating_sub(w.functions.len())
}

#[derive(IntoElement)]
struct Picker {
    generic_occupied: bool,
    app: WeakEntity<JanusApp>,
    source: Source,
    new_tabs: Vec<Value>,
    free: usize,
    entries: Vec<Entry>,
    multiple: bool,
    en: bool,
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            generic_occupied,
            app,
            source,
            new_tabs,
            free,
            entries,
            multiple,
            en,
        } = self;
        let key = format!(
            "plot-source-{}-{}-{}-{}-{}-{}",
            source.binding.device_id,
            source.session.session_id,
            source.session.epoch,
            source.binding.generation,
            source.binding.protocol.id,
            source.route
        );
        let empty = entries.is_empty();
        let observer = app.clone();
        let initial = entries.clone();
        let state =
            window.use_keyed_state(key.clone(), cx, move |w, cx: &mut Context<PickerState>| {
                let input = cx.new(|cx| {
                    ComboboxState::new(SearchableVec::new(initial.clone()), vec![], w, cx)
                        .multiple(multiple)
                        .searchable(true)
                });
                let subscription = cx.subscribe_in(
                    &input,
                    w,
                    move |_, _, event: &ComboboxEvent<Items>, _, cx| {
                        if matches!(event, ComboboxEvent::Change(_)) {
                            let _ = observer.update(cx, |_, cx| cx.notify());
                        }
                    },
                );
                PickerState {
                    entries: initial,
                    input,
                    _subscription: subscription,
                }
            });
        let input = state.read(cx).input.clone();
        if state.read(cx).entries != entries {
            input.update(cx, |combo, cx| {
                let selected = combo.selected_values();
                combo.set_items(SearchableVec::new(entries.clone()), window, cx);
                combo.set_selected_values(&selected, window, cx);
            });
            state.update(cx, |local, _| local.entries = entries);
        }
        let selection = input.read(cx).selected_values();
        let can_open = if multiple {
            !selection.is_empty()
                && selection.iter().filter(|id| new_tabs.contains(id)).count() <= free
        } else {
            matches!(selection.as_slice(), [Value::Field(_)])
                || (janus_services::is_waveform(source.binding.protocol.id) && !empty)
        };
        let can_all = !empty && new_tabs.len() <= free;
        let all = app.clone();
        let row_source = source.clone();
        let field = match (multiple, en) {
            (true, true) => "Functions",
            (true, false) => "功能",
            (false, true) => "Data column",
            (false, false) => "数据列",
        };
        let mut controls = row()
            .flex_1()
            .min_w_0()
            .child(field)
            .child(
                div()
                    .id(format!("{key}-field"))
                    .aria_label(field)
                    .flex_1()
                    .min_w(px(SELECT_MIN_WIDTH))
                    .h(px(control::FORM))
                    .child(
                        Combobox::new(&input)
                            .disabled(empty)
                            .cleanable(true)
                            .highlight_matches(true)
                            .empty(|_, _| div())
                            .placeholder("")
                            .search_placeholder("")
                            .menu_width(px(MENU_WIDTH))
                            .menu_max_h(px(MENU_MAX_HEIGHT))
                            .w_full()
                            .h(px(control::FORM)),
                    ),
            )
            .child(
                regular_button(Button::new(format!("{key}-open")))
                    .label(if en { "Open plot" } else { "打开绘图" })
                    .disabled(!can_open || !multiple && generic_occupied)
                    .on_click(move |_, _, cx| {
                        let selection = input.read(cx).selected_values();
                        let _ = app.update(cx, |app, cx| {
                            let b = source.binding;
                            if Source::read(app, b).as_ref() != Some(&source) {
                                return;
                            }
                            if multiple {
                                let Some(groups) = source.groups(app) else {
                                    return;
                                };
                                let requested = selected_groups(&groups, &selection);
                                if requested.len() == selection.len()
                                    && fits(&app.plot_workspace, &requested)
                                {
                                    app.open_plot_groups(b, requested, cx);
                                }
                            } else if app.plot_workspace.live.is_none()
                                && let Some(Value::Field(field)) =
                                    selection.first().cloned().or_else(|| {
                                        janus_services::is_waveform(b.protocol.id)
                                            .then(|| {
                                                source
                                                    .fields(app)
                                                    .into_iter()
                                                    .next()
                                                    .map(Value::Field)
                                            })
                                            .flatten()
                                    })
                                && let Some(port) = source.name(app)
                            {
                                app.open_protocol_plot(
                                    b,
                                    port,
                                    source.route.clone(),
                                    field.clone(),
                                );
                            }
                            cx.notify();
                        });
                    }),
            );
        if multiple {
            controls = controls.child(
                regular_button(Button::new(format!("{key}-all")))
                    .primary()
                    .label(if en {
                        "Open all functions"
                    } else {
                        "打开全部功能"
                    })
                    .disabled(!can_all)
                    .on_click(move |_, _, cx| {
                        let _ = all.update(cx, |app, cx| {
                            let b = row_source.binding;
                            if Source::read(app, b).as_ref() != Some(&row_source) {
                                return;
                            }
                            let Some(current) = row_source.groups(app) else {
                                return;
                            };
                            if fits(&app.plot_workspace, &current) {
                                app.open_plot_groups(b, current, cx);
                                cx.notify();
                            }
                        });
                    }),
            );
        }
        controls
    }
}

pub(super) fn panel(app: &JanusApp, t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    panel_for(app, t, en, cx.weak_entity())
}

pub(super) fn panel_for(
    app: &JanusApp,
    t: Tokens,
    en: bool,
    owner: WeakEntity<JanusApp>,
) -> gpui_kit::Div {
    let mut body = card(t)
        .gap(px(space::MD))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(if en {
            "Select protocol source"
        } else {
            "选择协议数据源"
        }));
    for binding in app.service.protocol_bindings() {
        let Some(source) = Source::read(app, binding) else {
            continue;
        };
        let Some(name) = source.name(app) else {
            continue;
        };
        let groups = source.groups(app);
        let multiple = groups.is_some();
        let mut new_tabs = Vec::new();
        let entries = if let Some(groups) = groups {
            new_tabs.extend(
                groups
                    .iter()
                    .filter(|g| app.plot_workspace.function_id(g).is_none())
                    .map(|g| Value::Function(g.function_id)),
            );
            groups
                .iter()
                .map(|g| {
                    Entry(
                        Value::Function(g.function_id),
                        functions::title(g, en).into(),
                    )
                })
                .collect()
        } else {
            source
                .fields(app)
                .into_iter()
                .map(|s| Entry(Value::Field(s.clone()), s.into()))
                .collect()
        };
        body = body.child(
            toolbar()
                .child(
                    div()
                        .w(px(TRANSPORT_WIDTH))
                        .child(transport(binding.transport)),
                )
                .child(div().w(px(DEVICE_WIDTH)).min_w_0().truncate().child(name))
                .child(Picker {
                    generic_occupied: app.plot_workspace.live.is_some(),
                    app: owner.clone(),
                    source,
                    new_tabs,
                    free: functions::MAX_TABS.saturating_sub(app.plot_workspace.functions.len()),
                    entries,
                    multiple,
                    en,
                }),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::ProtocolDescriptor;

    fn group(id: u8) -> GhGroup {
        GhGroup {
            binding: StreamBinding {
                device_id: 42,
                generation: 7,
                transport: TransportType::BleNative,
                protocol: ProtocolDescriptor {
                    id: "typed",
                    version: 1,
                    name: "Typed",
                    max_frame_bytes: 256,
                },
            },
            session: SessionKey {
                session_id: 42,
                epoch: 2,
            },
            route: "notify-b".into(),
            function_id: id,
            name: None,
            channel_mask: 1,
            revision: 2,
            fields: vec!["data".into()],
            agc_fields: vec![],
            cursor: 8,
        }
    }
    #[test]
    fn source_devices_selection_is_by_function_not_position_or_field() {
        let choices = [
            Value::Function(7),
            Value::Function(2),
            Value::Field("3".into()),
        ];
        let groups = [group(3), group(2), group(7)];
        assert_eq!(selected_groups(&groups, &choices), [group(2), group(7)]);
        assert!(selected_groups(&groups, &[]).is_empty());
    }

    #[test]
    fn source_devices_reject_stale_rebound_or_sibling_routes() {
        let mut g = group(6);
        let source = Source {
            binding: g.binding,
            session: g.session,
            route: g.route.clone(),
        };
        assert!(source.matches(&g));
        g.binding.device_id += 1;
        assert!(!source.matches(&g));
        g.binding = source.binding;
        g.session.epoch += 1;
        assert!(!source.matches(&g));
        g.session = source.session;
        g.route = "notify-a".into();
        assert!(!source.matches(&g));
        g.route = source.route.clone();
        g.binding.generation += 1;
        assert!(!source.matches(&g));
    }
}
