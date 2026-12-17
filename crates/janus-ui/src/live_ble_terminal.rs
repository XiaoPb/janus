//! Per-session selectors. Changing the log filter never changes subscriptions;
//! changing the terminal destination never changes a protocol binding.
use super::*;
use gpui_kit::{
    App, RenderOnce, SharedString, Subscription, WeakEntity,
    component::{
        combobox::{Combobox, ComboboxEvent, ComboboxState},
        searchable_list::{SearchableListItem, SearchableVec},
    },
};
use janus_services::ble::{Channel, Path};

const RX_UUID_LABEL: &str = "RX UUID";
const UUID_TRIGGER_WIDTH: f32 = 175.;
const UUID_MENU_WIDTH: f32 = 360.;
const UUID_MENU_MAX_HEIGHT: f32 = 258.;
#[derive(Debug)]
pub(super) struct GattSession {
    channels: Vec<Channel>,
    pub(super) rx: Option<Path>,
    pub(super) tx: Option<Path>,
    pub(super) filter: Vec<Path>,
    pub(super) unavailable: usize,
}

impl GattSession {
    pub(super) fn new(
        channels: Vec<Channel>,
        rx: Option<Path>,
        tx: Option<Path>,
        unavailable: usize,
    ) -> Self {
        Self {
            channels,
            rx,
            tx,
            filter: Vec::new(),
            unavailable,
        }
    }

    pub(super) fn label(&self, path: Path) -> String {
        let label = gatt_label(path.characteristic);
        if self
            .channels
            .iter()
            .any(|c| c.path.characteristic == path.characteristic && c.path.service != path.service)
        {
            format!("{label} · {}", gatt_label(path.service))
        } else {
            label
        }
    }

    pub(super) fn automation_sources(&self) -> Vec<janus_services::Route> {
        self.channels
            .iter()
            .filter(|c| c.notify)
            .map(|c| c.path.into())
            .collect()
    }
    pub(super) fn writable(&self, path: Path) -> bool {
        self.channels
            .iter()
            .any(|c| c.path == path && (c.write || c.write_without_response))
    }

    fn rx_picker(&self, key: SessionKey, en: bool, cx: &mut Cx<'_>) -> RxPicker {
        RxPicker {
            key,
            items: self
                .channels
                .iter()
                .filter(|c| c.notify)
                .map(|c| RxItem {
                    path: c.path,
                    label: self.label(c.path).into(),
                })
                .collect(),
            values: self.filter.clone(),
            app: cx.weak_entity(),
            en,
        }
    }

    pub(super) fn rx_control(&self, key: SessionKey, en: bool, t: &Tokens, cx: &mut Cx<'_>) -> Div {
        control_group()
            .child(text(RX_UUID_LABEL, t.ink_muted))
            .child(self.rx_picker(key, en, cx))
    }

    pub(super) fn tx_control(
        &self,
        key: SessionKey,
        height: f32,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        self.tx_picker(key, height, en, false, cx)
    }

    fn tx_picker(
        &self,
        key: SessionKey,
        height: f32,
        en: bool,
        named: bool,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        use gpui_kit::{
            Anchor,
            component::menu::{DropdownMenu, PopupMenuItem},
        };
        let label = if en { "Write UUID" } else { "发送 UUID" };
        let tx = self
            .channels
            .iter()
            .filter(|c| c.write || c.write_without_response)
            .map(|c| (c.path, self.label(c.path)))
            .collect::<Vec<_>>();
        if tx.is_empty() {
            return None;
        }
        let current = self.tx;
        let app = cx.weak_entity();
        let button = Button::new(format!("ble-tx-{}-{}", key.session_id, key.epoch))
            .ghost()
            .h(px(height))
            .p_0()
            .tooltip(label)
            .accessibility_label(label);
        let glyph = Icon::new(IconId::Settings);
        let button = if named {
            terminal_toolbar::named_contents(button, glyph, label)
        } else {
            button
                .w(px(control::ICON_COMPACT))
                .child(glyph.size(px(control::INLINE_ICON)))
        };
        Some(
            button
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                    menu = menu
                        .scrollable(true)
                        .max_h(px(UUID_MENU_MAX_HEIGHT))
                        .max_w(px(UUID_MENU_WIDTH));
                    for (path, name) in &tx {
                        let app = app.clone();
                        let path = *path;
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(current == Some(path))
                                .on_click(move |_, window, cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.with_session_window(window, cx, |app, _, cx| {
                                            if let Some(link) = selected(app, key)
                                                && let Some(gatt) = &mut link.gatt_session
                                                && gatt.writable(path)
                                            {
                                                let changed = gatt.tx != Some(path);
                                                gatt.tx = Some(path);
                                                if let Some(rx) = gatt.rx {
                                                    link.ble_route = Some(format!(
                                                        "Notify {} · Write {}",
                                                        gatt.label(rx),
                                                        gatt.label(path)
                                                    ));
                                                }
                                                if changed
                                                    && let Some(f) = app
                                                        .devices_ui
                                                        .fields
                                                        .get_mut(&key.session_id)
                                                {
                                                    f.repeat = None;
                                                }
                                                cx.notify();
                                            }
                                        })
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element(),
        )
    }
}

impl Link {
    pub(crate) fn sidebar_rx_control(&self, en: bool, t: &Tokens, cx: &mut Cx<'_>) -> Option<Div> {
        let gatt = self.gatt_session.as_ref()?;
        Some(
            line()
                .flex_wrap()
                .justify_between()
                .child(
                    control_group()
                        .child(Icon::new(IconId::Receive).size(px(control::INLINE_ICON)))
                        .child(text(RX_UUID_LABEL, t.ink_muted)),
                )
                .child(gatt.rx_picker(self.key, en, cx)),
        )
    }

    pub(crate) fn sidebar_tx_control(
        &self,
        online: bool,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        self.gatt_session
            .as_ref()
            .filter(|_| online)
            .and_then(|gatt| gatt.tx_picker(self.key, control::TERMINAL, en, true, cx))
    }
}

fn selected(app: &mut JanusApp, key: SessionKey) -> Option<&mut Link> {
    let ui = &mut app.devices_ui;
    if app.route != Route::Ble || ui.active_tab("ble") != Some(key.session_id) {
        return None;
    }
    ui.mock
        .sessions
        .get_mut(&key.session_id)?
        .network
        .as_mut()
        .filter(|link| link.key == key)
}

#[derive(Clone, PartialEq, Eq)]
struct RxItem {
    path: Path,
    label: SharedString,
}

impl SearchableListItem for RxItem {
    type Value = Path;
    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &Path {
        &self.path
    }
}

type RxItems = SearchableVec<RxItem>;

struct RxState {
    state: Entity<ComboboxState<RxItems>>,
    _subscription: Subscription,
}

#[derive(IntoElement)]
struct RxPicker {
    key: SessionKey,
    items: Vec<RxItem>,
    values: Vec<Path>,
    app: WeakEntity<JanusApp>,
    en: bool,
}

impl RenderOnce for RxPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            key,
            items,
            values,
            app,
            en,
        } = self;
        // A session epoch owns an immutable catalog. A reconnect creates a fresh picker.
        let blocked = items.is_empty();
        let local = window.use_keyed_state(
            format!("ble-log-{}-{}", key.session_id, key.epoch),
            cx,
            move |w, cx: &mut Context<RxState>| {
                let state = cx.new(|cx| {
                    ComboboxState::new(SearchableVec::new(items), vec![], w, cx)
                        .multiple(true)
                        .searchable(true)
                });
                let subscription = cx.subscribe_in(
                    &state,
                    w,
                    move |_, _, event: &ComboboxEvent<RxItems>, window, cx| {
                        let ComboboxEvent::Change(paths) = event else {
                            return;
                        };
                        let _ = app.update(cx, |app, cx| {
                            app.with_session_window(window, cx, |app, _, cx| {
                                if let Some(link) = selected(app, key)
                                    && let Some(gatt) = &mut link.gatt_session
                                    && paths.iter().all(|p| {
                                        gatt.channels.iter().any(|c| c.notify && c.path == *p)
                                    })
                                {
                                    gatt.filter.clone_from(paths);
                                    cx.notify();
                                }
                            })
                        });
                    },
                );
                RxState {
                    state,
                    _subscription: subscription,
                }
            },
        );
        let state = local.read(cx).state.clone();
        if state.read(cx).selected_values() != values {
            state.update(cx, |s, cx| s.set_selected_values(&values, window, cx));
        }
        // The styled Combobox has no public name/value setter; keep its native
        // layout and focus behavior and name the enclosing semantic group.
        div()
            .id(("ble-rx-uuid-group", key.session_id))
            .role(gpui_kit::Role::Group)
            .aria_label(RX_UUID_LABEL)
            .w(px(UUID_TRIGGER_WIDTH))
            .min_w_0()
            .h(px(control::TERMINAL))
            .child(
                Combobox::new(&state)
                    .small()
                    .cleanable(true)
                    .highlight_matches(true)
                    .disabled(blocked)
                    .placeholder(if en { "All UUIDs" } else { "全部 UUID" })
                    .search_placeholder("")
                    .empty(|_, _| div())
                    .menu_width(px(UUID_MENU_WIDTH))
                    .menu_max_h(px(UUID_MENU_MAX_HEIGHT))
                    .w_full()
                    .h(px(control::TERMINAL)),
            )
    }
}
