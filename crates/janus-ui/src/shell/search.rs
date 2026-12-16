//! The single title-bar input owns search. Only matching results float below it.
use super::*;
use crate::ui::{
    design::{control, shell, space},
    regular_input,
};
use gpui_kit::base::FocusTrapElement as _;

#[derive(Clone, Copy)]
struct SearchGeometry {
    left: f32,
    top: f32,
    width: f32,
}

impl SearchGeometry {
    fn centered(window_width: f32, caption_left: f32) -> Self {
        let caption_right = 2. * shell::CAPTION_QUICK_WIDTH + 3. * shell::CAPTION_BUTTON_WIDTH;
        let reserve = caption_left.max(caption_right) + space::SM;
        let width = (window_width - 2. * reserve).clamp(0., shell::SEARCH_DIALOG_WIDTH);
        Self {
            left: (window_width - width) / 2.,
            top: (shell::TITLE_ROW - control::FORM) / 2.,
            width,
        }
    }

    fn popup_top(self) -> f32 {
        self.top + control::FORM + space::XS
    }

    fn hits_input(self, position: gpui_kit::Point<gpui_kit::Pixels>) -> bool {
        let (x, y): (f32, f32) = (position.x.into(), position.y.into());
        (self.left..self.left + self.width).contains(&x)
            && (self.top..self.top + control::FORM).contains(&y)
    }
}

#[::core::prelude::v1::test]
fn search_centers_with_symmetric_caption_reservations_and_an_anchored_popup() {
    for width in [880., 1280.] {
        for caption in [56., 300.] {
            let search = SearchGeometry::centered(width, caption);
            assert_eq!(search.left + search.width / 2., width / 2.);
            assert!(search.left >= caption + space::SM);
            assert_eq!(search.popup_top() - search.top - control::FORM, space::XS);
            assert!(search.width > 0.);
        }
    }
}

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

    pub(crate) fn search_label(&self) -> &'static str {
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

    fn search_geometry(&self, window: &Window) -> SearchGeometry {
        let width = self.layout_probe.as_ref().map_or_else(
            || f32::from(window.viewport_size().width),
            |probe| probe.1.0,
        );
        let caption = crate::state::navigation::caption_width(self.rail.width(), self.rail.compact);
        SearchGeometry::centered(width, caption)
    }

    pub(crate) fn search_title_input(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let geometry = self.search_geometry(window);
        let locked = self.shell_locked();
        let label = self.search_label();
        div()
            .id("title-search")
            .absolute()
            .left(px(geometry.left))
            .top(px(geometry.top))
            .w(px(geometry.width))
            .h(px(control::FORM))
            .occlude()
            .aria_keyshortcuts("Control+K")
            .focus_trap("workspace-search", &self.input.search_dialog)
            .tab_stop(false)
            .capture_any_mouse_down(cx.listener(
                |this, e: &gpui_kit::MouseDownEvent, window, cx| {
                    if e.button == MouseButton::Left && !this.searching && !this.shell_locked() {
                        this.toggle_search(window, cx);
                    }
                },
            ))
            .capture_action(cx.listener(
                |this, action: &gpui_kit::base::input::Enter, window, cx| {
                    if this.searching
                        && !action.shift
                        && !action.secondary
                        && !this.search.read(cx).is_composing()
                    {
                        cx.stop_propagation();
                        this.confirm_search(window, cx);
                    }
                },
            ))
            .child(
                regular_input(&self.search)
                    .w_full()
                    .disabled(locked)
                    .aria_label(label)
                    .prefix(Icon::new(IconId::Search).size(px(control::INLINE_ICON))),
            )
    }

    pub(super) fn search_overlay(&self, t: ui::Tokens, window: &Window, cx: &Context<Self>) -> Div {
        use crate::state::layout::{Part, observed};
        let routes = self.matches(self.search.read(cx).value().as_ref());
        let geometry = self.search_geometry(window);
        observed(self.layout_probe.as_ref(), div(), 0, Part::SearchDialog)
            .absolute()
            .left(px(geometry.left))
            .top(px(geometry.popup_top()))
            .w(px(geometry.width))
            .child(
                div()
                    .id("search-dialog")
                    .aria_label(self.search_label())
                    .occlude()
                    .w_full()
                    .p(crate::ui::design::text_space::XS)
                    .rounded(px(FRAME_RADIUS))
                    .bg(rgb(t.overlay()))
                    .border_1()
                    .border_color(rgb(t.line))
                    .shadow_md()
                    .on_mouse_down_out(cx.listener(
                        move |this, e: &gpui_kit::MouseDownEvent, window, cx| {
                            if this.searching && !geometry.hits_input(e.position) {
                                this.toggle_search(window, cx);
                            }
                        },
                    ))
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
