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
        let caption_right = shell::MAIN_CAPTION_CONTROLS_WIDTH;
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
    for width in [shell::MIN_WINDOW_WIDTH, 880., 1280.] {
        for caption in [56., 300.] {
            let search = SearchGeometry::centered(width, caption);
            assert_eq!(search.left + search.width / 2., width / 2.);
            assert!(search.left >= caption + space::SM);
            // Help, language, and theme are separate quick actions.
            let right_controls = 3. * shell::CAPTION_QUICK_WIDTH + 3. * shell::CAPTION_BUTTON_WIDTH;
            assert!(width - search.left - search.width >= right_controls + space::SM);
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

    fn activate_search_result(
        &mut self,
        target: SearchTarget,
        stamp: Option<(u64, u64, u64, u64, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.searching || self.shell_locked() {
            return;
        }
        match target {
            SearchTarget::Page(route) => {
                self.goto(route);
                self.focus_tab(None, window, cx);
            }
            SearchTarget::Tab(route, id) => self.focus_search_tab(route, id, stamp, cx),
            SearchTarget::Tool(id) => {
                if self
                    .tabs_for_route(Route::Tools, self.language)
                    .items
                    .iter()
                    .any(|(tab, _)| *tab == id)
                {
                    self.focus_search_tab(Route::Tools, id, None, cx);
                    return;
                }
                let hardware = !self.is_mock();
                self.goto(Route::Tools);
                self.toolbox.open_search_tool(id, hardware, window, cx);
                self.input.tab.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn search_hits(&self, query: &str) -> Vec<SearchHit> {
        let language = self.language;
        let en = language == Language::English;
        let other = if en {
            Language::SimplifiedChinese
        } else {
            Language::English
        };
        let mut entries = Vec::new();
        let mut tool_tabs = std::collections::HashSet::new();
        let tools = pages::tools::Toolbox::search_catalog(!self.is_mock());
        for route in Route::ALL {
            entries.push(SearchHit {
                target: SearchTarget::Page(route),
                name: route.pinned(language),
                icon: route.icon(),
                stamp: None,
                aliases: vec![
                    route.key().into(),
                    route.title(language),
                    route.title(other),
                    route.pinned(other),
                ],
            });
            let primary = self.tabs_for_route(route, language);
            let alternate: std::collections::HashMap<_, _> = self
                .tabs_for_route(route, other)
                .items
                .into_iter()
                .collect();
            for (id, name) in primary.items {
                let mut hit = tab_search_hit(route, id, name, alternate.get(&id).cloned());
                if route == Route::Tools {
                    tool_tabs.insert(id);
                    hit.icon = self.toolbox.tab_icon(id);
                    if let Some(tool) = tools.iter().find(|tool| tool.id == id) {
                        hit.aliases.push(tool.alias.into());
                    }
                } else if route == Route::Plot {
                    if let Some(path) = self.plot_workspace.search_path(id) {
                        hit.aliases.push(path.to_string_lossy().into_owned());
                    }
                    hit.stamp = self.plot_workspace.search_live_stamp(id);
                }
                entries.push(hit);
            }
        }
        entries.extend(
            tools
                .into_iter()
                .filter(|tool| !tool_tabs.contains(&tool.id))
                .map(|tool| SearchHit {
                    target: SearchTarget::Tool(tool.id),
                    name: tool.names[usize::from(en)].clone(),
                    icon: tool.icon,
                    stamp: None,
                    aliases: vec![tool.alias.into(), tool.names[usize::from(!en)].clone()],
                }),
        );
        lookup(query, entries)
    }

    pub(crate) fn smoke_plot_search_hit(&self, tab: u64) -> bool {
        let Some((_, title)) = self
            .tabs_for_route(Route::Plot, self.language)
            .items
            .into_iter()
            .find(|(candidate, _)| *candidate == tab)
        else {
            return false;
        };
        self.search_hits(&title).into_iter().any(|hit| {
            hit.target == SearchTarget::Tab(Route::Plot, tab)
                && hit.stamp == self.plot_workspace.search_live_stamp(tab)
        })
    }

    pub(crate) fn smoke_search_for_tab(
        &mut self,
        route: Route,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, query) = self
            .tabs_for_route(route, self.language)
            .items
            .into_iter()
            .find(|(tab, _)| *tab == id)
            .expect("fixture tab exists");
        self.toggle_search(window, cx);
        self.search
            .update(cx, |input, cx| input.set_value(query.clone(), window, cx));
        self.input.search_cursor = self
            .search_hits(&query)
            .iter()
            .position(|hit| hit.target == SearchTarget::Tab(route, id))
            .expect("open tab is indexed");
        self.confirm_search(window, cx);
        assert!(!self.searching);
    }

    pub(crate) fn smoke_search_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous_route = self.route;
        let tool = pages::tools::Toolbox::search_catalog(!self.is_mock())
            .into_iter()
            .find(|tool| tool.alias == "hex")
            .unwrap();
        self.goto(Route::Tools);
        self.close_tab(tool.id);
        let before = self.tabs().items.len();
        self.goto(Route::Home);
        self.toggle_search(window, cx);
        self.search
            .update(cx, |input, cx| input.set_value("hex", window, cx));
        self.confirm_search(window, cx);
        assert_eq!(self.route, Route::Tools);
        assert_eq!(self.tabs().selected, Some(tool.id));
        assert_eq!(self.tabs().items.len(), before + 1);
        let hits = self.search_hits("hex");
        assert!(
            hits.iter()
                .any(|hit| hit.target == SearchTarget::Tab(Route::Tools, tool.id))
        );
        assert!(
            !hits
                .iter()
                .any(|hit| hit.target == SearchTarget::Tool(tool.id))
        );
        self.close_tab(tool.id);
        self.goto(previous_route);
    }

    pub(crate) fn confirm_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.search_hits(self.search.read(cx).value().as_ref());
        if let Some(hit) = results.get(self.input.search_cursor) {
            self.activate_search_result(hit.target, hit.stamp.clone(), window, cx);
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
        let count = self
            .search_hits(self.search.read(cx).value().as_ref())
            .len();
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
        let tokens = self.ui_tokens();
        let glass = self.preferences.glass_style(self.route, tokens);
        let selected = self.searching;
        div()
            .id("title-search")
            .absolute()
            .left(px(geometry.left))
            .top(px(geometry.top))
            .w(px(geometry.width))
            .h(px(control::FORM))
            .when(glass.enabled, |el| {
                glass
                    .style(el, tokens, crate::theme::glass::Layer::Input)
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if selected {
                        rgb(tokens.accent)
                    } else {
                        gpui_kit::rgba((tokens.control_border() << 8) | 160)
                    })
                    .children(glass.edge_layer(
                        tokens,
                        crate::theme::glass::Layer::Input,
                        px(8.),
                        0.85,
                    ))
            })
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
                    .when(glass.enabled, |input| {
                        input.appearance(false).bg(gpui_kit::rgba(0))
                    })
                    .disabled(locked)
                    .aria_label(label)
                    .prefix(Icon::new(IconId::Search).size(px(control::INLINE_ICON))),
            )
    }

    pub(super) fn search_overlay(&self, t: ui::Tokens, window: &Window, cx: &Context<Self>) -> Div {
        use crate::state::layout::{Part, observed};
        let hits = self.search_hits(self.search.read(cx).value().as_ref());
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
                    .when(true, |el| {
                        crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Dialog)
                    })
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
                                hits.is_empty()
                                    .then(|| div().h(px(shell::SEARCH_ROW_HEIGHT))),
                            )
                            .children(hits.into_iter().enumerate().map(|(i, hit)| {
                                let current = self.input.search_cursor == i;
                                let SearchHit {
                                    target,
                                    name,
                                    icon,
                                    stamp,
                                    ..
                                } = hit;
                                div()
                                    .id(target.element_id())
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
                                    .bg(crate::theme::glass::fill(
                                        t,
                                        if current { t.accent_soft } else { t.overlay() },
                                        if current {
                                            crate::theme::glass::Layer::Input
                                        } else {
                                            crate::theme::glass::Layer::Workspace
                                        },
                                    ))
                                    .text_color(rgb(if current { t.accent } else { t.ink }))
                                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                                    .child(Icon::new(icon).size(px(shell::CAPTION_ICON)))
                                    .child(div().flex_1().truncate().child(name))
                                    .children(current.then(|| {
                                        Icon::new(IconId::Right).size(px(control::INLINE_ICON))
                                    }))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.activate_search_result(
                                            target,
                                            stamp.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                            })),
                    ),
            )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchTarget {
    Page(Route),
    Tab(Route, u64),
    Tool(u64),
}

impl SearchTarget {
    fn element_id(self) -> String {
        match self {
            Self::Page(route) => format!("find-page-{}", route.key()),
            Self::Tab(route, id) => format!("find-tab-{}-{id}", route.key()),
            Self::Tool(id) => format!("find-tool-{id}"),
        }
    }
}

struct SearchHit {
    target: SearchTarget,
    name: String,
    icon: IconId,
    stamp: Option<(u64, u64, u64, u64, String)>,
    aliases: Vec<String>,
}

fn lookup(query: &str, mut entries: Vec<SearchHit>) -> Vec<SearchHit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return entries;
    }
    let score = |entry: &SearchHit| {
        std::iter::once(&entry.name)
            .chain(&entry.aliases)
            .map(|name| {
                let name = name.to_lowercase();
                if name == query {
                    0
                } else if name.starts_with(&query) {
                    1
                } else if name.contains(&query) {
                    2
                } else {
                    3
                }
            })
            .min()
            .unwrap_or(3)
    };
    entries.retain(|entry| score(entry) < 3);
    entries.sort_by_cached_key(score);
    entries
}

fn tab_search_hit(route: Route, id: u64, name: String, translated: Option<String>) -> SearchHit {
    SearchHit {
        target: SearchTarget::Tab(route, id),
        name,
        icon: route.icon(),
        stamp: None,
        aliases: translated.into_iter().collect(),
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::DeviceTab;

    #[::core::prelude::v1::test]
    fn search_finds_open_com9_not_just_uart_entry() {
        let ports = [
            DeviceTab {
                device_id: 9,
                port_name: "COM9".into(),
                connected: true,
            },
            DeviceTab {
                device_id: 19,
                port_name: "COM90".into(),
                connected: true,
            },
            DeviceTab {
                device_id: 10,
                port_name: "COM10".into(),
                connected: false,
            },
        ];
        let tabs = crate::live_uart::session_tabs(&ports, Some(9));
        let entries: Vec<_> = tabs
            .items
            .into_iter()
            .map(|(id, name)| tab_search_hit(Route::Uart, id, name, None))
            .collect();
        let matches = lookup(" cOm9 ", entries);
        assert_eq!(
            matches.iter().map(|e| e.target).collect::<Vec<_>>(),
            [
                SearchTarget::Tab(Route::Uart, 9),
                SearchTarget::Tab(Route::Uart, 19)
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn equal_titles_across_routes_have_distinct_action_ids() {
        let entries = [
            Route::Uart,
            Route::Ble,
            Route::Tcp,
            Route::Rtt,
            Route::Mqtt,
            Route::Protocols,
            Route::Plot,
            Route::Tools,
        ]
        .into_iter()
        .map(|route| tab_search_hit(route, 9, "shared".into(), Some("设备".into())))
        .collect();
        let hits = lookup("设备", entries);
        assert_eq!(hits.len(), 8);
        assert_eq!(
            hits.iter()
                .map(|e| e.target.element_id())
                .collect::<std::collections::HashSet<_>>()
                .len(),
            8
        );
    }
}
