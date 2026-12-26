//! Offline help, shared by About and the Lua editor without docking a workspace tab.
mod catalog;

use std::collections::HashMap;

use gpui_kit::{
    Anchor, AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Context, Entity, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement as _, Render, ScrollHandle, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, WeakEntity,
    Window, WindowBounds, WindowOptions,
    component::{
        Disableable as _,
        button::{Button, ButtonVariants as _},
        input::{InputEvent, InputState},
        popover::Popover,
        text::{MarkdownExtensions, TextView, TextViewState},
        tree::{Tree, TreeEvent, TreeItem, TreeState},
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::{
    JanusApp,
    components::{
        app_icon::{Icon, IconId},
        title_bar::{child_window_options, configure_child_window, render_child},
    },
    ui::{
        Tokens,
        design::{control, space},
        grid::{Columns, Grid},
        regular_button,
    },
};
use catalog::{Destination, catalog};

const WIDTH: f32 = control::FORM * 32.;
const HEIGHT: f32 = control::FORM * 21.;
const MIN_WIDTH: f32 = control::FORM * 15.;
const MIN_HEIGHT: f32 = control::FORM * 10.;
const POPUP_HEIGHT: f32 = control::FORM * 6.;
const POPUP_WIDTH: f32 = control::FORM * 8.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpLayout {
    Three,
    Two,
    Reader,
}

fn help_layout(width: f32, page_has_anchors: bool) -> (HelpLayout, Grid) {
    let grid = Grid::new(width - space::LG * 2., Columns::Twelve);
    let form = control::FORM;
    let layout =
        if page_has_anchors && grid.fits(&[(3, form * 6.), (7, form * 15.), (2, form * 4.)]) {
            HelpLayout::Three
        } else if grid.fits(&[(3, form * 5.), (9, form * 14.)]) {
            HelpLayout::Two
        } else {
            HelpLayout::Reader
        };
    (layout, grid)
}

fn tree_items(
    book: &catalog::Catalog,
    en: bool,
    expanded: &HashMap<String, bool>,
) -> Vec<TreeItem> {
    fn group(
        module: &catalog::Module,
        en: bool,
        expanded: &HashMap<String, bool>,
        depth: usize,
    ) -> TreeItem {
        TreeItem::new(module.id.clone(), module.titles.get(en).to_owned())
            .children(
                module
                    .sections
                    .iter()
                    .map(|p| TreeItem::new(p.id.clone(), p.titles.get(en).to_owned()))
                    .chain(
                        module
                            .modules
                            .iter()
                            .map(|m| group(m, en, expanded, depth + 1)),
                    ),
            )
            .expanded(expanded.get(&module.id).copied().unwrap_or(depth < 2))
    }
    std::iter::once(TreeItem::new(
        book.home.id.clone(),
        book.home.titles.get(en).to_owned(),
    ))
    .chain(book.modules.iter().map(|m| group(m, en, expanded, 0)))
    .collect()
}

#[derive(Default)]
pub(crate) struct HelpWindow {
    handle: Option<(AnyWindowHandle, WeakEntity<HelpView>)>,
    opening: Option<Destination>,
}

impl JanusApp {
    pub(crate) fn open_help(&mut self, page: &str, parent: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = catalog() else { return };
        if data.page(page).is_none() {
            return;
        }
        let dest = Destination::page(page);
        if let Some((handle, view)) = self.help_window.handle.take()
            && handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.clear_query(window, cx);
                        view.nav_open = false;
                        view.contents_open = false;
                        cx.notify();
                        view.go(dest.clone(), cx);
                        window.activate_window();
                    })
                })
                .is_ok_and(|result| result.is_ok())
        {
            self.help_window.handle = Some((handle, view));
            return;
        }
        if self.help_window.opening.is_some() {
            self.help_window.opening = Some(dest);
            return;
        }
        self.help_window.opening = Some(dest.clone());
        let owner = cx.weak_entity();
        let visible = self.layout_probe.is_none();
        let en = crate::locale_id(self.language) == "en";
        let tokens = self.ui_tokens();
        let requested = size(px(WIDTH), px(HEIGHT));
        let bounds = Bounds::centered(parent.display(cx).map(|d| d.id()), requested, cx);
        let opening = gpui_kit::open_window(
            WindowOptions {
                show: visible,
                focus: visible,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
                ..child_window_options(help_window_title(en).into())
            },
            cx,
            move |window, cx| {
                configure_child_window(window);
                cx.new(|cx| HelpView::new(owner, dest, en, tokens, window, cx))
            },
        );
        cx.spawn(async move |owner, cx| {
            let opened = opening
                .await
                .ok()
                .map(|(handle, view)| (handle, view.downgrade()));
            let update = owner.update(cx, |app, cx| {
                let target = app.help_window.opening.take();
                if let Some((handle, view)) = &opened
                    && handle
                        .update(cx, |_, _, cx| {
                            view.update(cx, |view, cx| {
                                if let Some(target) = target {
                                    view.go(target, cx);
                                }
                            })
                        })
                        .is_ok_and(|result| result.is_ok())
                {
                    app.help_window.handle = Some((*handle, view.clone()));
                }
            });
            if update.is_err()
                && let Some((handle, _)) = opened
            {
                cx.update(|cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
        })
        .detach();
    }
}

struct HelpView {
    owner: WeakEntity<JanusApp>,
    en: bool,
    app_en: bool,
    tokens: Tokens,
    nav: Destination,
    back: Vec<Destination>,
    forward: Vec<Destination>,
    input: Entity<InputState>,
    body: Entity<TextViewState>,
    pending: Option<String>,
    article_scroll: ScrollHandle,
    current_result: usize,
    focus: FocusHandle,
    tree: Entity<TreeState>,
    expanded: HashMap<String, bool>,
    nav_open: bool,
    contents_open: bool,
    _subscriptions: Vec<Subscription>,
    body_watch: Option<Subscription>,
}

fn word(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

fn help_window_title(en: bool) -> &'static str {
    word(en, "Janus 帮助", "Janus Help")
}

impl HelpView {
    fn new(
        owner: WeakEntity<JanusApp>,
        nav: Destination,
        en: bool,
        tokens: Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder(word(en, "搜索帮助", "Search help")));
        let mut subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.current_result = 0;
                        cx.notify();
                    }
                }),
            ];
        if let Some(app) = owner.upgrade() {
            subscriptions.push(cx.observe_in(&app, window, |this, owner, window, cx| {
                let app = owner.read(cx);
                let en = crate::locale_id(app.language) == "en";
                let tokens = app.ui_tokens();
                if this.tokens != tokens {
                    this.tokens = tokens;
                    cx.notify();
                }
                if this.app_en != en {
                    this.app_en = en;
                    window.set_window_title(help_window_title(en));
                    this.language(en, window, cx);
                    // The chrome can change while the article is already in that locale.
                    cx.notify();
                }
            }));
            subscriptions.push(cx.observe_release_in(&app, window, |_, _, window, _| {
                window.remove_window();
            }));
        }
        subscriptions.push(cx.observe_window_bounds(window, |this, _, cx| {
            if this.nav_open || this.contents_open {
                this.nav_open = false;
                this.contents_open = false;
                cx.notify();
            }
        }));
        let expanded = HashMap::new();
        let items = catalog().map_or_else(Vec::new, |book| tree_items(book, en, &expanded));
        let tree = cx.new(|cx| TreeState::new(cx).items(items));
        subscriptions.push(cx.subscribe(&tree, |this, _, event, _| {
            let (id, expanded) = match event {
                TreeEvent::Expanded(id) => (id, true),
                TreeEvent::Collapsed(id) => (id, false),
            };
            this.expanded.insert(id.to_string(), expanded);
        }));
        let body = cx.new(|cx| TextViewState::markdown("", cx));
        let mut view = Self {
            owner,
            en,
            app_en: en,
            tokens,
            nav,
            back: Vec::new(),
            forward: Vec::new(),
            input,
            body,
            pending: None,
            article_scroll: ScrollHandle::new(),
            current_result: 0,
            focus: cx.focus_handle(),
            tree,
            expanded,
            nav_open: false,
            contents_open: false,
            _subscriptions: subscriptions,
            body_watch: None,
        };
        view.reload(cx);
        view.select_tree(cx);
        window.focus(&view.focus, cx);
        view
    }

    fn language(&mut self, en: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.en == en {
            return;
        }
        self.en = en;
        self.input.update(cx, |input, cx| {
            input.set_placeholder(word(en, "搜索帮助", "Search help"), window, cx);
        });
        self.current_result = 0;
        let items = catalog().map_or_else(Vec::new, |book| tree_items(book, en, &self.expanded));
        self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        self.select_tree(cx);
        self.reload(cx);
    }

    fn select_tree(&self, cx: &mut Context<Self>) {
        let id = SharedString::from(self.nav.page.clone());
        self.tree.update(cx, |tree, cx| {
            tree.reveal_item(&id, ScrollStrategy::Nearest, cx);
            tree.set_selected_index(tree.index_of(&id), cx);
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(page) = catalog().and_then(|book| book.page(&self.nav.page)) else {
            return;
        };
        self.pending = self
            .nav
            .anchor
            .as_ref()
            .and_then(|id| page.heading(id, self.en))
            .map(str::to_owned);
        let text = page.reader_text(self.en);
        // Fresh entities keep late parses from previous pages/languages from scrolling this page.
        self.article_scroll = ScrollHandle::new();
        self.body = cx.new(|cx| TextViewState::markdown(&text, cx));
        self.body_watch = Some(cx.observe(&self.body, |this, _, cx| this.reveal(cx)));
        self.reveal(cx);
        cx.notify();
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(heading) = self.pending.as_deref() else {
            return;
        };
        let rendered = self.body.read(cx).rendered_text();
        if let Some(index) = heading_offset(rendered.as_str(), heading) {
            self.pending.take();
            self.body.update(cx, |body, cx| {
                let _ = body.reveal_range(index..index, cx);
            });
        }
    }

    fn go(&mut self, to: Destination, cx: &mut Context<Self>) {
        if self.nav == to {
            return;
        }
        let page_changed = self.nav.page != to.page;
        self.back.push(std::mem::replace(&mut self.nav, to));
        if self.back.len() > 64 {
            self.back.remove(0);
        }
        self.forward.clear();
        if page_changed {
            self.select_tree(cx);
        }
        self.reload(cx);
    }

    fn history(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        if let Some(dest) = from.pop() {
            to.push(std::mem::replace(&mut self.nav, dest));
            self.select_tree(cx);
            self.reload(cx);
        }
    }

    fn clear_query(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn results(&self, cx: &mut Context<Self>) -> Vec<Destination> {
        let query = self.input.read(cx).value();
        catalog().map_or_else(Vec::new, |c| c.results(&query, self.en))
    }

    fn result_rows(
        &self,
        book: &catalog::Catalog,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let list = div()
            .id("help-search-results")
            .flex()
            .min_h_0()
            .w_full()
            .gap(px(space::XS))
            .when(horizontal, |d| d.overflow_x_scroll())
            .when(!horizontal, |d| d.h_full().flex_col().overflow_y_scroll());
        self.results(cx)
            .into_iter()
            .enumerate()
            .fold(list, |rows, (i, dest)| {
                let title = book
                    .page(&dest.page)
                    .map(|p| {
                        dest.anchor
                            .as_ref()
                            .and_then(|a| p.heading(a, self.en))
                            .unwrap_or_else(|| p.titles.get(self.en))
                    })
                    .unwrap_or_default();
                rows.child(
                    nav_button(
                        format!("help-result-{i}"),
                        title.into(),
                        i == self.current_result,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go(dest.clone(), cx);
                        this.clear_query(window, cx);
                    })),
                )
            })
    }

    fn tree_rows(
        tree: &Entity<TreeState>,
        current: String,
        owner: WeakEntity<Self>,
        popup: bool,
    ) -> impl IntoElement {
        let keyboard = owner.clone();
        let tree_for_key = tree.clone();
        div()
            .id("help-tree-container")
            .size_full()
            .capture_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "enter" {
                    return;
                }
                let Some(id) = tree_for_key
                    .read(cx)
                    .selected_item()
                    .map(|item| item.id.clone())
                else {
                    return;
                };
                if catalog().is_some_and(|book| book.page(&id).is_some()) {
                    let _ = keyboard.update(cx, |this, cx| this.open_tree_page(&id, popup, cx));
                    cx.stop_propagation();
                }
            })
            .child(Tree::new(tree, move |_, entry, selected, _, cx| {
                let item = entry.item();
                let id = item.id.clone();
                let is_folder = entry.is_folder();
                let icon = if entry.is_expanded() {
                    IconId::Expand
                } else {
                    IconId::Right
                };
                let label = if !is_folder && id.starts_with("lua.") {
                    item.label
                        .strip_prefix("Lua ")
                        .unwrap_or(item.label.as_ref())
                } else {
                    item.label.as_ref()
                };
                let indent = space::SM * entry.depth() as f32;
                let weak = owner.clone();
                let active = !is_folder && id.as_ref() == current;
                let row = crate::ui::list_style::native_item(id.clone(), selected, cx)
                    .accessibility_label(item.label.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .pl(px(indent))
                            .gap(px(space::XS))
                            .child(
                                div()
                                    .w(px(control::INLINE_ICON))
                                    .flex_none()
                                    .when(is_folder, |d| {
                                        d.child(Icon::new(icon).size(px(control::INLINE_ICON)))
                                    }),
                            )
                            .child(div().min_w_0().flex_1().truncate().child(label.to_owned()))
                            .when(active, |row| {
                                row.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            }),
                    );
                if is_folder {
                    row
                } else {
                    row.on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| this.open_tree_page(&id, popup, cx));
                    })
                }
            }))
    }

    fn open_tree_page(&mut self, id: &str, popup: bool, cx: &mut Context<Self>) {
        self.go(Destination::page(id), cx);
        if popup {
            self.nav_open = false;
            cx.notify();
        }
    }

    fn change_anchor(&mut self, target: &Destination, cx: &mut Context<Self>) {
        self.contents_open = false;
        if self.nav == *target {
            self.pending = catalog()
                .and_then(|c| c.page(&target.page))
                .and_then(|p| p.heading(target.anchor.as_deref().unwrap_or_default(), self.en))
                .map(str::to_owned);
            self.reveal(cx);
            cx.notify();
        } else {
            self.go(target.clone(), cx);
        }
    }

    fn contents(
        page: &catalog::Page,
        en: bool,
        selected: &Destination,
        tokens: Tokens,
        owner: WeakEntity<Self>,
    ) -> impl IntoElement {
        let mut rows = div()
            .id("help-contents")
            .h_full()
            .min_h_0()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(space::XS))
            .overflow_y_scroll();
        for anchor in &page.anchors {
            let target = Destination {
                page: page.id.clone(),
                anchor: Some(anchor.id.clone()),
            };
            let heading = anchor.headings.get(en).to_owned();
            let active = target == *selected;
            let weak = owner.clone();
            rows = rows.child(
                gpui_kit::component::list::ListItem::new(format!("heading-{}", anchor.id))
                    .rounded(crate::ui::design::corner::LG)
                    .child(crate::ui::list_style::native_mark(active))
                    .selected(active)
                    .accessibility_label(heading.clone())
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_sm()
                            .whitespace_normal()
                            .text_color(rgb(if active { tokens.accent } else { tokens.ink }))
                            .child(heading),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| this.change_anchor(&target, cx));
                    }),
            );
        }
        rows
    }

    fn keys(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "f" && (k.modifiers.control || k.modifiers.platform) && !k.modifiers.alt {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            cx.stop_propagation();
            return;
        }
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let results = self.results(cx);
        match k.key.as_str() {
            "escape" => {
                self.clear_query(window, cx);
                window.focus(&self.focus, cx);
            }
            "down" if !results.is_empty() => {
                self.current_result = (self.current_result + 1) % results.len();
            }
            "up" if !results.is_empty() => {
                self.current_result = (self.current_result + results.len() - 1) % results.len();
            }
            "enter" if !results.is_empty() => {
                self.go(
                    results[self.current_result.min(results.len() - 1)].clone(),
                    cx,
                );
                self.clear_query(window, cx);
                window.focus(&self.focus, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

fn heading_scroll_offset(
    current: gpui_kit::Pixels,
    heading: gpui_kit::Pixels,
    top: gpui_kit::Pixels,
    max: gpui_kit::Pixels,
) -> gpui_kit::Pixels {
    (current + top - heading).clamp(-max, px(0.))
}
fn heading_offset(text: &str, heading: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim() == heading {
            return Some(offset + line.len() - line.trim_start().len());
        }
        offset += line.len();
    }
    None
}

fn nav_button(id: String, label: String, selected: bool) -> Button {
    let btn = regular_button(Button::new(id)).label(label);
    if selected { btn.primary() } else { btn.ghost() }
}

impl Render for HelpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let en = self.en;
        let tokens = self.tokens;
        let Some(book) = catalog() else {
            return div().id("janus-help-window");
        };
        let page = book.page(&self.nav.page).unwrap_or(&book.home);
        let current = page.id.clone();
        let (layout, grid) = help_layout(
            f32::from(window.viewport_size().width),
            !page.anchors.is_empty(),
        );
        let glass = self
            .owner
            .read_with(cx, |app, _| {
                app.preferences.glass_style_at(
                    crate::Route::Settings,
                    tokens,
                    [tokens.status_surface(); 2],
                )
            })
            .unwrap_or_default();
        let toolbar_button =
            |id: &'static str| glass.scope(tokens, 0, || regular_button(Button::new(id)));
        let search = glass.scope(tokens, 0, || crate::ui::regular_input(&self.input));
        let back = toolbar_button("help-back")
            .label(word(en, "返回", "Back"))
            .ghost()
            .disabled(self.back.is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.history(true, cx)));
        let forward = toolbar_button("help-forward")
            .label(word(en, "前进", "Forward"))
            .ghost()
            .disabled(self.forward.is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.history(false, cx)));
        let owner = cx.weak_entity();
        let show_nav = layout != HelpLayout::Reader;
        let show_contents = layout == HelpLayout::Three;
        let search_open = !self.input.read(cx).value().trim().is_empty();
        let mut toolbar = div()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .child(back)
            .child(forward)
            .child(div().flex_1().min_w_0().child(search));
        if !show_nav {
            let tree = self.tree.clone();
            let popup_owner = owner.clone();
            let nav_target = current.clone();
            let state_owner = owner.clone();
            toolbar = toolbar.child(
                Popover::new("help-navigation-popup")
                    .anchor(Anchor::TopRight)
                    .open(self.nav_open)
                    .on_open_change(move |open, window, cx| {
                        let _ = state_owner.update(cx, |this, cx| {
                            this.nav_open = *open;
                            if *open {
                                this.contents_open = false;
                                let state = this.tree.clone();
                                window.defer(cx, move |window, cx| {
                                    state.update(cx, |tree, cx| tree.focus(window, cx));
                                });
                            }
                            cx.notify();
                        });
                    })
                    .trigger(
                        toolbar_button("help-navigation-trigger")
                            .label(word(en, "导航", "Navigation"))
                            .ghost(),
                    )
                    .content(move |_, _, _| {
                        div()
                            .w(px(POPUP_WIDTH))
                            .h(px(POPUP_HEIGHT))
                            .child(Self::tree_rows(
                                &tree,
                                nav_target.clone(),
                                popup_owner.clone(),
                                true,
                            ))
                    }),
            );
        }
        if !show_contents && !page.anchors.is_empty() {
            let popup_owner = owner.clone();
            let state_owner = owner.clone();
            let selected = self.nav.clone();
            toolbar = toolbar.child(
                Popover::new("help-contents-popup")
                    .anchor(Anchor::TopRight)
                    .open(self.contents_open)
                    .on_open_change(move |open, _, cx| {
                        let _ = state_owner.update(cx, |this, cx| {
                            this.contents_open = *open;
                            if *open {
                                this.nav_open = false;
                            }
                            cx.notify();
                        });
                    })
                    .trigger(
                        toolbar_button("help-contents-trigger")
                            .label(word(en, "目录", "On this page"))
                            .ghost(),
                    )
                    .content(move |_, _, _| {
                        div()
                            .w(px(POPUP_WIDTH))
                            .h(px(POPUP_HEIGHT))
                            .child(Self::contents(
                                page,
                                en,
                                &selected,
                                tokens,
                                popup_owner.clone(),
                            ))
                    }),
            );
        }
        let sidebar = show_nav.then(|| {
            div()
                .id("help-navigation")
                .w(px(grid.span(3)))
                .flex_none()
                .h_full()
                .min_h_0()
                .child(if search_open {
                    self.result_rows(book, false, cx).into_any_element()
                } else {
                    Self::tree_rows(&self.tree, current.clone(), owner.clone(), false)
                        .into_any_element()
                })
        });
        let narrow_results =
            (!show_nav && search_open).then(|| self.result_rows(book, true, cx).into_any_element());
        let contents = show_contents.then(|| {
            div()
                .id("help-right-toc")
                .w(px(grid.span(2)))
                .flex_none()
                .h_full()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(rgb(tokens.ink_muted))
                        .child(word(en, "目录", "On this page")),
                )
                .child(div().flex_1().min_h_0().child(Self::contents(
                    page,
                    en,
                    &self.nav,
                    tokens,
                    owner.clone(),
                )))
        });
        let classifier = current.clone();
        let weak = cx.weak_entity();
        let scroll = self.article_scroll.clone();
        let reader = TextView::new(&self.body)
            // The Kit's internal scroller uses nearest-edge reveal. Have the outer
            // GPUI scroll container align off-screen headings at the top instead.
            .on_reveal(move |line, window, _| {
                let mut offset = scroll.offset();
                let aligned = heading_scroll_offset(
                    offset.y,
                    line.top(),
                    scroll.bounds().top(),
                    scroll.max_offset().y,
                );
                if aligned != offset.y {
                    offset.y = aligned;
                    scroll.set_offset(offset);
                    window.refresh();
                }
            })
            .markdown_extensions(MarkdownExtensions::default().raw_html(false))
            .link(move |link, _| {
                book.page(&classifier)
                    .and_then(|p| book.link(p, en, &link.url))
                    .map(|_| link.clone())
            })
            .on_link_click(move |url, _, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(p) = book.page(&this.nav.page)
                        && let Some((dest, en)) = book.link(p, this.en, url)
                    {
                        this.go(dest, cx);
                        this.language(en, window, cx);
                    }
                });
            })
            .code_block_actions(move |code, _, _| {
                let text = code.code();
                regular_button(Button::new(format!("help-copy-code-{:?}", code.span)))
                    .label(word(en, "复制代码", "Copy code"))
                    .ghost()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    })
            });
        let reader_columns = match layout {
            HelpLayout::Three => 7,
            HelpLayout::Two => 9,
            HelpLayout::Reader => 12,
        };
        let picture_width = (grid.span(reader_columns) - 2. * space::MD).max(control::FORM);
        let screenshots = page.screenshots.iter().filter_map(|shot| {
            let asset = shot.asset()?;
            Some(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(space::XS))
                    .child(
                        img(asset.image())
                            .w_full()
                            .h(px(asset.height_for_width(picture_width)))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(div().text_sm().child(shot.alt.get(en).to_owned())),
            )
        });
        let caption = self
            .owner
            .update(cx, |app, cx| {
                let en = app.language == janus_services::Language::English;
                render_child(
                    app,
                    word(en, "帮助", "Help").into(),
                    tokens,
                    &glass,
                    window,
                    cx,
                )
            })
            .ok();
        let wallpaper = glass.wallpaper();
        glass.retire_disabled(window);
        let content = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .p(px(space::LG))
            .bg(glass.workspace_fill(tokens, tokens.background))
            .text_color(rgb(tokens.ink))
            .child(toolbar)
            .children(narrow_results)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(grid.gutter()))
                    .children(sidebar)
                    .child(
                        div()
                            .id("help-article")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .p(px(space::MD))
                            .bg(rgb(tokens.surface))
                            .when(glass.translucent(), |el| {
                                glass
                                    .with_parent(tokens, crate::theme::glass::Layer::Workspace)
                                    .decorate_curved(
                                        el,
                                        tokens,
                                        crate::theme::glass::Layer::Dialog,
                                        px(12.),
                                        99_500,
                                    )
                            })
                            .child(
                                div()
                                    .id("help-reader")
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.article_scroll)
                                    .child(reader)
                                    .children(screenshots),
                            ),
                    )
                    .children(contents),
            );
        div()
            .id("janus-help-window")
            .when(glass.has_wallpaper(), |el| {
                el.relative().bg(rgb(tokens.status_surface()))
            })
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e, window, cx| this.keys(e, window, cx)))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(wallpaper)
            .children(caption)
            .child(content)
    }
}

/// Exercise the real GPUI caption in a hidden, isolated Mock Help window.
/// Native minimize/restore/close use the OS hit-test path, not this replay.
pub(crate) async fn smoke(
    app: &Entity<JanusApp>,
    parent: AnyWindowHandle,
    cx: &mut gpui_kit::AsyncApp,
) {
    use std::time::{Duration, Instant};

    use crate::components::title_bar::{smoke_child_caption, smoke_child_quick_click};

    let (original_language, effective_theme, requested_theme, route) = cx.update(|cx| {
        parent
            .update(cx, |_, window, cx| {
                app.update(cx, |model, cx| {
                    assert!(model.is_mock() && model.layout_probe.is_some());
                    assert!(model.help_window.handle.is_none());
                    let restore = (
                        model.language,
                        model.theme,
                        model.service.settings().theme_mode(),
                        model.route,
                    );
                    model.open_help("lua.api", window, cx);
                    restore
                })
            })
            .expect("open isolated Help")
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let (help, view) = loop {
        if let Some(child) = cx.update(|cx| app.read(cx).help_window.handle.clone()) {
            break child;
        }
        assert!(Instant::now() < deadline, "hidden Help did not open");
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    };
    cx.update(|cx| {
        help.update(cx, |_, window, _| {
            if window.viewport_size().width <= px(0.) {
                window.resize(size(px(MIN_WIDTH), px(MIN_HEIGHT)));
            }
        })
        .expect("size hidden Help");
    });
    while !cx.update(|cx| {
        help.update(cx, |_, window, _| {
            let viewport = window.viewport_size();
            viewport.width > px(0.) && viewport.height > px(0.)
        })
        .unwrap_or(false)
    }) {
        assert!(Instant::now() < deadline, "hidden Help has no layout");
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    }

    let app_en = crate::locale_id(original_language) == "en";
    let target = Destination {
        page: "lua.api".to_owned(),
        anchor: catalog()
            .and_then(|book| book.page("lua.api"))
            .and_then(|page| page.anchors.first())
            .map(|anchor| anchor.id.clone()),
    };
    assert!(target.anchor.is_some());
    cx.update(|cx| {
        help.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.go(target.clone(), cx);
                // The same path is used when following a link to the other
                // translation; updating reader language must not change chrome.
                view.language(!app_en, window, cx);
                assert_eq!(view.nav, target);
                assert_eq!(view.app_en, app_en);
                assert_eq!(view.en, !app_en);
            })
            .expect("stage corresponding localized article");
            smoke_child_caption(window, cx);
            smoke_child_quick_click(window, cx, false);
        })
        .expect("click Help theme");
    });

    cx.update(|cx| {
        let model = app.read(cx);
        assert_ne!(model.theme, effective_theme);
        assert_eq!(model.language, original_language);
        assert_eq!(model.route, route);
        let tokens = model.ui_tokens();
        help.update(cx, |_, window, cx| {
            view.update(cx, |view, _| {
                assert_eq!(view.tokens, tokens);
                assert_eq!(view.app_en, app_en);
                assert_eq!(view.en, !app_en);
                assert_eq!(view.nav, target);
            })
            .expect("Help applied theme without switching article language");
            smoke_child_quick_click(window, cx, true);
        })
        .expect("click Help language");
    });

    cx.update(|cx| {
        assert_ne!(app.read(cx).language, original_language);
        assert_eq!(app.read(cx).route, route);
        help.update(cx, |_, window, cx| {
            view.update(cx, |view, _| {
                assert_eq!(view.app_en, !app_en);
                assert_eq!(view.en, !app_en);
                assert_eq!(view.nav, target);
            })
            .expect("Help localized chrome without losing article or anchor");
            smoke_child_caption(window, cx);
            window.remove_window();
        })
        .expect("close isolated Help");
        app.update(cx, |model, cx| {
            model.set_language_choice(original_language, cx);
            model.set_theme_mode(requested_theme, cx);
        });
    });
    eprintln!(
        "JANUS_HELP_CAPTION_OK theme_global=true language_global=true reader_anchor_retained=true"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn help_uses_three_two_or_reader_only_and_retains_reading_space() {
        let (wide, grid) = help_layout(1024., true);
        assert_eq!(wide, HelpLayout::Three);
        assert!(
            (grid.span(3) + grid.span(7) + grid.span(2) + grid.gutter() * 2. - grid.width()).abs()
                < 0.001
        );
        assert_eq!(help_layout(1024., false).0, HelpLayout::Two);
        assert_eq!(help_layout(800., true).0, HelpLayout::Two);
        assert_eq!(help_layout(680., true).0, HelpLayout::Reader);
        assert_eq!(help_layout(MIN_WIDTH, true).0, HelpLayout::Reader);
    }

    #[test]
    fn tree_has_real_lua_pages_in_stable_nested_order_and_can_hide_a_group() {
        let book = catalog().unwrap();
        let expanded = HashMap::from([("lua".to_owned(), false)]);
        let items = tree_items(book, true, &expanded);
        assert_eq!(items[0].id.as_ref(), "home");
        let automation = items
            .iter()
            .find(|item| item.id.as_ref() == "automation")
            .unwrap();
        assert_eq!(automation.children[0].id.as_ref(), "automation.guide");
        let lua = &automation.children[1];
        assert_eq!(lua.id.as_ref(), "lua");
        assert!(!lua.is_expanded());
        assert_eq!(
            lua.children
                .iter()
                .map(|page| page.id.as_ref())
                .collect::<Vec<_>>(),
            ["lua.guide", "lua.api"],
        );
    }

    #[test]
    fn deep_heading_scrolls_to_top_not_just_into_view() {
        assert_eq!(
            heading_scroll_offset(px(-100.), px(540.), px(100.), px(1000.)),
            px(-540.),
        );
        assert_eq!(
            heading_scroll_offset(px(-320.), px(520.), px(100.), px(450.)),
            px(-450.),
        );
    }
    #[test]
    fn reveals_rendered_heading_not_source_syntax_or_partial_match() {
        assert_eq!(
            heading_offset("协议解析\n协议\n  数据", "协议"),
            Some("协议解析\n".len())
        );
        assert_eq!(
            heading_offset("A prefix Protocols suffix", "Protocols"),
            None
        );
    }
}
