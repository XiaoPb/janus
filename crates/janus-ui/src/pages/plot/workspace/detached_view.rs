//! Native window chrome around the same interactive plot page as the main TAB.
use super::*;
use gpui_kit::{Render, WeakEntity};

pub(super) struct DetachedView {
    owner: WeakEntity<JanusApp>,
    tab: usize,
}

impl DetachedView {
    pub(super) fn new(
        owner: WeakEntity<JanusApp>,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(entity) = owner.upgrade() {
            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            cx.observe_release_in(&entity, window, |_, _, window, _| window.remove_window())
                .detach();
        }
        Self { owner, tab }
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
                pane::apply(app, window, cx, |app, _, cx| {
                    let t = app
                        .preferences
                        .appearance_for(crate::Route::Plot)
                        .appearance_tokens(Tokens::for_theme(app.theme));
                    let en = app.language == janus_services::Language::English;
                    div()
                        .id("detached-plot")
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
                        .child(app.preferences.workspace_body(
                            crate::Route::Plot,
                            false,
                            t,
                            app.render_plot_page(t, cx),
                        ))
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
