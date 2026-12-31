use super::*;
use crate::components::app_icon::{Icon, IconId};
use gpui_kit::component::button::ButtonVariants;
pub(super) type GridCache =
    std::cell::RefCell<HashMap<u32, (layout::Areas, gpui_kit::Entity<GridLayoutState>)>>;
use gpui_kit::{
    AppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    component::grid_layout::{GridArea, GridItem, GridLayoutState, grid_layout},
};
use layout::{BOTTOM, Metrics, Rect, STEP, TRACKS};

// In content coordinates, frozen at mouse-down. A collision preview may
// expand this grid and move the next header while the pointer is held.
#[derive(Clone, Copy)]
struct SectionBand {
    top: f32,
    bottom: f32,
}
impl SectionBand {
    fn new(top: f32, rows: u32, last: bool) -> Self {
        let bottom = if last {
            f32::INFINITY
        } else {
            top + STEP * rows as f32 - space::SM
        };
        Self { top, bottom }
    }
}

fn visible(c: &Widget, s: &Section) -> bool {
    c.section == s.id
        && !s.collapsed
        && s.filter.is_none_or(|slot| c.uses(slot))
        && (cfg!(feature = "factory-engineering") || !c.panel.is_some_and(|p| p.task))
}
fn visible_areas(b: &Board, s: &Section) -> (layout::Areas, bool) {
    let mut areas = b.areas(s.id);
    let count = areas.len();
    areas.retain(|(id, _)| b.get(*id).is_some_and(|c| visible(c, s)));
    let locked = s.filter.is_some() || count != areas.len();
    (areas, locked)
}
fn minimum(board: &Board, id: u32) -> (f32, u32) {
    let widget = board.get(id).unwrap();
    (widget.min_width(), widget.min_rows())
}

pub(super) struct Drag {
    id: u32,
    section: u32,
    resize: bool,
    original: Rect,
    origin: Point<Pixels>,
    metrics: Metrics,
    next: Rect,
    scroll: Pixels,
    band: SectionBand,
    // Freeze hit regions for the entire gesture. Compaction in a preview
    // must not turn a stationary pointer into a different drop target.
    targets: Vec<(u32, SectionBand)>,
    destination: u32,
    min_rows: u32,
}
impl Drag {
    fn target(
        &self,
        p: Point<Pixels>,
        scroll: Pixels,
        viewport_top: Pixels,
    ) -> Option<(u32, Rect)> {
        if let Some(rect) = self.snap(p, scroll, viewport_top) {
            return Some((self.section, rect));
        }
        if self.resize {
            return None;
        }
        let y = f32::from(p.y - viewport_top - scroll);
        let (id, band) = self
            .targets
            .iter()
            .find(|(_, b)| (b.top..b.bottom).contains(&y))?;
        let mut r = self.original;
        let dx = (f32::from(p.x - self.origin.x) / self.metrics.pitch).round() as i32;
        let grab = f32::from(self.origin.y - viewport_top - self.scroll)
            - self.band.top
            - STEP * r.y as f32;
        r.x = r.x.saturating_add_signed(dx).min(TRACKS - r.w);
        r.y = (((y - band.top - grab) / STEP).round() as u32).min(BOTTOM - r.h);
        Some((*id, r))
    }
    fn candidate(&self, doc: &Board, section: u32, rect: Rect) -> Option<Board> {
        if doc
            .get(self.id)
            .is_none_or(|c| c.section != self.section || c.rect != self.original)
            || (section == self.section && rect == self.original)
            || self.resize && section != self.section
        {
            return None;
        }
        // Only open, unfiltered, unprojected sections participate in a
        // desktop drag. Recheck at commit even though the hit regions were
        // captured on mouse-down.
        if ![self.section, section].into_iter().all(|sid| {
            doc.sections.iter().find(|s| s.id == sid).is_some_and(|s| {
                let (areas, locked) = visible_areas(doc, s);
                !s.collapsed && !locked && !self.metrics.project(&areas, |id| minimum(doc, id)).1
            })
        }) {
            return None;
        }
        let mut b = doc.clone();
        if !b.arrange(self.id, section, rect) || !b.valid() {
            return None;
        }
        Some(b)
    }
    fn snap(&self, p: Point<Pixels>, scroll: Pixels, viewport_top: Pixels) -> Option<Rect> {
        let y = f32::from(p.y - viewport_top - scroll);
        if !(self.band.top..self.band.bottom).contains(&y) {
            return None;
        }
        let mut r = self.original;
        let dx = (f32::from(p.x - self.origin.x) / self.metrics.pitch).round() as i32;
        let dy = (f32::from(p.y - self.origin.y + self.scroll - scroll) / STEP).round() as i32;
        if self.resize {
            r.w = r.w.saturating_add_signed(dx).clamp(1, TRACKS - r.x);
            r.h =
                r.h.saturating_add_signed(dy)
                    .clamp(self.min_rows, BOTTOM - r.y);
        } else {
            r.x = r.x.saturating_add_signed(dx).min(TRACKS - r.w);
            r.y = r.y.saturating_add_signed(dy).min(BOTTOM - r.h);
        }
        Some(r)
    }
}
impl Workspace {
    // Editing always shows a header (one STEP) per section. An empty
    // section still has a drop row. Locked regions consume space but are
    // never targets, including sections with invisible engineering panels.
    fn drop_targets(&self, source: u32, m: Metrics) -> Vec<(u32, SectionBand)> {
        let mut top = 0.;
        let mut targets = Vec::new();
        for (idx, s) in self.doc.sections.iter().enumerate() {
            top += STEP;
            if s.collapsed {
                continue;
            }
            let (items, locked) = visible_areas(&self.doc, s);
            let (projected, reflow) = m.project(&items, |id| minimum(&self.doc, id));
            let rows = projected.iter().map(|(_, r)| r.y + r.h).max().unwrap_or(1);
            if s.id != source && !locked && !reflow {
                targets.push((
                    s.id,
                    SectionBand::new(top, rows, idx + 1 == self.doc.sections.len()),
                ));
            }
            top += STEP * rows as f32;
        }
        targets
    }
    fn drop_card(&mut self, p: Point<Pixels>, width: f32) {
        let Some(d) = self.drag.take() else { return };
        if !self.editing || self.busy || d.metrics.width != width || self.section != d.section {
            return;
        }
        let Some((destination, next)) = d.target(
            p,
            self.board_scroll.offset().y,
            self.board_scroll.bounds().top(),
        ) else {
            return;
        };
        if let Some(b) = d.candidate(&self.doc, destination, next) {
            self.commit(b);
        }
    }
    fn keyboard(&mut self, k: &gpui_kit::Keystroke, width: f32) -> bool {
        if k.key == "escape" {
            let cancelled = self.cancel_drag();
            if self.enlarged.take().is_some() {
                self.charts.retain_views(|_| true);
                return true;
            }
            return cancelled;
        }
        if !self.editing || self.drag.is_some() || self.busy {
            return false;
        }
        if (k.modifiers.control || k.modifiers.platform) && k.key == "z" {
            self.history(k.modifiers.shift);
            return true;
        }
        let Some(c) = self.selected.and_then(|id| self.doc.get(id)) else {
            return false;
        };
        let (dx, dy) = match k.key.as_str() {
            "left" => (-1, 0),
            "right" => (1, 0),
            "up" => (0, -1),
            "down" => (0, 1),
            _ => return false,
        };
        let m = Metrics::new(width);
        let section = c.section;
        if self
            .doc
            .sections
            .iter()
            .any(|s| s.id == section && (s.collapsed || visible_areas(&self.doc, s).1))
            || m.project(&self.doc.areas(section), |id| minimum(&self.doc, id))
                .1
        {
            return false;
        }
        let mut r = c.rect;
        if k.modifiers.shift {
            r.w = r.w.saturating_add_signed(dx).clamp(1, 24 - r.x);
            r.h =
                r.h.saturating_add_signed(dy)
                    .clamp(c.min_rows(), BOTTOM - r.y);
        } else {
            r.x = r.x.saturating_add_signed(dx).min(TRACKS - r.w);
            r.y = r.y.saturating_add_signed(dy).min(BOTTOM - r.h);
        }
        let mut b = self.doc.clone();
        if b.arrange(c.id, section, r) {
            self.commit(b);
        }
        true
    }
}

fn tile<'a>(
    app: &JanusApp,
    c: &'a Widget,
    display: Rect,
    m: Metrics,
    band: Option<SectionBand>,
    t: Tokens,
    query: &mut query::Query<'a>,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = &app.dashboard;
    let rev = w.revision;
    let id = c.id;
    let base = t;
    let style = c.appearance.resolve(t, app.preferences.applied().contrast);
    let t = style.map_or(t, |style| style.tokens);
    query.select(c);
    let section = c.section;
    let original = c.rect;
    let can_move = band.is_some();
    let min_rows = c.min_rows();
    let selected = w.editing && w.selected == Some(id);
    let start = |resize| {
        cx.listener(move |a, e: &MouseDownEvent, win, cx| {
            let w = &mut a.dashboard;
            if !w.editing || w.revision != rev {
                return;
            }
            w.select_widget(id);
            w.section = section;
            if let Some(f) = &w.focus {
                f.focus(win, cx)
            }
            w.drag = band.map(|band| Drag {
                id,
                section,
                original,
                metrics: m,
                origin: e.position,
                resize,
                next: original,
                targets: if resize {
                    vec![]
                } else {
                    w.drop_targets(section, m)
                },
                destination: section,
                scroll: w.board_scroll.offset().y,
                band,
                min_rows,
            });
            cx.stop_propagation();
            cx.notify()
        })
    };
    let move_listener = start(false);
    let resize_listener = start(true);
    let en = app.language == Language::English;
    let label = if !c.title.is_empty() {
        c.title.clone()
    } else if let Some(p) = c.panel {
        Workspace::panel_title(p, en).into()
    } else if let Some(slot) = c.terminal_slot {
        format!("S{} · {}", slot, word(en, "只读终端", "Read-only terminal"))
    } else if matches!(c.kind, Kind::GpsTrack | Kind::Trajectory3d) {
        format!(
            "S{} · {}",
            c.series[0].slot,
            widgets::kind_label(c.kind, en)
        )
    } else if c.kind == Kind::Xy {
        format!(
            "S{} · {}",
            c.series[0].slot,
            word(en, "XY 散点", "XY scatter")
        )
    } else if c.kind == Kind::Spectrum && c.series.len() > 1 {
        format!("S{} · {}", c.series[0].slot, word(en, "频谱", "Spectrum"))
    } else if c.kind == Kind::Table && c.series.len() > 1 {
        format!(
            "S{} · {}",
            c.series[0].slot,
            word(en, "数据表", "Data Grid")
        )
    } else {
        c.series[0].caption()
    };
    let expanded = w.enlarged == Some(id) && !w.editing;
    let card_height = if expanded {
        detail_height(w, c)
    } else {
        display.height()
    };
    let (content_width, content_height) = widgets::content_size(m.span(display.w), card_height);
    let caption = label.clone();
    let kind = if c.indicator.is_some() {
        word(en, "状态灯", "LED")
    } else {
        widgets::kind_label(c.kind, en)
    };
    let disconnected = w
        .hub
        .slots
        .iter()
        .any(|(slot, live)| c.uses(*slot) && live.disconnected);
    let state = if let Some(recording) = &w.recording {
        recording
            .widget_status(c, en)
            .unwrap_or(word(en, "未绑定", "Unbound"))
    } else if disconnected {
        if w.paused {
            word(en, "暂停 · 已断开", "Paused · Disconnected")
        } else {
            word(en, "已断开", "Disconnected")
        }
    } else if w.paused {
        word(en, "暂停", "Paused")
    } else if c.panel.is_some() {
        word(en, "快照", "Snapshot")
    } else if let Some(slot) = c.terminal_slot {
        w.hub
            .slots
            .get(&slot)
            .map_or(word(en, "未绑定", "Unbound"), |s| {
                s.terminal_warning(en, w.paused).unwrap_or("")
            })
    } else if c.series.iter().any(|l| !w.hub.slots.contains_key(&l.slot)) {
        word(en, "未绑定", "Unbound")
    } else {
        c.series
            .iter()
            .find_map(|l| w.hub.slots.get(&l.slot).and_then(|s| s.warning(en)))
            .unwrap_or("")
    };
    // Keep the header readable: a compact exceptional state is visible,
    // while per-channel diagnostics and sample metadata belong in the tooltip.
    let held = if c.invalid.is_empty() {
        Vec::new()
    } else {
        c.series
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                let short = w.hub.filtered.status_short(c, i, en)?;
                let detail = w.hub.filtered.status(c, i, en)?;
                Some((short, format!("{} · {detail}", line.caption())))
            })
            .collect::<Vec<_>>()
    };
    let short = held.first().map(|(first, _)| {
        if held.iter().all(|(state, _)| state == first) {
            *first
        } else {
            word(en, "过滤", "Filtered")
        }
    });
    let status = match (state.is_empty(), short) {
        (true, Some(s)) => s.to_owned(),
        (false, Some(s)) => format!("{state} · {s}"),
        (false, None) => state.to_owned(),
        (true, None) if w.editing => kind.to_owned(),
        (true, None) => String::new(),
    };
    let status_detail = std::iter::once(state.to_owned())
        .filter(|s| !s.is_empty())
        .chain(held.into_iter().map(|(_, detail)| detail))
        .collect::<Vec<_>>()
        .join("\n");
    let status_detail = if status_detail.is_empty() {
        status.clone()
    } else {
        status_detail
    };
    let title = div()
        .debug_selector(move || format!("board-move-{id}"))
        .w_full()
        .flex_none()
        .h(px(widgets::HEADER_HEIGHT))
        .flex()
        .items_center()
        .gap(px(space::XS))
        .child(
            div().flex_1().min_w_0().child(
                div()
                    .id(("board-title", id as u64))
                    .truncate()
                    .tooltip(move |win, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(caption.clone()).build(win, cx)
                    })
                    .child(label),
            ),
        )
        .when(
            c.panel.is_none()
                && !status.is_empty()
                && (content_width >= 160. || !state.is_empty() || short.is_some()),
            |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(crate::theme::typography::FONT_SIZE_XS))
                        .text_color(rgb(t.ink_muted))
                        .max_w(px((content_width * 0.55).max(0.)))
                        .truncate()
                        .id(("board-status", id as u64))
                        .child(status.clone())
                        .tooltip(move |win, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(status_detail.clone())
                                .build(win, cx)
                        }),
                )
            },
        )
        .when(!w.editing && c.kind == Kind::Table, |d| {
            let origin = query
                .table_source(c)
                .filter(|(feed, card)| widgets::current(feed, card))
                .map(|(feed, _)| feed.origin().clone());
            d.child(widgets::table_controls(app, c, origin, cx))
        })
        .when(!w.editing && c.kind == Kind::Terminal, |d| {
            d.child(widgets::terminal_jump_control(app, c, cx))
        })
        .when(!w.editing, |d| {
            let (glyph, name) = if expanded {
                (
                    IconId::WidgetCollapse,
                    word(en, "还原组件", "Restore widget"),
                )
            } else {
                (IconId::WidgetExpand, word(en, "放大组件", "Expand widget"))
            };
            d.child(
                div()
                    .debug_selector(move || format!("board-detail-{id}"))
                    .flex_none()
                    .child(
                        Button::new(("board-detail", id as u64))
                            .ghost()
                            .size(px(control::ICON_COMPACT))
                            .p_0()
                            .tooltip(name)
                            .accessibility_label(name)
                            .child(Icon::new(glyph).size(px(control::INLINE_ICON)))
                            .on_click(cx.listener(move |a, _, win, cx| {
                                let w = &mut a.dashboard;
                                if w.editing
                                    || w.revision != rev
                                    || expanded != (w.enlarged == Some(id))
                                {
                                    return;
                                }
                                w.cancel_drag();
                                w.charts.retain_views(|_| true);
                                w.enlarged = (!expanded).then_some(id);
                                w.detail_scroll = Default::default();
                                if let Some(f) = &w.focus {
                                    f.focus(win, cx)
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    ),
            )
        })
        .when(can_move, |d| d.cursor_move())
        .when(w.editing, |d| {
            d.on_mouse_down(MouseButton::Left, move_listener)
        });
    let body = if let Some(p) = c.panel {
        w.projections
            .get(&id)
            .filter(|_| {
                (!p.task || cfg!(feature = "factory-engineering"))
                    && (w.paused || w.hub.slots.get(&p.slot).is_some_and(|s| !s.invalid))
            })
            .map_or_else(|| div().child("—"), |v| v.render(app.language, t))
    } else if c.kind == Kind::Terminal {
        query.terminal(c, t, app.language)
    } else if matches!(c.kind, Kind::Spectrum | Kind::Waterfall) {
        query.spectrum(c, t, app.language, content_height, cx)
    } else if c.kind == Kind::Trajectory3d {
        query.trajectory(c, t, app.language, content_width, content_height, cx)
    } else if c.kind == Kind::Trend {
        use super::super::plot::board;
        let same_source = c
            .series
            .first()
            .and_then(|first| {
                query
                    .field(first, Kind::Trend)
                    .map(|(_, card)| (first, card.group))
            })
            .is_some_and(|(first, group)| {
                c.series.iter().all(|line| {
                    line.slot == first.slot
                        && line.group == first.group
                        && query
                            .field(line, Kind::Trend)
                            .is_some_and(|(_, card)| card.group == group)
                })
            });
        let signals = c
            .series
            .iter()
            .map(|l| board::Signal {
                name: l.caption(),
                group: l.axis,
                points: query.trace(l),
            })
            .collect();
        board::render(
            app,
            id,
            signals,
            same_source,
            content_width,
            content_height,
            c.transparent,
            t,
            cx,
        )
    } else {
        query.value(
            c,
            &c.series[0],
            t,
            app.language,
            content_width,
            content_height,
        )
    };
    let inner = stack()
        .gap(px(widgets::CARD_GAP))
        .size_full()
        .child(title)
        .child(
            div()
                .id(("board-body", id as u64))
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .when(
                    !matches!(c.kind, Kind::Trend | Kind::Table | Kind::Terminal)
                        || c.panel.is_some(),
                    |d| d.overflow_y_scroll(),
                )
                .child(body),
        );
    ui::card(&base, None, inner.into_any_element())
        .when_some(style, |d, style| {
            d.bg(gpui_kit::rgba(style.fill))
                .text_color(rgb(style.tokens.ink))
        })
        .relative()
        .size_full()
        .p(px(widgets::CARD_INSET))
        .overflow_hidden()
        .when(selected, |d| d.border_color(rgb(t.accent)))
        .when(can_move, |d| {
            d.child(
                div()
                    .debug_selector(move || format!("board-size-{id}"))
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .size(px(control::ICON_COMPACT))
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(t.ink_muted))
                    .cursor_move()
                    .child("◢")
                    .on_mouse_down(MouseButton::Left, resize_listener),
            )
        })
}

fn detail_height(w: &Workspace, c: &Widget) -> f32 {
    let h = f32::from(w.detail_scroll.bounds().size.height);
    let viewport = if h > 0. {
        h
    } else {
        f32::from(w.board_scroll.bounds().size.height)
    };
    viewport.max(c.min_rows() as f32 * STEP - space::SM)
}
pub(super) fn render(
    app: &JanusApp,
    window: &Window,
    t: Tokens,
    width: f32,
    cx: &mut Context<JanusApp>,
) -> impl IntoElement + use<> {
    let w = &app.dashboard;
    let en = app.language == Language::English;
    let m = Metrics::new(width);
    let detail = w
        .enlarged
        .filter(|_| !w.editing)
        .and_then(|id| w.doc.get(id))
        .and_then(|c| {
            let s = w.doc.sections.iter().find(|s| visible(c, s))?;
            Some((c, s))
        });
    let mut main = stack()
        .id(if detail.is_some() {
            "board-expanded"
        } else {
            "board-scroll"
        })
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(if detail.is_some() {
            &w.detail_scroll
        } else {
            &w.board_scroll
        });
    if let Some(f) = &w.focus {
        main = main.track_focus(f)
    }
    let height = f32::from(w.board_scroll.bounds().size.height);
    let scroll_y = f32::from(w.board_scroll.offset().y);
    let preview = w
        .drag
        .as_ref()
        .filter(|d| d.metrics.width == m.width)
        .and_then(|d| d.candidate(&w.doc, d.destination, d.next));
    let board = preview.as_ref().unwrap_or(&w.doc);
    if let Some((c, s)) = detail {
        let mut query = query::Query::new(w, s);
        let display = Rect {
            x: 0,
            y: 0,
            w: TRACKS,
            h: c.rect.h,
        };
        main = main.child(
            div()
                .w_full()
                .flex_none()
                .h(px(detail_height(w, c)))
                .child(tile(app, c, display, m, None, t, &mut query, cx)),
        );
    }
    let mut top = 0.;
    let revision = w.revision;
    for (index, section) in w
        .doc
        .sections
        .iter()
        .enumerate()
        .filter(|_| detail.is_none())
    {
        let sid = section.id;
        if w.doc.sections.len() > 1 || !section.title.is_empty() || w.editing || section.collapsed {
            top += STEP;
            let name = if section.title.is_empty() {
                format!("{} {sid}", word(en, "分区", "Section"))
            } else {
                section.title.clone()
            };
            main = main.child(
                row()
                    .debug_selector(move || format!("board-section-{sid}"))
                    .flex_none()
                    .h(px(control::FORM))
                    .child(
                        action(
                            format!("fold-{sid}"),
                            if section.collapsed { "▸" } else { "▾" },
                            cx,
                            move |w| {
                                if w.recording.is_some() || w.revision != revision {
                                    return;
                                }
                                let mut b = w.doc.clone();
                                if let Some(s) = b.sections.iter_mut().find(|s| s.id == sid) {
                                    s.collapsed = !s.collapsed;
                                    w.commit(b);
                                }
                            },
                        )
                        .disabled(w.recording.is_some())
                        .accessibility_label(name.clone()),
                    )
                    .child(
                        action(format!("section-{sid}"), name, cx, move |w| {
                            w.selected = None;
                            w.section = sid
                        })
                        .selected(w.editing && w.section == sid),
                    ),
            )
        }
        if section.collapsed {
            continue;
        }
        let (areas, locked) = visible_areas(board, section);
        if areas.is_empty() {
            top += STEP;
            main = main.child(
                div()
                    .debug_selector(move || format!("board-empty-{sid}"))
                    .flex()
                    .when(!w.editing && w.doc.sections.len() == 1, |d| d.flex_1())
                    .items_center()
                    .justify_center()
                    .min_h(px(control::FORM))
                    .when(w.editing || w.doc.sections.len() > 1, |d| {
                        d.h(px(control::FORM)).flex_none()
                    })
                    .child(
                        action(format!("add-{sid}"), "+", cx, move |w| {
                            if w.recording.is_some() || w.revision != revision {
                                return;
                            }
                            w.editing = true;
                            w.left = true;
                            w.last_right = false;
                            w.section = sid;
                            w.selected = None
                        })
                        .disabled(w.recording.is_some())
                        .accessibility_label(word(en, "添加", "Add")),
                    ),
            );
            continue;
        }
        let (display, projected) = m.project(&areas, |id| minimum(board, id));
        let movable = w.editing && !w.busy && !projected && !locked;
        // Only Kit's read-only geometry. Its built-in move may swap into an empty cell.
        let state = {
            let mut cache = w.grids.borrow_mut();
            if let Some((_, state)) = cache.get(&sid).filter(|(areas, _)| areas == &display) {
                state.clone()
            } else {
                let grid_areas = display.iter().map(|(id, r)| {
                    GridArea::new(id.to_string())
                        .col(r.x as usize)
                        .row(r.y as usize)
                        .col_span(r.w as usize)
                        .row_span(r.h as usize)
                });
                let state = cx.new(|cx| {
                    GridLayoutState::new(cx)
                        .cols(TRACKS as usize)
                        .compaction(None)
                        .draggable(false)
                        .resizable(false)
                        .default_areas(grid_areas)
                });
                cache.insert(sid, (display.clone(), state.clone()));
                state
            }
        };
        let mut grid = grid_layout(format!("board-grid-{sid}"), &state, cx)
            .row_height(gpui_kit::rems(px(control::FORM) / window.rem_size()))
            .gap_x(px(m.gap))
            .gap_y(px(space::SM))
            .w_full();
        let mut query = query::Query::new(w, section);
        let rows = display
            .iter()
            .map(|(_, r)| r.y + r.h)
            .max()
            .unwrap_or_default();
        let band = movable.then(|| SectionBand::new(top, rows, index + 1 == w.doc.sections.len()));
        for (id, r) in display {
            let c = board.get(id).unwrap();
            let y = top + scroll_y + STEP * r.y as f32;
            let visible = height <= 0. || y + r.height() >= -STEP && y <= height + STEP;
            let item = GridItem::new(id.to_string());
            grid = grid.item(if visible {
                item.child(tile(app, c, r, m, band, t, &mut query, cx))
            } else {
                item.child(div())
            });
        }
        top += rows as f32 * STEP;
        main = main.child(div().flex_none().w_full().child(grid))
    }
    let release =
        move |a: &mut JanusApp, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<JanusApp>| {
            if a.dashboard.drag.is_some() {
                a.dashboard.drop_card(e.position, m.width);
                cx.notify()
            }
        };
    main.on_mouse_move(cx.listener(move |a, e: &MouseMoveEvent, _, cx| {
        if let Some(d) = a.dashboard.drag.as_mut() {
            if e.pressed_button != Some(MouseButton::Left) || d.metrics.width != m.width {
                a.dashboard.drag = None;
                cx.notify();
                return;
            }
            let handle = &a.dashboard.board_scroll;
            let bounds = handle.bounds();
            let mut offset = handle.offset();
            if bounds.size.height > px(0.) {
                let edge = px(space::XXL);
                if e.position.y < bounds.top() + edge {
                    offset.y += px(space::SM)
                }
                if e.position.y > bounds.bottom() - edge {
                    offset.y -= px(space::SM)
                }
                offset.y = offset.y.clamp(-handle.max_offset().y, px(0.));
                handle.set_offset(offset)
            }
            let (dest, r) = d
                .target(e.position, offset.y, bounds.top())
                .unwrap_or((d.section, d.original));
            if r != d.next || dest != d.destination {
                d.destination = dest;
                d.next = r;
                cx.notify()
            }
        }
    }))
    .on_mouse_up(MouseButton::Left, cx.listener(release))
    .on_mouse_up_out(
        MouseButton::Left,
        cx.listener(|a, _, _, cx| {
            if a.dashboard.drag.take().is_some() {
                cx.notify()
            }
        }),
    )
    .on_key_down(cx.listener(move |a, e: &gpui_kit::KeyDownEvent, _, cx| {
        if a.dashboard.keyboard(&e.keystroke, m.width) {
            cx.stop_propagation();
            cx.notify()
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pointer(y: f32) -> Point<Pixels> {
        gpui_kit::point(px(180.), px(y))
    }

    #[test]
    fn drag_crosses_only_open_bands_and_resize_stays_in_its_section() {
        let original = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 5,
        };
        let mut drag = Drag {
            id: 1,
            section: 1,
            original,
            next: original,
            resize: false,
            min_rows: 5,
            origin: pointer(160.),
            metrics: Metrics::new(1342.),
            scroll: px(-40.),
            band: SectionBand::new(80., 9, false),
            targets: vec![(2, SectionBand::new(480., 6, false))],
            destination: 1,
        };
        // Viewport starts at 100. With -40 scroll the grid covers [140, 492).
        let snap = |y, scroll| drag.snap(pointer(y), px(scroll), px(100.));
        assert_eq!(snap(139., -40.), None);
        assert_eq!(snap(140., -40.), Some(original));
        assert_eq!(snap(200., -40.).unwrap().y, 1);
        assert_eq!(snap(160., -80.).unwrap().y, 1);
        assert_eq!(snap(492., -40.), None);
        assert_eq!(snap(452., -80.), None);
        assert_eq!(snap(960., -40.), None);
        assert_eq!(
            drag.target(pointer(560.), px(-40.), px(100.)),
            Some((2, original))
        );
        assert_eq!(drag.target(pointer(520.), px(-40.), px(100.)), None);
        assert_eq!(
            drag.target(pointer(600.), px(-40.), px(100.)).unwrap().1.y,
            1
        );
        drag.resize = true;
        assert_eq!(drag.target(pointer(560.), px(-40.), px(100.)), None);
        drag.resize = false;
        drag.band = SectionBand::new(80., 9, true);
        assert_eq!(drag.snap(pointer(960.), px(-40.), px(100.)).unwrap().y, 20);
        drag.resize = true;
        drag.origin = pointer(320.);
        assert_eq!(drag.snap(pointer(160.), px(-40.), px(100.)).unwrap().h, 5);
    }
    #[test]
    fn cross_section_candidate_is_atomic_and_rejects_locked_or_stale_targets() {
        let mut b = Board::default();
        b.slots.push(Slot {
            id: 1,
            label: "Source".into(),
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            max_age_ms: None,
        });
        for id in 2..=4 {
            b.sections.push(Section {
                id,
                title: format!("Section {id}"),
                collapsed: id == 3,
                filter: (id == 4).then_some(1),
                rule: None,
            });
        }
        let card = Card {
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::Trend,
            span: 12,
            group: janus_services::dashboard::Group::Generic,
        };
        let moving = b.append(1, 1, &card);
        let existing = b.append(2, 1, &card);
        let original = b.get(moving).unwrap().rect;
        let metrics = Metrics::new(1342.);
        let w = Workspace {
            doc: b.clone(),
            ..Workspace::default()
        };
        let targets = w.drop_targets(1, metrics);
        assert_eq!(targets.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [2]);
        let drag = Drag {
            id: moving,
            section: 1,
            resize: false,
            original,
            origin: pointer(160.),
            metrics,
            next: original,
            scroll: px(0.),
            band: SectionBand::new(STEP, original.h, false),
            targets,
            destination: 1,
            min_rows: b.get(moving).unwrap().min_rows(),
        };
        let before = b.clone();
        let preview = drag.candidate(&b, 2, original).unwrap();
        assert_eq!(b, before);
        assert!(preview.valid());
        assert!(preview.areas(1).is_empty());
        assert_eq!(preview.get(moving).unwrap().rect, original);
        assert_eq!(preview.get(existing).unwrap().rect.y, original.h);
        assert!(drag.candidate(&b, 3, original).is_none());
        assert!(drag.candidate(&b, 4, original).is_none());
        assert!(drag.candidate(&preview, 2, original).is_none());
        assert!(drag.candidate(&b, 1, original).is_none());
    }
}
