//! Plot choices are anchored overlays. A channel transaction belongs to one chart only.
use super::add_chart::target;
use super::*;
use gpui_kit::{
    Anchor, App, RenderOnce,
    component::{
        Disableable,
        checkbox::Checkbox,
        menu::{DropdownMenu, PopupMenuItem},
        popover::Popover,
    },
};

const MENU_MAX_HEIGHT: f32 = 240.;
const MENU_MAX_WIDTH: f32 = 320.;
const SPEED_WIDTH: f32 = 86.;
const CHANNEL_LIST_MAX_HEIGHT: f32 = 196.;
const CHANNEL_POPUP_WIDTH: f32 = 252.;
const BINDING_WIDTH: f32 = 288.;
const BINDING_LABEL_WIDTH: f32 = 72.;
const HEIGHT_MENU_WIDTH_ZH: f32 = 128.;
const HEIGHT_MENU_WIDTH_EN: f32 = 140.;

// The toolkit clamps a legacy corner anchor rather than flipping it. Remember
// the last painted trigger position without invalidating a frame on scroll.
#[derive(IntoElement)]
struct Anchored {
    key: String,
    height: f32,
    build: Box<dyn FnOnce(Anchor) -> AnyElement>,
}

impl RenderOnce for Anchored {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let flip = window.use_keyed_state(self.key, cx, |_, _| Cell::new(false));
        let anchor = if flip.read(cx).get() {
            Anchor::BottomLeft
        } else {
            Anchor::TopLeft
        };
        div()
            .flex_none()
            .child((self.build)(anchor))
            .on_children_prepainted(move |items, window, cx| {
                if let Some(bounds) = items.first() {
                    let below = window.viewport_size().height - bounds.bottom();
                    flip.read(cx)
                        .set(below < px(self.height + space::MD) && bounds.top() > below);
                }
            })
    }
}

fn trigger(key: String, text: String, hint: &str) -> Button {
    Button::new(key)
        .small()
        .h(px(control::ICON_COMPACT))
        .ghost()
        .label(text.clone())
        .child(Icon::new(IconId::Expand).size(px(COMPACT_GLYPH)))
        .accessibility_label(format!("{hint}: {text}"))
        .tooltip(hint.to_owned())
}

fn chart_choice_height(existing: bool) -> f32 {
    if existing {
        control::PLOT
    } else {
        control::FORM
    }
}

fn chart_choice_button(button: Button, existing: bool) -> Button {
    if existing {
        button.h(px(chart_choice_height(true)))
    } else {
        regular_button(button)
    }
}

pub(super) fn single(
    button: Button,
    options: Vec<(String, bool, bool)>,
    cx: &mut Cx<'_>,
    set: impl Fn(&mut PlotWorkspace, usize) + 'static,
) -> AnyElement {
    single_in(button, options, cx, move |app, i, _, _| {
        set(&mut app.plot_workspace, i)
    })
}

pub(super) fn single_in(
    mut button: Button,
    options: Vec<(String, bool, bool)>,
    cx: &mut Cx<'_>,
    set: impl Fn(&mut JanusApp, usize, &mut Window, &mut Cx<'_>) + 'static,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let set = Rc::new(set);
    Anchored {
        key: format!("placement-{:?}", button.interactivity().element_id),
        height: (options.len() as f32 * control::FORM + space::MD).min(MENU_MAX_HEIGHT),
        build: Box::new(move |anchor| {
            button
                .dropdown_menu_with_anchor(anchor, move |mut menu, _, _| {
                    menu = menu
                        .scrollable(true)
                        .max_h(px(MENU_MAX_HEIGHT))
                        .max_w(px(MENU_MAX_WIDTH));
                    for (i, (text, checked, disabled)) in options.iter().enumerate() {
                        let view = view.clone();
                        let set = set.clone();
                        menu = menu.item(
                            PopupMenuItem::new(text.clone())
                                .checked(*checked)
                                .disabled(*disabled)
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |app, cx| {
                                        pane::apply(app, window, cx, |app, window, cx| {
                                            set(app, i, window, cx);
                                            cx.notify();
                                        });
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        }),
    }
    .into_any_element()
}

// Resolve by chart number, not a transient vector index. A pending draft
// confirmation must not mutate the chart after it has been committed.
#[derive(Clone, Copy, Debug)]
pub(super) enum HeightTarget {
    Draft(usize),
    Chart(usize),
}
impl HeightTarget {
    fn resolve(self, doc: &mut Document) -> Option<&mut Chart> {
        match self {
            Self::Draft(n) => doc.draft.as_mut().filter(|c| c.number == n),
            Self::Chart(n) => doc.charts.iter_mut().find(|c| c.number == n),
        }
    }
}

pub(super) fn height(
    c: &Chart,
    tab: usize,
    target: HeightTarget,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let title = if en { "Height" } else { "高度" };
    let label = if en {
        format!("Chart {} height: {} px", c.number, c.height)
    } else {
        format!("图 {} 高度：{} px", c.number, c.height)
    };
    div()
        .flex_none()
        .w(px(if en {
            HEIGHT_MENU_WIDTH_EN
        } else {
            HEIGHT_MENU_WIDTH_ZH
        }))
        .child(crate::pages::choice::select_at_height(
            chart_choice_height(matches!(target, HeightTarget::Chart(_))),
            format!("plot-{tab}-{target:?}-height"),
            label,
            title,
            Some(c.height as u16),
            [116u16, 132, 183, 210, 285]
                .into_iter()
                .map(|v| (v, format!("{title} {v} px")))
                .collect(),
            move |app, value, window, cx| {
                pane::apply(app, window, cx, |app, _, _| {
                    let w = &mut app.plot_workspace;
                    if w.pane.active != tab {
                        return;
                    }
                    if let Some(chart) = w.current_mut().and_then(|doc| target.resolve(doc)) {
                        chart.height = f32::from(value);
                    }
                });
            },
            cx,
        ))
        .into_any_element()
}

pub(super) fn speed(value: f64, tab: usize, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    const RATES: [f64; 3] = [0.5, 1., 2.];
    let label = if en { "Playback speed" } else { "回放倍速" };
    div()
        .flex_none()
        .w(px(SPEED_WIDTH))
        .child(crate::pages::choice::select_at_height(
            TOOLBAR_HEIGHT,
            format!("plot-{tab}-playback-rate"),
            label,
            label,
            RATES.iter().position(|&v| value == v),
            RATES
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i, format!("{v}×")))
                .collect(),
            move |app, i, window, cx| {
                pane::apply(app, window, cx, |app, _, _| {
                    let w = &mut app.plot_workspace;
                    if w.pane.active != tab {
                        return;
                    }
                    if let Some(doc) = w.current_mut() {
                        doc.speed = RATES[i];
                    }
                });
            },
            cx,
        ))
        .into_any_element()
}

#[test]
fn height_confirmation_survives_reorder_but_not_draft_commit() {
    let mut doc = Document::build(Import::sample().parse().unwrap());
    let second = HeightTarget::Chart(doc.charts[1].number);
    doc.charts.remove(0);
    second.resolve(&mut doc).unwrap().height = 210.;
    assert_eq!(doc.charts[0].height, 210.);
    assert!(doc.begin_chart());
    let draft = HeightTarget::Draft(doc.draft.as_ref().unwrap().number);
    draft.resolve(&mut doc).unwrap().assign(0);
    assert!(doc.commit_chart());
    assert!(draft.resolve(&mut doc).is_none());
}
pub(super) fn axis(
    d: &Document,
    c: &Chart,
    id: Option<usize>,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let compatible = axis_unit(d, c).is_some();
    let labels = if en {
        ["Separate Y", "Shared Y", "Fixed Y"]
    } else {
        ["独立 Y 轴", "共享 Y 轴", "固定 Y 轴"]
    };
    let index = if c.fixed.is_some() {
        2
    } else {
        usize::from(c.shared)
    };
    let mut options = vec![
        (labels[0].into(), index == 0, false),
        (
            match (compatible, en) {
                (true, _) => labels[1].to_owned(),
                (false, true) => "Shared Y · matching units required".into(),
                (false, false) => "共享 Y 轴 · 需相同单位".into(),
            },
            index == 1,
            !compatible,
        ),
    ];
    if id.is_some() {
        options.push((format!("{}…", labels[2]), index == 2, false));
    }
    single_in(
        chart_choice_button(
            trigger(
                format!("chart-{id:?}-axis"),
                labels[index].into(),
                if en { "Y axis" } else { "Y 轴模式" },
            ),
            id.is_some(),
        ),
        options,
        cx,
        move |app, i, window, cx| {
            let w = &mut app.plot_workspace;
            w.pane.fixed_editor = None;
            if i == 2 {
                if let Some(id) = id {
                    fixed::begin(w, id, window, cx);
                }
            } else if let Some(c) = target(w, id) {
                c.fixed = None;
                c.scale = 1.;
                c.shared = i == 1;
                c.error = None;
            }
        },
    )
}
pub(super) fn replacement(
    d: &Document,
    c: &Chart,
    id: usize,
    old: usize,
    new: usize,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let total = d.data.names.len();
    let cols: Vec<_> = d
        .ordered_cols()
        .into_iter()
        .filter(|&col| !c.lines.iter().any(|l| l.col == col))
        .collect();
    single(
        trigger(
            format!("chart-{id}-replace"),
            trace_label(d, new, 16),
            if en { "Replace with" } else { "替换为" },
        ),
        cols.iter()
            .map(|&col| (functions::column_label(&d.data, col), col == new, false))
            .collect(),
        cx,
        move |w, i| {
            if let Some(c) = target(w, Some(id)) {
                c.draft_replacement(old, cols[i], total);
            }
        },
    )
}
pub(super) fn color(
    line: &Line,
    id: Option<usize>,
    t: Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let col = line.col;
    let palette = t.channel_palette();
    let names = ["蓝色", "绿色", "琥珀色", "紫色", "玫红", "青色"];
    single(
        trigger(
            format!("chart-{id:?}-{col}-color"),
            "━━".into(),
            if en { "Line color" } else { "折线颜色" },
        )
        .text_color(rgb(channel_color(&t, line.color))),
        palette
            .iter()
            .enumerate()
            .map(|(i, (_, name))| {
                (
                    (if en { *name } else { names[i] }).to_owned(),
                    line.color % palette.len() == i,
                    false,
                )
            })
            .collect(),
        cx,
        move |w, i| {
            if let Some(l) = target(w, id).and_then(|c| c.lines.iter_mut().find(|l| l.col == col)) {
                l.color = i;
            }
        },
    )
}

pub(super) fn channels(
    d: &Document,
    c: &Chart,
    id: Option<usize>,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let key = format!("chart-{id:?}-channels");
    let title = if en { "Channels" } else { "通道" };
    let summary = d
        .ordered_lines(c)
        .into_iter()
        .map(|l| functions::column_label(&d.data, l.col))
        .collect::<Vec<_>>()
        .join(", ");
    let mut popup = Popover::new(format!("choose-{key}"))
        .anchor(Anchor::TopLeft)
        .trigger(chart_choice_button(
            trigger(
                key.clone(),
                format!("{}/{} {title}", c.lines.len(), c.trace_limit),
                &format!("{title}: {summary}"),
            ),
            id.is_some(),
        ))
        .open(c.channel_draft.is_some())
        .on_open_change(pane::listen(cx, move |app, open: &bool, _, cx| {
            if let Some(c) = target(&mut app.plot_workspace, id) {
                c.channel_draft = open.then(|| c.lines.iter().map(|l| l.col).collect());
                cx.notify();
            }
        }));
    if let Some(cols) = &c.channel_draft {
        let limit = c.trace_limit;
        let full = cols.len() >= limit;
        let total = d.data.names.len();
        let mut list = div()
            .id(format!("{key}-list"))
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .max_h(px(CHANNEL_LIST_MAX_HEIGHT))
            .overflow_y_scroll();
        for (rank, col) in d.ordered_cols().into_iter().enumerate() {
            let name = &d.data.names[col];
            let checked = cols.contains(&col);
            list = list.child(
                div().flex_none().child(
                    Checkbox::new(format!("{key}-{col}"))
                        .label(format!("{} · {}", rank + 1, trace_label(d, col, 21)))
                        .tooltip(functions::column_hint(&d.data, col, en))
                        .accessibility_label(format!("{} · {name}", rank + 1))
                        .checked(checked)
                        .disabled(full && !checked)
                        .on_change(pane::listen(cx, move |app, _, _, cx| {
                            if let Some(c) = target(&mut app.plot_workspace, id) {
                                c.toggle_channel(col, total);
                                cx.notify();
                            }
                        })),
                ),
            );
        }
        popup = popup.child(
            div()
                .flex()
                .flex_col()
                .w(px(CHANNEL_POPUP_WIDTH))
                .gap(px(space::SM))
                .text_sm()
                .child(list)
                .child(
                    row()
                        .child(format!("{}/{limit}", cols.len()))
                        .child(div().flex_1())
                        .child(button(
                            &format!("{key}-cancel"),
                            if en { "Cancel" } else { "取消" },
                            cx,
                            move |w, _, _| {
                                if let Some(c) = target(w, id) {
                                    c.channel_draft = None;
                                }
                            },
                        ))
                        .child(
                            button(
                                &format!("{key}-apply"),
                                if en { "Apply" } else { "应用" },
                                cx,
                                move |w, _, _| {
                                    if let Some(c) = target(w, id)
                                        && c.commit_channels(total)
                                        && id.is_some()
                                    {
                                        w.pane.editor = None;
                                        w.pane.error = None;
                                        if let Some(doc) = w.current_mut() {
                                            doc.output = None;
                                        }
                                    }
                                },
                            )
                            .primary()
                            .disabled(cols.is_empty()),
                        ),
                ),
        );
    }
    Anchored {
        key: format!("placement-{key}"),
        height: 300.,
        build: Box::new(move |anchor| popup.anchor(anchor).into_any_element()),
    }
    .into_any_element()
}

// Read-only disclosure: clicking never subscribes or opens a file.
pub(super) fn binding_details(source: &Source, en: bool) -> AnyElement {
    let caption = if en {
        "Binding details"
    } else {
        "绑定详情"
    };
    let fields = [
        (
            if en { "Endpoint" } else { "端口" },
            protocol_source::endpoint_label(source).to_owned(),
        ),
        (
            if en { "Field" } else { "字段" },
            protocol_source::output(source),
        ),
    ];
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .w(px(BINDING_WIDTH))
        .text_sm();
    for (key, value) in fields {
        body = body.child(
            div()
                .flex()
                .gap(px(space::SM))
                .child(
                    div()
                        .w(px(BINDING_LABEL_WIDTH))
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child(key),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .id(format!("binding-{key}"))
                        .overflow_x_scroll()
                        .child(div().flex_none().whitespace_nowrap().child(value)),
                ),
        );
    }
    Popover::new("plot-live-binding-details")
        .anchor(Anchor::TopLeft)
        .trigger(trigger(
            "plot-live-binding-trigger".into(),
            caption.into(),
            &source.caption(protocol_source::endpoint_label(source)),
        ))
        .child(body)
        .into_any_element()
}
