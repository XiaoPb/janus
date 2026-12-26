//! One anchored surface per cascade. Only the host can clamp to the viewport;
//! descendants never independently flip back over an ancestor.
use super::design::{cascade, control, space};
use gpui_kit::{
    base::{Popover, PopoverState, TestSupportExt as _},
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, ThemeStyled as _, button::Button,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::rc::Rc;

type Action = Rc<dyn Fn(&mut Window, &mut App)>;
enum Entry {
    Branch(Menu),
    Action(Action),
    Label,
    Divider,
}
#[derive(Default)]
pub(crate) struct Menu(Vec<(SharedString, Entry)>);
impl Menu {
    pub(crate) fn action(
        mut self,
        title: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.0.push((title.into(), Entry::Action(Rc::new(run))));
        self
    }
    pub(crate) fn submenu(
        mut self,
        title: impl Into<SharedString>,
        build: impl FnOnce(Menu) -> Menu,
    ) -> Self {
        self.0
            .push((title.into(), Entry::Branch(build(Self::default()))));
        self
    }
    pub(crate) fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.0.push((text.into(), Entry::Label));
        self
    }
    pub(crate) fn separator(mut self) -> Self {
        self.0.push(("".into(), Entry::Divider));
        self
    }
}

#[derive(IntoElement)]
pub(crate) struct Cascade {
    id: SharedString,
    trigger: Button,
    build: Box<dyn Fn(&App) -> Menu>,
}
impl Cascade {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        trigger: Button,
        build: impl Fn(&App) -> Menu + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger,
            build: Box::new(build),
        }
    }
}

#[derive(Default)]
struct Navigation {
    path: Vec<usize>,
    cursor: Option<(usize, usize)>,
    scroll: Vec<ScrollHandle>,
}
struct State {
    menu: Menu,
    nav: Navigation,
    left: bool,
    focus: FocusHandle,
}

fn width(level: usize) -> f32 {
    cascade::WIDTHS[level.min(cascade::WIDTHS.len() - 1)]
}
fn available(window: &Window) -> f32 {
    (f32::from(window.viewport_size().width) - space::PAGE).max(0.)
}
fn fits(level: usize, room: f32) -> bool {
    (0..=level).map(width).sum::<f32>() + level as f32 * space::XS <= room
}

impl RenderOnce for Cascade {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            (ElementId::from(self.id.clone()), "navigation"),
            cx,
            |_, cx| State {
                menu: Menu::default(),
                nav: Navigation::default(),
                left: true,
                focus: cx.focus_handle(),
            },
        );
        let anchor = if state.read(cx).left {
            Anchor::BottomRight
        } else {
            Anchor::BottomLeft
        };
        let on_open = state.clone();
        Popover::new(self.id)
            .anchor(anchor)
            .offset(px(space::XS))
            .trigger(self.trigger)
            .track_focus(&state.read(cx).focus)
            .on_open_change(move |open, w, cx| {
                on_open.update(cx, |s, cx| {
                    s.left = w.mouse_position().x >= w.viewport_size().width / 2.;
                    s.nav = Navigation::default();
                    s.nav.scroll.push(ScrollHandle::new());
                    // Snapshot actions once per open, including the original session epoch.
                    s.menu = if *open {
                        (self.build)(cx)
                    } else {
                        Menu::default()
                    };
                    cx.notify();
                });
            })
            .content(move |_, w, cx| {
                let popup = cx.entity();
                state.read(cx).render(&state, &popup, w, cx)
            })
    }
}

impl State {
    fn level(&self, depth: usize) -> &Menu {
        let mut menu = &self.menu;
        for &i in &self.nav.path[..depth] {
            let Entry::Branch(next) = &menu.0[i].1 else {
                unreachable!()
            };
            menu = next;
        }
        menu
    }
    fn back(&mut self) {
        if let Some(row) = self.nav.path.pop() {
            self.nav.scroll.pop();
            self.nav.cursor = Some((self.nav.path.len(), row));
        }
    }
    fn choose(&mut self, depth: usize, row: usize, activate: bool, room: f32) -> Option<Action> {
        let entry = &self.level(depth).0[row].1;
        if let Entry::Action(action) = entry
            && activate
        {
            return Some(action.clone());
        }
        let expand = matches!(entry, Entry::Branch(_)) && (activate || fits(depth + 1, room));
        let nav = &mut self.nav;
        nav.cursor = Some((depth, row));
        if expand && nav.path.get(depth) == Some(&row) {
            nav.path.truncate(depth + 1);
            nav.scroll.truncate(depth + 2);
        } else {
            nav.path.truncate(depth);
            nav.scroll.truncate(depth + 1);
            if expand {
                nav.path.push(row);
                nav.scroll.push(ScrollHandle::new());
            }
        }
        None
    }
    fn step(&mut self, depth: usize, up: bool) {
        let rows = &self.level(depth).0;
        let n = rows.len();
        let start = self
            .nav
            .cursor
            .filter(|(d, _)| *d == depth)
            .map(|(_, i)| i)
            .unwrap_or(if up { 0 } else { n.saturating_sub(1) });
        for shift in 1..=n {
            let i = (start + if up { n - shift } else { shift }) % n;
            if matches!(rows[i].1, Entry::Action(_) | Entry::Branch(_)) {
                self.nav.path.truncate(depth);
                self.nav.scroll.truncate(depth + 1);
                self.nav.cursor = Some((depth, i));
                self.nav.scroll[depth].scroll_to_item(i);
                return;
            }
        }
    }
    fn key(&mut self, key: &str, room: f32) -> Option<Action> {
        let (depth, row) = self.nav.cursor.unwrap_or((self.nav.path.len(), 0));
        match key {
            "up" | "down" => self.step(depth, key == "up"),
            "left" | "right" if (key == "left") != self.left => self.back(),
            "left" | "right" | "enter" | "space" => {
                if self.nav.cursor.is_none() {
                    self.step(depth, false);
                } else if matches!(self.level(depth).0[row].1, Entry::Branch(_)) {
                    self.choose(depth, row, true, room);
                    self.nav.cursor = None;
                    self.step(depth + 1, false);
                } else if matches!(key, "enter" | "space") {
                    return self.choose(depth, row, true, room);
                }
            }
            _ => {}
        }
        None
    }
    // Align a short child with its owning row, even near the top of a
    // scrolled command list. This keeps the sideways pointer path clear.
    fn insets(&self, limit: f32) -> Vec<f32> {
        let height = |entry: &Entry| {
            if matches!(entry, Entry::Divider) {
                space::HAIRLINE
            } else {
                control::FORM
            }
        };
        let mut offsets = vec![0.];
        for (depth, &row) in self.nav.path.iter().enumerate() {
            let parent = &self.level(depth).0;
            let total = parent
                .iter()
                .map(|(_, e)| height(e))
                .sum::<f32>()
                .min(limit);
            let above = parent[..row].iter().map(|(_, e)| height(e)).sum::<f32>()
                + f32::from(self.nav.scroll[depth].offset().y);
            let child = self
                .level(depth + 1)
                .0
                .iter()
                .map(|(_, e)| height(e))
                .sum::<f32>()
                .min(limit);
            let inset = offsets[depth] + total - above - child;
            offsets.push(inset.clamp(0., (limit - child).max(0.)));
        }
        offsets
    }

    fn render(
        &self,
        state: &Entity<Self>,
        popup: &Entity<PopoverState>,
        w: &Window,
        cx: &App,
    ) -> Div {
        let room = available(w);
        let last = self.nav.path.len();
        let compact = !fits(last, room);
        let limit = (f32::from(w.viewport_size().height) - space::PAGE - control::FORM)
            .clamp(control::FORM, cascade::HEIGHT);
        let offsets = self.insets(limit);
        let mut depths = if compact {
            vec![last]
        } else {
            (0..=last).collect::<Vec<_>>()
        };
        if self.left {
            depths.reverse();
        }
        let keyboard = state.clone();
        let host = popup.clone();
        div()
            .flex()
            .items_end()
            .gap(px(space::XS))
            .track_focus(&self.focus)
            .on_key_down(move |ev, w, cx| {
                let key = ev.keystroke.key.as_str();
                if !matches!(
                    key,
                    "up" | "down" | "left" | "right" | "space" | "enter" | "escape"
                ) {
                    return;
                }
                cx.stop_propagation();
                w.prevent_default();
                if key == "escape" {
                    host.update(cx, |p, cx| p.dismiss(w, cx));
                } else {
                    let action = keyboard.update(cx, |s, _| s.key(key, available(w)));
                    finish(action, &host, w, cx);
                }
                w.refresh();
            })
            .children(depths.into_iter().map(|depth| {
                let menu = self.level(depth);
                let back = state.clone();
                let panel = div()
                    .id("popup-menu")
                    .test_support()
                    .role(Role::Menu)
                    .flex_none()
                    .flex()
                    .flex_col()
                    .w(px(width(depth).min(room)))
                    .popover_style(cx)
                    .p(px(space::XS))
                    .when(compact && depth > 0, |panel| {
                        let parent = self.nav.path[depth - 1];
                        panel.child(
                            div()
                                .id("cascade-back")
                                .test_support()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .role(Role::Button)
                                .h(px(control::FORM))
                                .flex_none()
                                .child(arrow(!self.left))
                                .child(
                                    div()
                                        .truncate()
                                        .child(self.level(depth - 1).0[parent].0.clone()),
                                )
                                .on_click(move |_, w, cx| {
                                    back.update(cx, |s, _| s.back());
                                    w.refresh();
                                }),
                        )
                    });
                let ancestors: Rc<[usize]> = self.nav.path[..depth].into();
                let list = div()
                    .id("cascade-list")
                    .max_h(px(limit))
                    .overflow_y_scroll()
                    .track_scroll(&self.nav.scroll[depth])
                    .children(menu.0.iter().enumerate().map(|(row, (label, entry))| {
                        if matches!(entry, Entry::Divider) {
                            return div()
                                .h(px(space::HAIRLINE))
                                .bg(cx.theme().border)
                                .into_any_element();
                        }
                        let branch = matches!(entry, Entry::Branch(_));
                        let selected = self.nav.cursor == Some((depth, row))
                            || self.nav.path.get(depth) == Some(&row);
                        let click = state.clone();
                        let hover = state.clone();
                        let popup = popup.clone();
                        // A previous frame may still deliver events while a
                        // different command or device branch is taking its place.
                        let click_path = ancestors.clone();
                        let hover_path = ancestors.clone();
                        let tip = label.clone();
                        div()
                            .id(("cascade-item", row))
                            .flex()
                            .items_center()
                            .h(px(control::FORM))
                            .text_sm()
                            .px(px(space::SM))
                            .rounded(px(space::SM))
                            .when(selected, |d| {
                                d.bg(cx.theme().tokens.accent.background)
                                    .text_color(cx.theme().popover_foreground)
                            })
                            .when(!matches!(entry, Entry::Label), |d| {
                                d.role(Role::MenuItem)
                                    .aria_label(label.clone())
                                    .cursor_pointer()
                                    .when(branch, |d| {
                                        d.aria_expanded(self.nav.path.get(depth) == Some(&row))
                                    })
                                    .on_hover(move |over, w, cx| {
                                        if *over {
                                            hover.update(cx, |s, _| {
                                                if s.nav.path.starts_with(&hover_path)
                                                    && !s.menu.0.is_empty()
                                                {
                                                    s.choose(depth, row, false, available(w));
                                                }
                                            });
                                            w.refresh();
                                        }
                                    })
                                    .on_click(move |_, w, cx| {
                                        let action = click.update(cx, |s, _| {
                                            if !s.nav.path.starts_with(&click_path)
                                                || s.menu.0.is_empty()
                                            {
                                                return None;
                                            }
                                            s.choose(depth, row, true, available(w))
                                        });
                                        finish(action, &popup, w, cx);
                                        w.refresh();
                                    })
                            })
                            .when(branch && self.left, |d| d.child(arrow(true)))
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .when(branch && !self.left, |d| d.child(arrow(false)))
                            .when(!branch, |d| {
                                d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            })
                            .into_any_element()
                    }));
                div()
                    .id(("cascade-level", depth))
                    .flex_none()
                    .mb(px(if compact { 0. } else { offsets[depth] }))
                    .child(panel.child(list))
            }))
    }
}

fn arrow(left: bool) -> Icon {
    Icon::new(if left {
        IconName::ChevronLeft
    } else {
        IconName::ChevronRight
    })
    .xsmall()
}
fn finish(action: Option<Action>, host: &Entity<PopoverState>, w: &mut Window, cx: &mut App) {
    if let Some(action) = action
        && host.read(cx).is_open()
    {
        host.update(cx, |p, cx| p.dismiss(w, cx));
        action(w, cx);
    }
}
