//! Offline help, shared by About and the Lua editor without docking a workspace tab.
mod catalog;

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Context, Entity, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowOptions,
    component::{
        Disableable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        text::{MarkdownExtensions, TextView, TextViewState},
    },
    div,
    prelude::FluentBuilder as _,
    px, rgb, size,
};

use crate::{
    JanusApp,
    ui::{
        Tokens,
        design::{control, space},
        regular_button,
    },
};
use catalog::{Destination, catalog};

const WIDTH: f32 = control::FORM * 32.;
const HEIGHT: f32 = control::FORM * 21.;
const MIN_WIDTH: f32 = control::FORM * 15.;
const MIN_HEIGHT: f32 = control::FORM * 10.;
const SIDEBAR_WIDTH: f32 = control::FORM * 7.;
const WIDE_BREAKPOINT: f32 = control::FORM * 24.;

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
                titlebar: Some(TitlebarOptions {
                    title: Some(word(en, "Janus 帮助", "Janus Help").into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            move |window, cx| cx.new(|cx| HelpView::new(owner, dest, en, tokens, window, cx)),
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
    _subscriptions: Vec<Subscription>,
    body_watch: Option<Subscription>,
}

fn word(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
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
        if let Some(owner) = owner.upgrade() {
            subscriptions.push(cx.observe_in(&owner, window, |this, owner, window, cx| {
                let app = owner.read(cx);
                let en = crate::locale_id(app.language) == "en";
                let tokens = app.ui_tokens();
                if this.tokens != tokens {
                    this.tokens = tokens;
                    cx.notify();
                }
                if this.app_en != en {
                    this.app_en = en;
                    this.language(en, window, cx);
                }
            }));
            subscriptions.push(cx.observe_release_in(&owner, window, |_, _, window, _| {
                window.remove_window();
            }));
        }
        let body = cx.new(|cx| TextViewState::markdown("", cx));
        let mut view = Self {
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
            _subscriptions: subscriptions,
            body_watch: None,
        };
        view.reload(cx);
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
        window.set_window_title(word(en, "Janus 帮助", "Janus Help"));
        self.reload(cx);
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
        let text = page.text(self.en);
        // Fresh entities keep late parses from previous pages/languages from scrolling this page.
        self.article_scroll = ScrollHandle::new();
        self.body = cx.new(|cx| TextViewState::markdown(text, cx));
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
        self.back.push(std::mem::replace(&mut self.nav, to));
        if self.back.len() > 64 {
            self.back.remove(0);
        }
        self.forward.clear();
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
        let wide = f32::from(window.viewport_size().width) >= WIDE_BREAKPOINT;
        let Some(book) = catalog() else {
            return div().id("janus-help-window");
        };
        let page = book.page(&self.nav.page).unwrap_or(&book.home);
        let current = page.id.clone();
        let back = regular_button(Button::new("help-back"))
            .label(word(en, "返回", "Back"))
            .ghost()
            .disabled(self.back.is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.history(true, cx)));
        let forward = regular_button(Button::new("help-forward"))
            .label(word(en, "前进", "Forward"))
            .ghost()
            .disabled(self.forward.is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.history(false, cx)));
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .child(back)
            .child(forward)
            .child(div().flex_1().min_w_0().child(Input::new(&self.input)));
        let query = self.input.read(cx).value();
        let mut nav = div()
            .id("help-navigation")
            .flex()
            .gap(px(space::XS))
            .when(wide, |d| {
                d.flex_col()
                    .w(px(SIDEBAR_WIDTH))
                    .flex_shrink_0()
                    .min_h_0()
                    .overflow_y_scroll()
            })
            .when(!wide, |d| d.flex_row().w_full().overflow_x_scroll());
        let results = self.results(cx);
        if !query.trim().is_empty() {
            for (i, dest) in results.into_iter().enumerate() {
                let title = book
                    .page(&dest.page)
                    .map(|p| {
                        dest.anchor
                            .as_ref()
                            .and_then(|a| p.heading(a, en))
                            .unwrap_or_else(|| p.titles.get(en))
                    })
                    .unwrap_or_default();
                nav = nav.child(
                    nav_button(
                        format!("help-result-{i}"),
                        title.into(),
                        i == self.current_result,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go(dest.clone(), cx);
                        this.clear_query(window, cx);
                    })),
                );
            }
        } else {
            let home = book.home.titles.get(en);
            nav = nav.child(
                nav_button("help-home".into(), home.into(), current == book.home.id)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Destination::page("home"), cx))),
            );
            for module in &book.modules {
                if wide {
                    nav = nav.child(
                        div()
                            .text_sm()
                            .text_color(rgb(tokens.ink_muted))
                            .px(px(space::SM))
                            .child(module.titles.get(en).to_owned()),
                    );
                }
                for page in &module.sections {
                    let id = page.id.clone();
                    nav = nav.child(
                        nav_button(
                            format!("help-{id}"),
                            page.titles.get(en).to_owned(),
                            current == id,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.go(Destination::page(&id), cx)),
                        ),
                    );
                }
            }
        }
        let mut headings = div()
            .id("help-headings")
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .gap(px(space::XS));
        for anchor in &page.anchors {
            let target = Destination {
                page: current.clone(),
                anchor: Some(anchor.id.clone()),
            };
            headings = headings.child(
                nav_button(
                    format!("heading-{}", anchor.id),
                    anchor.headings.get(en).to_owned(),
                    target == self.nav,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.nav == target {
                        this.pending = catalog()
                            .and_then(|c| c.page(&target.page))
                            .and_then(|p| {
                                p.heading(target.anchor.as_deref().unwrap_or_default(), this.en)
                            })
                            .map(str::to_owned);
                        this.reveal(cx);
                    } else {
                        this.go(target.clone(), cx);
                    }
                })),
            );
        }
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
        div()
            .id("janus-help-window")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e, window, cx| this.keys(e, window, cx)))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .p(px(space::LG))
            .bg(rgb(tokens.background))
            .text_color(rgb(tokens.ink))
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(space::SM))
                    .when(!wide, |d| d.flex_col())
                    .child(nav)
                    .child(
                        div()
                            .id("help-article")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(space::SM))
                            .p(px(space::MD))
                            .bg(rgb(tokens.surface))
                            .child(headings)
                            .child(
                                div()
                                    .id("help-reader")
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.article_scroll)
                                    .child(reader),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
