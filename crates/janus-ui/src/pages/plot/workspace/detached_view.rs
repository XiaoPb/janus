//! Window chrome around the same interactive plot page as the main TAB.
use super::*;
use crate::components::title_bar::render_child;
use gpui_kit::{Render, WeakEntity};

pub(super) struct DetachedView {
    owner: WeakEntity<JanusApp>,
    tab: usize,
    native_title: SharedString,
}

impl DetachedView {
    pub(super) fn new(
        owner: WeakEntity<JanusApp>,
        tab: usize,
        native_title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(entity) = owner.upgrade() {
            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            cx.observe_release_in(&entity, window, |_, _, window, _| window.remove_window())
                .detach();
        }
        Self {
            owner,
            tab,
            native_title,
        }
    }
}

impl Render for DetachedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab;
        self.owner
            .update(cx, |app, cx| {
                let id = window.window_handle().window_id();
                if !app.plot_workspace.dock.panes.contains_key(&id) {
                    let mut plot = PlotWorkspace::new_pane(window, cx, app.is_mock());
                    plot.active = tab;
                    plot.detached = true;
                    plot.last_document = app.plot_workspace.pane.last_document;
                    app.plot_workspace
                        .dock
                        .panes
                        .insert(id, pane::Slot { pane: plot });
                }
                pane::apply(app, window, cx, |app, window, cx| {
                    let t = app
                        .preferences
                        .appearance_for(crate::Route::Plot)
                        .appearance_tokens(Tokens::for_theme(app.theme));
                    let en = app.language == janus_services::Language::English;
                    let title: SharedString = app.plot_workspace.tab_title(tab, en).into();
                    if self.native_title != title {
                        window.set_window_title(&title);
                        self.native_title = title.clone();
                    }
                    let glass = app.preferences.glass_style_at(
                        crate::Route::Plot,
                        t,
                        app.preferences
                            .appearance_for(crate::Route::Plot)
                            .tinted_shell(t),
                        [t.status_surface(); 2],
                    );
                    glass.retire_disabled(window);
                    div()
                        .id("detached-plot")
                        .when(glass.enabled, |el| el.relative())
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(t.status_surface()))
                        .text_color(rgb(t.ink))
                        .font_family(
                            app.preferences
                                .interface_family(crate::Route::Plot)
                                .to_owned(),
                        )
                        .text_size(px(app.visual_font_size() as f32))
                        .children(glass.wallpaper())
                        .child(render_child(app, title, t, window, cx))
                        .child(
                            app.preferences
                                .workspace_body(
                                    crate::Route::Plot,
                                    false,
                                    &glass,
                                    t,
                                    glass
                                        .with_parent(t, crate::theme::glass::Layer::Workspace)
                                        .scope(t, crate::Route::Plot as usize, || {
                                            app.render_plot_page(t, cx)
                                        }),
                                )
                                .when(glass.enabled, |el| {
                                    el.bg(glass.fill(t, crate::theme::glass::Layer::Workspace))
                                }),
                        )
                        .child(
                            div()
                                .id("session-status")
                                .role(gpui_kit::Role::Status)
                                .h(px(crate::ui::design::shell::STATUS_HEIGHT))
                                .w_full()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .px(crate::ui::design::text_space::MD)
                                .text_xs()
                                .border_t_1()
                                .border_color(rgb(t.line))
                                .text_color(rgb(t.ink_muted))
                                .truncate()
                                .child(app.plot_workspace.tab_status(en)),
                        )
                        .into_any_element()
                })
                .unwrap_or_else(|| div().into_any_element())
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}
