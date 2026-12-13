//! Stateless adapter: the page's draft remains the only selection model.
//! The kit owns the popup, focus, keyboard navigation, scrolling and dismissal.
use crate::{
    JanusApp,
    components::app_icon::{Icon, IconId},
};
use gpui_kit::{
    component::{
        button::Button,
        menu::{DropdownMenu, PopupMenuItem},
    },
    *,
};

pub(super) fn choice<T: Copy + Eq + 'static>(
    id: &'static str,
    label: &'static str,
    selected: Option<T>,
    options: Vec<(T, String)>,
    change: impl Fn(&mut JanusApp, T) + Copy + 'static,
    cx: &mut Context<JanusApp>,
) -> Div {
    choice_with_placeholder(id, label, "…", selected, options, change, cx)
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
    let value = options
        .iter()
        .find(|(k, _)| Some(*k) == selected)
        .map(|(_, v)| v.as_str())
        .unwrap_or(placeholder);
    let view = cx.entity().downgrade();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(label)
        .child(
            crate::state::keyboard_smoke::trigger(Button::new(id), id, cx)
                .outline()
                .accessibility_label(format!("{label}: {value}"))
                .label(value.to_owned())
                .child(Icon::new(IconId::Expand).size(px(14.)))
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    menu = menu.max_h(px(216.)).scrollable(true);
                    for (key, text) in &options {
                        let key = *key;
                        let view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(text.clone())
                                .checked(Some(key) == selected)
                                .on_click(move |_, _, cx| {
                                    if Some(key) != selected {
                                        let _ = view.update(cx, |app, cx| {
                                            change(app, key);
                                            cx.notify();
                                        });
                                    }
                                }),
                        );
                    }
                    menu
                }),
        )
}
