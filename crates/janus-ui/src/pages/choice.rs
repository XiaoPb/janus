//! The page draft is authoritative. GPUI Kit owns the trigger, focus,
//! keyboard navigation, popup position/width, scrolling and dismissal.
//! https://gpui-kit.com/zh-CN/component/select/
use crate::{
    JanusApp,
    ui::design::{control, space},
};
use gpui_kit::{
    component::{
        IndexPath, Sizable,
        select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    },
    *,
};

#[derive(Clone, PartialEq, Eq)]
struct Item<T> {
    key: T,
    text: SharedString,
    disabled: bool,
}

impl<T: Clone + Eq> SelectItem for Item<T> {
    type Value = T;
    fn value(&self) -> &T {
        &self.key
    }
    fn title(&self) -> SharedString {
        self.text.clone()
    }
    fn disabled(&self) -> bool {
        self.disabled
    }
}

type Items<T> = SearchableVec<Item<T>>;
type Change<T> = Box<dyn Fn(T, &mut Window, &mut App)>;
struct Binding<T: Clone + Eq + 'static> {
    state: Entity<SelectState<Items<T>>>,
    items: Vec<Item<T>>,
    change: Option<Change<T>>,
    _subscription: Subscription,
}

#[derive(IntoElement)]
struct Field(BuildField);
type BuildField = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;
impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

const FIELD_HEIGHT: f32 = control::FORM;
const MENU_MAX_HEIGHT: f32 = 240.;
const FIELD_PREVIEW_WIDTH: f32 = 248.;

pub(crate) fn select<T: Clone + Eq + 'static>(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    placeholder: impl Into<SharedString>,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T, &mut Window, &mut Context<JanusApp>) + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    select_at_height(
        FIELD_HEIGHT,
        id,
        label,
        placeholder,
        selected,
        options,
        change,
        cx,
    )
}

/// A compact trigger with an independently sized menu for long option titles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_with_menu_width<T: Clone + Eq + 'static>(
    menu_width: f32,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    placeholder: impl Into<SharedString>,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T, &mut Window, &mut Context<JanusApp>) + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    let search = options.len() > 12;
    build_select(
        id,
        label,
        placeholder,
        selected,
        (
            options
                .into_iter()
                .map(|(key, title)| (key, title, false))
                .collect(),
            search,
            FIELD_HEIGHT,
            Some(menu_width),
        ),
        change,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn select_at_height<T: Clone + Eq + 'static>(
    height: f32,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    placeholder: impl Into<SharedString>,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T, &mut Window, &mut Context<JanusApp>) + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    let search = options.len() > 12;
    let options = options
        .into_iter()
        .map(|(value, text)| (value, text, false))
        .collect();
    build_select(
        id,
        label,
        placeholder,
        selected,
        (options, search, height, None),
        change,
        cx,
    )
}

/// A searchable closed list; text typed in the search box is never committed.
pub(crate) fn searchable_select<T: Clone + Eq + 'static>(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    placeholder: impl Into<SharedString>,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T, &mut Window, &mut Context<JanusApp>) + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    build_select(
        id,
        label,
        placeholder,
        selected,
        (
            options.into_iter().map(|(k, v)| (k, v, false)).collect(),
            true,
            FIELD_HEIGHT,
            None,
        ),
        change,
        cx,
    )
}

fn build_select<T: Clone + Eq + 'static>(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    placeholder: impl Into<SharedString>,
    selected: Option<T>,
    (options, search, height, menu_width): (Vec<(T, String, bool)>, bool, f32, Option<f32>),
    change: impl Fn(&mut JanusApp, T, &mut Window, &mut Context<JanusApp>) + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    let id = id.into();
    let label = label.into();
    let placeholder = placeholder.into();
    let view = cx.weak_entity();
    let glass_fill = crate::theme::glass::input_fill();
    let items: Vec<_> = options
        .into_iter()
        .map(|(key, text, disabled)| Item {
            key,
            text: text.into(),
            disabled,
        })
        .collect();
    div()
        .w_full()
        .min_w_0()
        .h(px(height))
        .child(Field(Box::new(move |window, cx| {
            let index = items
                .iter()
                .position(|i| Some(&i.key) == selected.as_ref())
                .map(IndexPath::new);
            let blocked = items.iter().all(|i| i.disabled);
            let binding = window.use_keyed_state(
                format!("janus-select:{}:{id}", std::any::type_name::<T>()),
                cx,
                |window, cx: &mut Context<Binding<T>>| {
                    let state = cx.new(|cx| {
                        SelectState::new(Items::new(items.clone()), index, window, cx)
                            .searchable(search)
                    });
                    let subscription = cx.subscribe_in(
                        &state,
                        window,
                        |this, _, event: &SelectEvent<Items<T>>, window, cx| {
                            if let SelectEvent::Confirm(Some(key)) = event
                                && this.items.iter().any(|i| i.key == *key && !i.disabled)
                                && let Some(change) = &this.change
                            {
                                change(key.clone(), window, cx);
                            }
                        },
                    );
                    Binding {
                        state,
                        items: items.clone(),
                        change: None,
                        _subscription: subscription,
                    }
                },
            );
            let state = binding.update(cx, |binding, cx| {
                // Do not reset keyboard hover, search or scroll on ordinary repaints.
                if binding.items != items {
                    binding.state.update(cx, |state, cx| {
                        state.set_items(Items::new(items.clone()), window, cx)
                    });
                    binding.items = items;
                }
                let expected = index.map(|i| &binding.items[i.row].key);
                if binding.state.read(cx).selected_value() != expected {
                    binding
                        .state
                        .update(cx, |state, cx| state.set_selected_index(index, window, cx));
                }
                // Always use the current render's version guard and destination.
                binding.change = Some(Box::new(move |key, window, cx| {
                    if Some(&key) != selected.as_ref() {
                        let _ = view.update(cx, |app, cx| {
                            change(app, key, window, cx);
                            cx.notify();
                        });
                    }
                }));
                binding.state.clone()
            });
            crate::state::keyboard_smoke::select_trigger(&id, &state, cx);
            let trigger = Select::new(&state);
            let trigger = if height < FIELD_HEIGHT {
                trigger.small()
            } else {
                trigger
            };
            let trigger = crate::ui::select_surface(trigger, glass_fill);
            let trigger = if let Some(width) = menu_width {
                trigger.menu_width(px(width))
            } else {
                trigger
            };
            trigger
                .id(id)
                .placeholder(placeholder)
                .search_placeholder("")
                .empty(|_, _| div())
                .accessibility_label(label)
                .disabled(blocked)
                .menu_max_h(px(MENU_MAX_HEIGHT))
                .h(px(height))
                .w_full()
                .into_any_element()
        })))
}

pub(super) fn choice<T: Copy + Eq + 'static>(
    id: &'static str,
    label: &'static str,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T) + Copy + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    choice_with_placeholder(id, label, "", selected, options, change, cx)
}

pub(super) fn choice_with_placeholder<T: Copy + Eq + 'static>(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T) + Copy + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
        .child(label)
        .child(
            div()
                .w(px(FIELD_PREVIEW_WIDTH))
                .max_w_full()
                .min_w_0()
                .child(select(
                    id,
                    label,
                    placeholder,
                    selected,
                    options,
                    move |app, value, _, _| change(app, value),
                    cx,
                )),
        )
}
