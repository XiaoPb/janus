//! A workspace-scoped modal. The mounted page and its scroll owner stay
//! where they are; the rail, title controls and real tab strip remain targets.
use super::*;
use gpui_kit::{base::FocusTrapElement as _, component::input::Input};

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

    pub(super) fn search_overlay(&self, t: ui::Tokens, cx: &Context<Self>) -> Div {
        let routes = self.matches(self.search.read(cx).value().as_ref());
        let en = self.language == Language::English;
        let label = self.search_label();
        let empty = if en {
            "No matching pages"
        } else {
            "没有匹配的页面"
        };
        // The scrim is a sibling, not an ancestor: clicks inside the dialog
        // never dismiss it and clicks on the scrim never reach the page.
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(
                div()
                    .id("search-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x13243b66))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.searching {
                            this.toggle_search(window, cx);
                        }
                    })),
            )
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
                    .w(px(464.))
                    .max_w_full()
                    .max_h_full()
                    .p_3()
                    .gap_2()
                    .rounded(px(FRAME_RADIUS))
                    .bg(rgb(t.overlay()))
                    .border_1()
                    .border_color(rgb(t.line))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(Icon::new(IconId::Search).size(px(18.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.search).aria_label(label)),
                            )
                            .child(components::title_bar::action(
                                "search-close",
                                if en { "Close search" } else { "关闭搜索" }.into(),
                                IconId::Close,
                                false,
                                false,
                                t,
                                cx.listener(|this, _, window, cx| this.toggle_search(window, cx)),
                            )),
                    )
                    .child(
                        div()
                            .id("search-results")
                            .track_scroll(&self.input.search_list)
                            .min_h_0()
                            .overflow_y_scroll()
                            .max_h(px(9. * 34.))
                            .children(routes.is_empty().then(|| {
                                div()
                                    .p_4()
                                    .text_sm()
                                    .text_color(rgb(t.ink_muted))
                                    .child(empty)
                            }))
                            .children(routes.into_iter().enumerate().map(|(i, route)| {
                                let current = self.input.search_cursor == i;
                                let name = route.title(self.language);
                                div()
                                    .id(format!("find-{}", route.key()))
                                    .role(Role::Button)
                                    .aria_label(name.clone())
                                    .cursor_pointer()
                                    .w_full()
                                    .h(px(34.))
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .px_3()
                                    .text_sm()
                                    .rounded_md()
                                    .bg(rgb(if current { t.accent_soft } else { t.overlay() }))
                                    .text_color(rgb(if current { t.accent } else { t.ink }))
                                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                                    .child(Icon::new(route.icon()).size(px(17.)))
                                    .child(div().flex_1().truncate().child(name))
                                    .children(
                                        current.then(|| Icon::new(IconId::Right).size(px(16.))),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.activate_search_result(route, window, cx);
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(rgb(t.line))
                            .pt_2()
                            .text_xs()
                            .text_color(rgb(t.ink_muted))
                            .child(if en {
                                "↑ ↓  Select     Enter  Open     Esc  Close"
                            } else {
                                "↑ ↓  选择     Enter  打开     Esc  关闭"
                            }),
                    ),
            )
    }
}
