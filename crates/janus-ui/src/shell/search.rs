//! A window-centered dialog with a workspace scrim. The title and rail remain clickable.
use super::*;
use crate::ui::{
    design::{control, shell},
    regular_input,
};
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};

impl JanusApp {
    pub(crate) fn dismiss_search_for_navigation(&mut self) {
        self.searching = false;
        self.input.previous_focus = None;
    }

    pub(crate) fn activate_search_result(
        &mut self,
        route: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goto(route);
        self.input.tab.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn confirm_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.matches(self.search.read(cx).value().as_ref());
        if let Some(route) = results.get(self.input.search_cursor) {
            self.activate_search_result(*route, window, cx);
        }
    }

    pub(crate) fn reset_search_cursor(&mut self) {
        self.input.search_cursor = 0;
        self.input.search_list.scroll_to_item(0);
    }

    pub(super) fn search_key(
        &mut self,
        k: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Keep text, clipboard and composition keys with the actual editor.
        if self.search.read(cx).is_composing() {
            return false;
        }
        let key = k.key.as_str();
        if k.modifiers.control {
            // Don't let a close shortcut destroy a tab under the dialog.
            return key == "f4";
        }
        if k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        let backwards = match key {
            "up" | "down" if !k.modifiers.shift => key == "up",
            _ => return false,
        };
        let count = self.matches(self.search.read(cx).value().as_ref()).len();
        if count > 0 {
            let delta = if backwards { count - 1 } else { 1 };
            self.input.search_cursor = (self.input.search_cursor + delta) % count;
            self.input
                .search_list
                .scroll_to_item(self.input.search_cursor);
        }
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        true
    }

    pub(super) fn search_label(&self) -> &'static str {
        if self.language == Language::English {
            "Find module"
        } else {
            "搜索页面"
        }
    }

    pub(super) fn search_backdrop(&self, t: ui::Tokens, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("search-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.modal_scrim())
            .on_click(cx.listener(|this, _, window, cx| {
                if this.searching {
                    this.toggle_search(window, cx);
                }
            }))
    }

    pub(super) fn search_overlay(&self, t: ui::Tokens, cx: &Context<Self>) -> Div {
        use crate::state::layout::{Part, observed};
        let routes = self.matches(self.search.read(cx).value().as_ref());
        let en = self.language == Language::English;
        let label = self.search_label();
        // Only the dialog intercepts clicks at this level. The workspace scrim
        // dismisses search without taking over the title or sidebar hit targets.
        observed(self.layout_probe.as_ref(), div(), 0, Part::SearchDialog)
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(crate::ui::design::text_space::LG)
            .child(
                div()
                    .id("search-dialog")
                    .role(Role::Dialog)
                    .focus_trap("workspace-search", &self.input.search_dialog)
                    .tab_stop(false)
                    .capture_action(cx.listener(
                        |this, action: &gpui_kit::base::input::Enter, window, cx| {
                            if !this.searching
                                || action.shift
                                || action.secondary
                                || this.search.read(cx).is_composing()
                            {
                                return;
                            }
                            cx.stop_propagation();
                            this.confirm_search(window, cx);
                        },
                    ))
                    .aria_label(label)
                    .occlude()
                    .flex()
                    .flex_col()
                    .w(px(shell::SEARCH_DIALOG_WIDTH))
                    .max_w_full()
                    .max_h_full()
                    .p(crate::ui::design::text_space::MD)
                    .gap(crate::ui::design::text_space::SM)
                    .rounded(px(FRAME_RADIUS))
                    .bg(rgb(t.overlay()))
                    .border_1()
                    .border_color(rgb(t.line))
                    .shadow_md()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(crate::ui::design::text_space::SM)
                            .flex_shrink_0()
                            .child(Icon::new(IconId::Search).size(px(control::NAV_ICON)))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Styled::h(
                                        regular_input(&self.search),
                                        px(control::COMFORTABLE),
                                    )
                                    .aria_label(label),
                                ),
                            )
                            .child(
                                Button::new("search-close")
                                    .ghost()
                                    .h(px(control::COMFORTABLE))
                                    .w(px(control::COMFORTABLE))
                                    .accessibility_label(if en {
                                        "Close search"
                                    } else {
                                        "关闭搜索"
                                    })
                                    .child(Icon::new(IconId::Close).size(px(control::INLINE_ICON)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_search(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("search-results")
                            .track_scroll(&self.input.search_list)
                            .min_h_0()
                            .overflow_y_scroll()
                            .max_h(px(shell::SEARCH_VISIBLE_ROWS * shell::SEARCH_ROW_HEIGHT))
                            .children(
                                routes
                                    .is_empty()
                                    .then(|| div().h(px(shell::SEARCH_ROW_HEIGHT))),
                            )
                            .children(routes.into_iter().enumerate().map(|(i, route)| {
                                let current = self.input.search_cursor == i;
                                let name = route.title(self.language);
                                div()
                                    .id(format!("find-{}", route.key()))
                                    .role(Role::Button)
                                    .aria_label(name.clone())
                                    .cursor_pointer()
                                    .w_full()
                                    .h(px(shell::SEARCH_ROW_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .gap(crate::ui::design::text_space::MD)
                                    .px(crate::ui::design::text_space::MD)
                                    .text_sm()
                                    .rounded(crate::ui::design::corner::MD)
                                    .bg(rgb(if current { t.accent_soft } else { t.overlay() }))
                                    .text_color(rgb(if current { t.accent } else { t.ink }))
                                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                                    .child(Icon::new(route.icon()).size(px(shell::CAPTION_ICON)))
                                    .child(div().flex_1().truncate().child(name))
                                    .children(current.then(|| {
                                        Icon::new(IconId::Right).size(px(control::INLINE_ICON))
                                    }))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.activate_search_result(route, window, cx);
                                    }))
                            })),
                    ),
            )
    }
}
