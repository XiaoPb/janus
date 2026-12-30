use super::*;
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

fn minimum(board: &Board, id: u32) -> (f32, u32) {
    let widget = board.get(id).unwrap();
    (widget.min_width(), widget.min_rows())
}

#[derive(Clone, Copy)]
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
    min_rows: u32,
}
impl Drag {
    fn snap(self, p: Point<Pixels>, scroll: Pixels, viewport_top: Pixels) -> Option<Rect> {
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
    fn drop_card(&mut self, p: Point<Pixels>, width: f32) {
        let Some(d) = self.drag.take() else { return };
        if !self.editing || self.busy || d.metrics.width != width || self.section != d.section {
            return;
        }
        let Some(next) = d.snap(
            p,
            self.board_scroll.offset().y,
            self.board_scroll.bounds().top(),
        ) else {
            return;
        };
        if next == d.original {
            return;
        }
        let mut b = self.doc.clone();
        if b.arrange(d.id, d.section, next) {
            self.commit(b);
        }
    }
    fn keyboard(&mut self, k: &gpui_kit::Keystroke, width: f32) -> bool {
        if k.key == "escape" {
            return self.cancel_drag();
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
            .any(|s| s.id == section && (s.collapsed || s.filter.is_some()))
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
            w.selected = Some(id);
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
    } else if c.kind == Kind::Table && c.series.len() > 1 {
        format!(
            "S{} · {}",
            c.series[0].slot,
            word(en, "数据表", "Data Grid")
        )
    } else {
        c.series[0].caption()
    };
    let (content_width, content_height) =
        widgets::content_size(m.span(display.w), display.height());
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
    let state = if disconnected {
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
    ui::card(&t, None, inner.into_any_element())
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
    let mut main = stack()
        .id("board-scroll")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(&w.board_scroll);
    if let Some(f) = &w.focus {
        main = main.track_focus(f)
    }
    let height = f32::from(w.board_scroll.bounds().size.height);
    let scroll_y = f32::from(w.board_scroll.offset().y);
    let mut top = 0.;
    for (index, section) in w.doc.sections.iter().enumerate() {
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
                    .flex_none()
                    .child(
                        action(
                            format!("fold-{sid}"),
                            if section.collapsed { "▸" } else { "▾" },
                            cx,
                            move |w| {
                                let mut b = w.doc.clone();
                                if let Some(s) = b.sections.iter_mut().find(|s| s.id == sid) {
                                    s.collapsed = !s.collapsed;
                                    w.commit(b);
                                }
                            },
                        )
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
        let mut areas = w.doc.areas(sid);
        if !cfg!(feature = "factory-engineering") {
            areas.retain(|(id, _)| !w.doc.get(*id).unwrap().panel.is_some_and(|p| p.task))
        }
        if let Some(slot) = section.filter {
            areas.retain(|(id, _)| w.doc.get(*id).unwrap().uses(slot));
        }
        if areas.is_empty() {
            top += STEP;
            main = main.child(
                div()
                    .flex()
                    .when(w.doc.sections.len() == 1, |d| d.flex_1())
                    .items_center()
                    .justify_center()
                    .min_h(px(control::FORM))
                    .child(
                        action(format!("add-{sid}"), "+", cx, move |w| {
                            w.editing = true;
                            w.left = true;
                            w.last_right = false;
                            w.section = sid;
                            w.selected = None
                        })
                        .accessibility_label(word(en, "添加", "Add")),
                    ),
            );
            continue;
        }
        let (mut display, projected) = m.project(&areas, |id| minimum(&w.doc, id));
        let movable = w.editing && !w.busy && !projected && section.filter.is_none();
        if movable
            && let Some(d) = w.drag
            && d.section == sid
            && m.width == d.metrics.width
            && d.next != d.original
            && let Some(next) = layout::place(&areas, d.id, d.next)
        {
            display = next
        }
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
            let c = w.doc.get(id).unwrap();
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
            let r = d
                .snap(e.position, offset.y, bounds.top())
                .unwrap_or(d.original);
            if r != d.next {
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
    fn drag_stays_in_its_original_section_even_after_auto_scroll() {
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
        drag.band = SectionBand::new(80., 9, true);
        assert_eq!(drag.snap(pointer(960.), px(-40.), px(100.)).unwrap().y, 20);
        drag.resize = true;
        drag.origin = pointer(320.);
        assert_eq!(drag.snap(pointer(160.), px(-40.), px(100.)).unwrap().h, 5);
    }
}
