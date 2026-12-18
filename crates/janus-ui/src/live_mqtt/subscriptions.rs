//! Native session popovers and confirmed-subscription presentation.
use super::*;
use gpui_kit::{
    Anchor,
    component::{color_picker::ColorPicker, color_picker::ColorPickerState, popover::Popover},
};
use janus_services::mqtt::{Mqtt5RetainHandling, Mqtt5SubscribeOptions};
use std::cell::RefCell;
use subscription_colors::{Choice, SWATCHES};

#[derive(Debug, Default)]
pub(super) struct Ui {
    draft: Option<Draft>,
    pub(super) pending: RefCell<HashMap<String, Choice>>,
}
#[derive(Debug)]
struct Draft {
    owner: gpui_kit::AnyWindowHandle,
    edit: Option<String>,
    filter: Entity<InputState>,
    alias: Entity<InputState>,
    rgb: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    choice: Option<Choice>,
    qos: u8,
    v5: Option<V5Draft>,
}
const MAX_USER_PROPERTIES: usize = 64;

#[derive(Debug)]
struct V5Draft {
    open: bool,
    identifier: Entity<InputState>,
    no_local: bool,
    retain_as_published: bool,
    retain_handling: Mqtt5RetainHandling,
    properties: Vec<(Entity<InputState>, Entity<InputState>)>,
}
impl V5Draft {
    fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        Self {
            open: false,
            identifier: draft_input(w, cx, ""),
            no_local: false,
            retain_as_published: false,
            retain_handling: Mqtt5RetainHandling::Always,
            properties: Vec::new(),
        }
    }

    fn options(&self, qos: u8, cx: &Cx<'_>) -> Option<Mqtt5SubscribeOptions> {
        let identifier = subscription_id(&value(&self.identifier, cx))?;
        let mut properties = Vec::with_capacity(self.properties.len());
        let mut bytes = 5usize;
        for (name, property) in &self.properties {
            let (name, property) = (name.read(cx).value(), property.read(cx).value());
            bytes = bytes.saturating_add(5 + name.len() + property.len());
            if bytes > 64 * 1024 {
                return None;
            }
            properties.push((name.to_string(), property.to_string()));
        }
        Mqtt5SubscribeOptions::new(
            qos_level(qos),
            identifier,
            self.no_local,
            self.retain_as_published,
            self.retain_handling,
            properties,
        )
        .ok()
    }
}

fn draft_input(w: &mut Window, cx: &mut Cx<'_>, value: &str) -> Entity<InputState> {
    let input = field(w, cx, value);
    cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify();
        }
    })
    .detach();
    input
}

fn subscription_id(input: &str) -> Option<Option<u32>> {
    if input.is_empty() {
        return Some(None);
    }
    let id = input
        .bytes()
        .all(|c| c.is_ascii_digit())
        .then(|| input.parse::<u32>().ok())
        .flatten()?;
    (1..=268_435_455).contains(&id).then_some(Some(id))
}

pub(super) struct Submission {
    pub(super) filter: String,
    pub(super) alias: String,
    pub(super) choice: Option<Choice>,
    pub(super) qos: u8,
    pub(super) v5: Option<Mqtt5SubscribeOptions>,
}
impl Ui {
    pub(super) fn sync(&self, view: &View) {
        let snapshot = &view.snapshot;
        let mut colors = view.subscription_colors.borrow_mut();
        colors.sync(&snapshot.subscriptions);
        self.pending.borrow_mut().retain(|filter, choice| {
            !colors.set(filter, *choice) && snapshot.pending.contains(filter)
        });
    }
}
pub(super) fn dark(t: &Tokens) -> bool {
    crate::ui::contrast(t.surface, 0) < crate::ui::contrast(t.surface, 0xffffff)
}
fn hex(input: &str) -> Option<u32> {
    let input = input.trim().trim_start_matches('#');
    (input.len() == 6 && input.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(input, 16).ok())
        .flatten()
}
pub(super) fn view_mut<'a>(
    app: &'a mut JanusApp,
    key: SessionKey,
    w: &Window,
) -> Option<&'a mut View> {
    if app.route != Route::Mqtt
        || app.devices_ui.active_tab("mqtt") != Some(key.session_id)
        || app.session_action_window(Route::Mqtt, key.session_id) != w.window_handle()
    {
        return None;
    }
    let link = app
        .devices_ui
        .mock
        .sessions
        .get_mut(&key.session_id)?
        .network
        .as_mut()?;
    (link.key == key).then_some(&mut link.view)
}

pub(super) fn new_button(
    s: &Session,
    v: &View,
    t: &Tokens,
    en: bool,
    off: bool,
    owner: Option<gpui_kit::AnyWindowHandle>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    popup(
        s,
        v,
        None,
        crate::ui::regular_button(Button::new(("mqtt-new-sub", s.id)))
            .with_variant(ButtonVariant::Primary)
            .label(tr2(en, "新建订阅", "New Subscription"))
            .disabled(off),
        t,
        en,
        off,
        owner,
        cx,
    )
}
#[allow(clippy::too_many_arguments)]
fn popup(
    s: &Session,
    v: &View,
    edit: Option<String>,
    trigger: Button,
    t: &Tokens,
    en: bool,
    off: bool,
    owner: Option<gpui_kit::AnyWindowHandle>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let key = s.network.as_ref().unwrap().key;
    let l = |zh, eng| tr2(en, zh, eng);
    let night = dark(t);
    let mut pop = Popover::new(format!(
        "mqtt-sub-{}-{}-{:?}",
        key.session_id, key.epoch, edit
    ))
    .anchor(Anchor::TopLeft)
    .trigger(trigger)
    .open(
        v.subscription_ui
            .draft
            .as_ref()
            .is_some_and(|d| d.edit == edit && Some(d.owner) == owner),
    );
    let target = edit.clone();
    let rendered_draft = v
        .subscription_ui
        .draft
        .as_ref()
        .filter(|d| d.edit == edit && Some(d.owner) == owner)
        .map(|d| d.filter.entity_id());
    pop = pop.on_open_change(JanusApp::window_listener(
        cx,
        move |app, show: &bool, w, cx| {
            let live_v5 = app.service.mqtt_version(key) == Some(MqttVersion::V5)
                && app.service.mqtt_connack(key).is_some();
            let Some(view) = view_mut(app, key, w) else {
                return;
            };
            if *show {
                if target
                    .as_ref()
                    .is_some_and(|f| !view.snapshot.subscriptions.contains(f))
                {
                    return;
                }
                let filter = target.as_deref().unwrap_or_default();
                let choice = if target.is_none() {
                    Some(view.subscription_colors.borrow_mut().next_choice())
                } else {
                    view.subscription_colors.borrow().choice(filter)
                };
                let initial_color = choice
                    .and_then(|choice| choice.rgb(night))
                    .unwrap_or(0x1b5ac4);
                let picker =
                    cx.new(|cx| ColorPickerState::new(w, cx).default_value(rgb(initial_color)));
                if view
                    .subscription_ui
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.edit == target && d.owner == w.window_handle())
                {
                    return;
                }
                view.subscription_ui.draft = Some(Draft {
                    owner: w.window_handle(),
                    edit: target.clone(),
                    filter: draft_input(w, cx, filter),
                    alias: field(
                        w,
                        cx,
                        view.aliases
                            .get(filter)
                            .map(String::as_str)
                            .unwrap_or_default(),
                    ),
                    rgb: draft_input(w, cx, ""),
                    picker: picker.clone(),
                    choice,
                    qos: 0,
                    v5: (target.is_none() && live_v5).then(|| V5Draft::new(w, cx)),
                });
                let target = target.clone();
                cx.subscribe_in(
                    &picker,
                    w,
                    move |app,
                          source,
                          event: &gpui_kit::component::color_picker::ColorPickerEvent,
                          w,
                          cx| {
                        app.with_session_window(w, cx, |app, w, cx| {
                            use gpui_kit::component::color_picker::ColorPickerEvent;
                            if let ColorPickerEvent::Change(Some(color)) = event
                                && let Some(d) = view_mut(app, key, w)
                                    .and_then(|v| v.subscription_ui.draft.as_mut())
                                    .filter(|d| {
                                        d.edit == target
                                            && d.picker == *source
                                            && d.owner == w.window_handle()
                                    })
                            {
                                let rgb: gpui_kit::Rgba = (*color).into();
                                let channel = |component: f32| {
                                    (component.clamp(0., 1.) * 255.).round() as u32
                                };
                                let hex =
                                    (channel(rgb.r) << 16) | (channel(rgb.g) << 8) | channel(rgb.b);
                                d.choice = Some(Choice::Custom(hex));
                                set(&d.rgb, &format!("#{hex:06X}"), w, cx);
                                cx.notify();
                            }
                        });
                    },
                )
                .detach();
            } else if view.subscription_ui.draft.as_ref().is_some_and(|d| {
                d.edit == target
                    && d.owner == w.window_handle()
                    && rendered_draft == Some(d.filter.entity_id())
            }) {
                view.subscription_ui.draft = None;
            }
            cx.notify();
        },
    ));
    let Some(draft) = v
        .subscription_ui
        .draft
        .as_ref()
        .filter(|d| d.edit == edit && Some(d.owner) == owner)
    else {
        return pop.into_any_element();
    };
    let draft_id = draft.filter.entity_id();
    const POPUP_WIDTH: f32 = control::COMFORTABLE * 6.0;
    let mut content = stack().w(px(POPUP_WIDTH)).gap(px(space::SM));
    if edit.is_none() {
        content = content.child(required(
            &draft.filter,
            l("订阅筛选器", "Subscription filter"),
            off,
            t,
        ));
        if s.network.as_ref().is_some_and(Link::mqtt_high_qos) {
            content = content.child(crate::pages::choice::select(
                format!("mqtt-sub-qos-{}", key.session_id),
                "QoS",
                "QoS",
                Some(draft.qos),
                (0..3u8).map(|i| (i, format!("QoS {i}"))).collect(),
                move |app, qos, w, cx| {
                    app.with_session_window(w, cx, |app, w, cx| {
                        if let Some(d) = view_mut(app, key, w)
                            .and_then(|v| v.subscription_ui.draft.as_mut())
                            .filter(|d| {
                                d.edit.is_none()
                                    && d.owner == w.window_handle()
                                    && d.filter.entity_id() == draft_id
                            })
                        {
                            d.qos = qos;
                            cx.notify();
                        }
                    });
                },
                cx,
            ));
        }
    }
    content = content.child(input(&draft.alias, l("本地别名", "Local alias"), false, t));
    if let Some(v5) = &draft.v5 {
        content = content.child(v5_controls(v5, key, draft_id, en, t, off, cx));
    }
    const SWATCH_COLUMNS: usize = 5;
    let mut palettes = [row().justify_between(), row().justify_between()];
    let has_custom = !value(&draft.rgb, cx).trim().is_empty();
    for (index, _) in SWATCHES.iter().enumerate() {
        let selection = Choice::Swatch(index);
        let rgb = selection.rgb(dark(t)).expect("indexed palette entry");
        let active = draft.choice == Some(selection) && !has_custom;
        let target = edit.clone();
        let slot = index / SWATCH_COLUMNS;
        let palette_row = std::mem::replace(&mut palettes[slot], row());
        palettes[slot] = palette_row.child(
            Button::new(("mqtt-sub-color", index))
                .ghost()
                .size(px(control::TERMINAL))
                .tooltip(format!("#{rgb:06X}"))
                .accessibility_label(format!("#{rgb:06X}"))
                .toggled(active)
                .child(
                    div()
                        .size(px(control::INLINE_ICON))
                        .rounded(crate::ui::design::corner::MD)
                        .bg(rgb_color(rgb)),
                )
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if let Some(d) = view_mut(app, key, w)
                        .and_then(|v| v.subscription_ui.draft.as_mut())
                        .filter(|d| {
                            d.edit == target
                                && d.owner == w.window_handle()
                                && d.filter.entity_id() == draft_id
                        })
                    {
                        d.choice = Some(selection);
                        d.picker
                            .update(cx, |p, cx| p.set_value(rgb_color(rgb), w, cx));
                        set(&d.rgb, "", w, cx);
                        cx.notify();
                    }
                })),
        );
    }
    let filter = value(&draft.filter, cx);
    let raw_rgb = value(&draft.rgb, cx);
    let custom = hex(&raw_rgb).map(Choice::Custom);
    let invalid = !raw_rgb.trim().is_empty() && custom.is_none()
        || draft
            .v5
            .as_ref()
            .is_some_and(|config| config.options(draft.qos, cx).is_none())
        || edit.is_none()
            && (!janus_services::mqtt::valid_filter(&filter)
                || v.snapshot.subscriptions.contains(&filter)
                || v.snapshot.pending.contains(&filter));
    content = content
        .child(stack().gap(px(space::XS)).children(palettes))
        .child(
            row()
                .items_end()
                .child(input(
                    &draft.rgb,
                    l("自定义颜色（HEX）", "Custom color (HEX)"),
                    false,
                    t,
                ))
                .child(
                    ColorPicker::new(&draft.picker)
                        .with_size(px(control::FORM))
                        .accessibility_label(l("选择自定义颜色", "Pick custom color")),
                ),
        );
    let actions = row().justify_end().child(
        crate::ui::regular_button(Button::new("mqtt-sub-save"))
            .with_variant(ButtonVariant::Primary)
            .label(if edit.is_some() {
                l("保存", "Save")
            } else {
                l("订阅", "Subscribe")
            })
            .disabled(invalid || (edit.is_none() && off))
            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                save(app, key, edit.as_deref(), draft_id, w, cx);
            })),
    );
    pop.child(
        stack()
            .gap(px(space::SM))
            .child(
                div()
                    .id("mqtt-sub-form-scroll")
                    .w(px(POPUP_WIDTH))
                    .max_h(px(control::FORM * 11.0))
                    .overflow_y_scroll()
                    .child(content),
            )
            .child(actions),
    )
    .into_any_element()
}
fn with_v5(
    app: &mut JanusApp,
    key: SessionKey,
    draft_id: gpui_kit::EntityId,
    w: &mut Window,
    cx: &mut Cx<'_>,
    modify: impl FnOnce(&mut V5Draft, &mut Window, &mut Cx<'_>),
) {
    if app.service.mqtt_version(key) != Some(MqttVersion::V5)
        || app.service.mqtt_connack(key).is_none()
    {
        return;
    }
    if let Some(v5) = view_mut(app, key, w)
        .and_then(|v| v.subscription_ui.draft.as_mut())
        .filter(|d| {
            d.edit.is_none() && d.owner == w.window_handle() && d.filter.entity_id() == draft_id
        })
        .and_then(|d| d.v5.as_mut())
    {
        modify(v5, w, cx);
        cx.notify();
    }
}

fn v5_controls(
    v5: &V5Draft,
    key: SessionKey,
    draft_id: gpui_kit::EntityId,
    en: bool,
    t: &Tokens,
    off: bool,
    cx: &mut Cx<'_>,
) -> Div {
    let l = |zh, eng| tr2(en, zh, eng);
    let toggle = crate::ui::regular_button(Button::new("mqtt5-options"))
        .ghost()
        .label(l("订阅选项", "Subscription options"))
        .toggled(v5.open)
        .disabled(off)
        .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
            with_v5(app, key, draft_id, w, cx, |d, _, _| d.open = !d.open);
        }));
    let mut section = stack().gap(px(space::XS)).child(toggle);
    if !v5.open {
        return section;
    }
    let toggles = row()
        .flex_wrap()
        .gap(px(space::XS))
        .child(
            Checkbox::new("mqtt5-no-local")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .checked(v5.no_local)
                .disabled(off)
                .label(l("不接收本地发布", "No Local"))
                .on_change(JanusApp::window_listener(cx, move |app, checked, w, cx| {
                    with_v5(app, key, draft_id, w, cx, |d, _, _| d.no_local = *checked);
                })),
        )
        .child(
            Checkbox::new("mqtt5-retain-as-published")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .checked(v5.retain_as_published)
                .disabled(off)
                .label(l("保留发布标记", "Retain as Published"))
                .on_change(JanusApp::window_listener(cx, move |app, checked, w, cx| {
                    with_v5(app, key, draft_id, w, cx, |d, _, _| {
                        d.retain_as_published = *checked
                    });
                })),
        );
    let retain = crate::pages::choice::select(
        "mqtt5-retain-handling",
        l("保留消息处理", "Retain Handling"),
        "",
        Some(v5.retain_handling),
        vec![
            (
                Mqtt5RetainHandling::Always,
                l("每次订阅", "Every subscription").into(),
            ),
            (
                Mqtt5RetainHandling::NewOnly,
                l("仅新订阅", "New subscriptions only").into(),
            ),
            (Mqtt5RetainHandling::Never, l("不发送", "Never send").into()),
        ],
        move |app, mode, w, cx| {
            app.with_session_window(w, cx, |app, w, cx| {
                with_v5(app, key, draft_id, w, cx, |d, _, _| {
                    d.retain_handling = mode
                });
            });
        },
        cx,
    );
    let name_label = l("名称", "Name");
    let value_label = l("值", "Value");
    let mut props = stack()
        .id("mqtt5-property-rows")
        .max_h(px(control::FORM * 3.0))
        .overflow_y_scroll();
    if !v5.properties.is_empty() {
        props = props.child(
            row()
                .child(div().flex_1().child(text(name_label, t.ink_muted)))
                .child(div().flex_1().child(text(value_label, t.ink_muted)))
                .child(div().w(px(control::FORM))),
        );
    }
    for (name, value) in &v5.properties {
        let row_id = name.entity_id();
        props = props.child(
            row()
                .min_w_0()
                .child(
                    div().flex_1().min_w_0().child(
                        profile_form::parameter_input(name)
                            .aria_label(name_label)
                            .disabled(off),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        profile_form::parameter_input(value)
                            .aria_label(value_label)
                            .disabled(off),
                    ),
                )
                .child(
                    Button::new(("mqtt5-remove-property", row_id))
                        .ghost()
                        .size(px(control::FORM))
                        .disabled(off)
                        .accessibility_label(l("移除属性", "Remove property"))
                        .tooltip(l("移除属性", "Remove property"))
                        .child(Icon::new(IconId::Close).size(px(control::INLINE_ICON)))
                        .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                            with_v5(app, key, draft_id, w, cx, |d, _, _| {
                                d.properties.retain(|(name, _)| name.entity_id() != row_id);
                            });
                        })),
                ),
        );
    }
    section = section
        .child(input(
            &v5.identifier,
            l("订阅标识符", "Subscription Identifier"),
            off,
            t,
        ))
        .child(toggles)
        .child(text(l("保留消息处理", "Retain Handling"), t.ink_muted))
        .child(retain)
        .child(
            row()
                .justify_between()
                .child(text(l("用户属性", "User Properties"), t.ink_muted))
                .child(
                    crate::ui::regular_button(Button::new("mqtt5-add-property"))
                        .ghost()
                        .label(l("添加属性", "Add property"))
                        .disabled(off || v5.properties.len() >= MAX_USER_PROPERTIES)
                        .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                            with_v5(app, key, draft_id, w, cx, |d, w, cx| {
                                if d.properties.len() < MAX_USER_PROPERTIES {
                                    d.properties
                                        .push((draft_input(w, cx, ""), draft_input(w, cx, "")));
                                }
                            });
                        })),
                ),
        )
        .child(props);
    section
}

#[test]
fn mqtt5_subscription_identifiers_are_bounded_decimal_integers() {
    assert_eq!(subscription_id(""), Some(None));
    assert_eq!(subscription_id("1"), Some(Some(1)));
    assert_eq!(subscription_id("268435455"), Some(Some(268_435_455)));
    for bad in [
        "0",
        "268435456",
        "+1",
        "1.0",
        "1x",
        " 1",
        "２",
        "4294967296",
    ] {
        assert_eq!(subscription_id(bad), None, "{bad}");
    }
}

fn rgb_color(color: u32) -> gpui_kit::Rgba {
    rgb(color)
}

fn save(
    app: &mut JanusApp,
    key: SessionKey,
    edit: Option<&str>,
    draft_id: gpui_kit::EntityId,
    w: &Window,
    cx: &mut Cx<'_>,
) {
    let Some(view) = view_mut(app, key, w) else {
        return;
    };
    let Some(draft) = view.subscription_ui.draft.as_ref().filter(|d| {
        d.edit.as_deref() == edit
            && d.owner == w.window_handle()
            && d.filter.entity_id() == draft_id
    }) else {
        return;
    };
    let custom = value(&draft.rgb, cx);
    let parsed = hex(&custom);
    if !custom.trim().is_empty() && parsed.is_none() {
        return;
    }
    let choice = parsed.map(Choice::Custom).or(draft.choice);
    let alias: String = value(&draft.alias, cx).trim().chars().take(128).collect();
    if let Some(filter) = edit {
        if !view
            .snapshot
            .subscriptions
            .iter()
            .any(|known| known == filter)
        {
            return;
        }
        if let Some(choice) = choice {
            view.subscription_colors.get_mut().set(filter, choice);
        }
        if alias.is_empty() {
            view.aliases.remove(filter);
        } else {
            view.aliases.insert(filter.to_owned(), alias);
        }
        view.subscription_ui.draft = None;
        cx.notify();
    } else {
        let v5 = match draft
            .v5
            .as_ref()
            .map(|draft5| draft5.options(draft.qos, cx))
        {
            Some(Some(options)) => Some(options),
            Some(None) => return,
            None => None,
        };
        let add = Submission {
            v5,
            filter: value(&draft.filter, cx),
            alias,
            choice,
            qos: draft.qos,
        };
        if app.change_mqtt_filter(key.session_id, key.epoch, None, Some(add), cx)
            && let Some(view) = view_mut(app, key, w)
        {
            view.subscription_ui.draft = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rail(
    s: &Session,
    v: &View,
    t: &Tokens,
    en: bool,
    off: bool,
    width: f32,
    owner: Option<gpui_kit::AnyWindowHandle>,
    cx: &mut Cx<'_>,
) -> Div {
    let l = |zh, eng| tr2(en, zh, eng);
    let key = s.network.as_ref().unwrap().key;
    let id = s.id;
    let mut items = stack()
        .id("mqtt-subs")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();
    for filter in &v.snapshot.subscriptions {
        let filter = filter.clone();
        let for_select = filter.clone();
        let for_remove = filter.clone();
        let pending = v.snapshot.pending_unsubscribes.contains(&filter);
        let active = v.topic.as_ref() == Some(&filter);
        let alias = v
            .aliases
            .get(&filter)
            .filter(|alias| *alias != &filter)
            .cloned();
        let color = v
            .subscription_colors
            .borrow()
            .color(&filter, dark(t))
            .unwrap_or(t.accent);
        let choose = Button::new(format!("mqtt-select-filter-{filter}"))
            .ghost()
            .flex_1()
            .min_w_0()
            .tooltip(filter.clone())
            .accessibility_label(filter.clone())
            .toggled(active)
            .h_auto()
            .min_h(px(control::COMFORTABLE))
            .py(px(space::XS))
            .child(
                stack()
                    .min_w_0()
                    .gap_0()
                    .child(text(filter.clone(), t.ink).truncate())
                    .child(
                        row()
                            .min_w_0()
                            .gap(px(space::XS))
                            .children(alias.map(|alias| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(text(alias, t.ink_muted).text_xs().truncate())
                            }))
                            .children(v.snapshot.granted_qos.get(&filter).map(|q| {
                                div().flex_shrink_0().child(
                                    text(format!("QoS {}", qos_number(*q)), t.ink_muted).text_xs(),
                                )
                            })),
                    ),
            )
            .on_click(JanusApp::window_listener(cx, move |a, _, w, cx| {
                if let Some(v) = view_mut(a, key, w) {
                    v.topic = Some(for_select.clone());
                    cx.notify();
                }
            }));
        let edit = Button::new(format!("mqtt-edit-color-{filter}"))
            .ghost()
            .size(px(control::TERMINAL))
            .tooltip(l("编辑颜色", "Edit color"))
            .accessibility_label(l("编辑颜色", "Edit color"))
            .child(
                Icon::new(IconId::Palette)
                    .size(px(control::INLINE_ICON))
                    .text_color(rgb(color)),
            );
        let remove = Button::new(format!("mqtt-unsubscribe-{filter}"))
            .ghost()
            .size(px(control::TERMINAL))
            .disabled(off || pending)
            .tooltip(if pending {
                l("等待确认", "Awaiting confirmation")
            } else {
                l("取消订阅", "Unsubscribe")
            })
            .accessibility_label(format!("{} {filter}", l("取消订阅", "Unsubscribe")))
            .child(
                Icon::new(if pending { IconId::Time } else { IconId::Close })
                    .size(px(control::INLINE_ICON)),
            )
            .on_click(JanusApp::window_listener(cx, move |a, _, w, cx| {
                if view_mut(a, key, w).is_none() {
                    return;
                }
                a.change_mqtt_filter(id, key.epoch, Some(&for_remove), None, cx);
            }));
        items = items.child(
            row()
                .min_w_0()
                .gap(px(space::XS))
                .rounded(crate::ui::design::corner::MD)
                .bg(rgb(crate::ui::mix_rgb(
                    t.surface,
                    color,
                    if active { 17 } else { 8 },
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(space::XS))
                        .self_stretch()
                        .bg(rgb(color)),
                )
                .child(choose)
                .child(popup(s, v, Some(filter), edit, t, en, off, owner, cx))
                .child(remove),
        );
    }
    stack()
        .w(px(width))
        .flex_shrink_0()
        .pr(px(space::SM))
        .border_r_1()
        .border_color(rgb(t.line))
        .child(new_button(s, v, t, en, off, owner, cx))
        .child(
            items.children(
                v.snapshot
                    .pending
                    .iter()
                    .map(|f| text(f.clone(), t.warn).truncate()),
            ),
        )
}

#[test]
fn custom_subscription_color_requires_six_hex_digits() {
    assert_eq!(hex("#22Aa65"), Some(0x22aa65));
    assert_eq!(hex("#xyz123"), None);
    assert_eq!(hex("2200"), None);
}

#[test]
fn requested_swatch_activates_only_after_broker_confirms_filter() {
    let mut view = View::default();
    let good = "sensor/+";
    let denied = "other/#";
    view.snapshot.pending = vec![good.into(), denied.into()];
    view.subscription_ui.pending.borrow_mut().extend([
        (good.to_owned(), Choice::Custom(0x22aa65)),
        (denied.to_owned(), Choice::Custom(0x112233)),
    ]);
    view.subscription_ui.sync(&view);
    assert_eq!(
        view.subscription_colors
            .borrow()
            .topic_color("sensor/0", Direction::Rx, false),
        None
    );
    view.snapshot.pending.clear();
    view.snapshot.subscriptions.push(good.into());
    view.subscription_ui.sync(&view);
    assert_eq!(
        view.subscription_colors
            .borrow()
            .topic_color("sensor/0", Direction::Rx, false),
        Some(0x22aa65)
    );
    assert_eq!(
        view.subscription_colors
            .borrow()
            .topic_color("other/0", Direction::Rx, false),
        None
    );
    assert!(view.subscription_ui.pending.borrow().is_empty());
    assert_eq!(
        view.subscription_colors
            .borrow()
            .topic_color("sensor/0", Direction::Tx, false),
        None
    );
}
