//! Plot choices are anchored overlays. A channel transaction belongs to one chart only.
use super::add_chart::target;
use super::*;
use gpui_kit::{
    Anchor, App, RenderOnce, Subscription,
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
// Keep editable digits visible beside the native unit and preset chevron.
const NUMERIC_FIELD_WIDTH: f32 = control::FORM * 3.;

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

type NumericCommit = Rc<dyn Fn(f64, &mut Window, &mut App)>;
struct NumericBinding {
    input: Entity<InputState>,
    committed: String,
    write: NumericCommit,
    range: (f64, f64),
    integer: bool,
    enabled: bool,
    _subscription: Subscription,
}

fn parse_number(raw: &str, range: (f64, f64), integer: bool) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|value| {
        value.is_finite()
            && (range.0..=range.1).contains(value)
            && (!integer || value.fract() == 0.)
    })
}

#[derive(IntoElement)]
struct NumericAuto {
    fill: Option<gpui_kit::Rgba>,
    key: String,
    name: String,
    value: f64,
    presets: &'static [u16],
    range: (f64, f64),
    integer: bool,
    enabled: bool,
    write: NumericCommit,
}
impl RenderOnce for NumericAuto {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let committed = self.value.to_string();
        let initial = committed.clone();
        let write = self.write.clone();
        let binding = window.use_keyed_state(
            self.key.clone(),
            cx,
            |window, cx: &mut Context<NumericBinding>| {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone()));
                let subscription = cx.subscribe_in(
                    &input,
                    window,
                    |binding, input, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } if binding.enabled => {
                            let raw = input.read(cx).value();
                            if let Some(value) =
                                parse_number(raw.as_ref(), binding.range, binding.integer)
                                && value.to_string() != binding.committed
                            {
                                let write = binding.write.clone();
                                cx.defer_in(window, move |_, window, cx| write(value, window, cx));
                                return;
                            }
                            input.update(cx, |input, cx| {
                                input.set_value(binding.committed.clone(), window, cx)
                            });
                        }
                        InputEvent::Blur
                            if input.read(cx).value().as_ref() != binding.committed =>
                        {
                            input.update(cx, |input, cx| {
                                input.set_value(binding.committed.clone(), window, cx)
                            });
                        }
                        _ => {}
                    },
                );
                NumericBinding {
                    input,
                    committed: initial,
                    write,
                    range: self.range,
                    integer: self.integer,
                    enabled: self.enabled,
                    _subscription: subscription,
                }
            },
        );
        let input = binding.update(cx, |binding, cx| {
            if binding.committed != committed {
                binding.committed = committed.clone();
                binding
                    .input
                    .update(cx, |input, cx| input.set_value(committed, window, cx));
            }
            binding.write = self.write.clone();
            binding.enabled = self.enabled;
            binding.input.clone()
        });
        let channel = binding.downgrade();
        let presets = self.presets;
        let unit = if self.integer { "px" } else { "Hz" };
        let trigger = Button::new(format!("{}-presets", self.key))
            .ghost()
            .xsmall()
            .label(unit)
            .accessibility_label(self.name.clone())
            .child(Icon::new(IconId::Expand).size(px(COMPACT_GLYPH)))
            .disabled(!self.enabled)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for &item in presets {
                    let binding = channel.clone();
                    menu = menu.item(PopupMenuItem::new(format!("{item} {unit}")).on_click(
                        move |_, window, cx| {
                            let Some(binding) = binding.upgrade() else {
                                return;
                            };
                            let writer = binding.read(cx).write.clone();
                            if binding.read(cx).enabled {
                                writer(f64::from(item), window, cx);
                            }
                        },
                    ));
                }
                menu
            });
        div().flex_none().w(px(NUMERIC_FIELD_WIDTH)).child(
            crate::theme::glass::control::field(Input::new(&input), self.fill)
                .aria_label(self.name)
                .with_size(Size::Small)
                .h(px(TOOLBAR_HEIGHT))
                .disabled(!self.enabled)
                .suffix(trigger),
        )
    }
}

fn numeric_writer(
    tab: usize,
    cx: &mut Cx<'_>,
    set: impl Fn(&mut PlotWorkspace, f64) + 'static,
) -> NumericCommit {
    let view = cx.entity().downgrade();
    Rc::new(move |value, window, cx| {
        let _ = view.update(cx, |app, cx| {
            pane::apply(app, window, cx, |app, _, cx| {
                let w = &mut app.plot_workspace;
                if w.pane.active == tab {
                    set(w, value);
                    cx.notify();
                }
            })
        });
    })
}

pub(super) fn height(
    c: &Chart,
    tab: usize,
    target: HeightTarget,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    NumericAuto {
        fill: crate::theme::glass::input_fill(),
        key: format!("plot-{tab}-{target:?}-height"),
        name: if en {
            format!("Chart {} height", c.number)
        } else {
            format!("图 {} 高度", c.number)
        },
        value: f64::from(c.height),
        presets: &[150, 200, 300, 400],
        range: (80., 1200.),
        integer: true,
        enabled: true,
        write: numeric_writer(tab, cx, move |w, value| {
            if let Some(chart) = w.current_mut().and_then(|doc| target.resolve(doc)) {
                chart.height = value as f32;
            }
        }),
    }
    .into_any_element()
}

fn frequency_value(doc: &Document) -> (f64, bool) {
    match doc.axis() {
        Axis::Regular { hz } | Axis::Frames { fps: hz, .. } => (*hz, true),
        Axis::Index => (25., true),
        _ => (25., false),
    }
}

fn set_document_rate(doc: &mut Document, rate: f64) {
    if doc.is_indexed() {
        doc.set_indexed_rate(rate);
        return;
    }
    for data in std::iter::once(&mut doc.data).chain(doc.queued.iter_mut()) {
        match &mut data.axis {
            Axis::Regular { hz } => *hz = rate,
            Axis::Index => data.axis = Axis::Regular { hz: rate },
            Axis::Frames { fps, .. } => *fps = rate,
            _ => return,
        }
    }
    if let Some(file) = doc.original_file.as_mut() {
        file.rate = rate.to_string();
    }
    doc.running = false;
    doc.output = None;
}

pub(super) fn frequency(d: &Document, w: &PlotWorkspace, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let tab = w.pane.active;
    let (value, enabled) = frequency_value(d);
    NumericAuto {
        fill: crate::theme::glass::input_fill(),
        key: format!("plot-{tab}-frequency"),
        name: if en { "Sample rate" } else { "频率" }.into(),
        value,
        enabled,
        presets: &[10, 25, 50, 100, 200, 250, 500, 1000],
        range: (0.001, 1_000_000.),
        integer: false,
        write: numeric_writer(tab, cx, move |w, rate| {
            if let Some(function) = w.functions.get_mut(&tab) {
                function.set_fps(&rate.to_string());
            } else if let Some(doc) = w.current_mut() {
                set_document_rate(doc, rate);
            }
        }),
    }
    .into_any_element()
}

#[test]
fn indexed_frequency_changes_display_rate_not_raw_coordinate_or_memory_data() {
    use janus_services::indexed_csv::{CsvOptions, IndexedCsv};
    use std::{
        io::Write,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };
    static ID: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "janus-indexed-choices-{}-{}.csv",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"A,B\n1,2\n3,4\n").unwrap();
    drop(file);
    let source = Arc::new(
        IndexedCsv::open(
            &path,
            &CsvOptions::default(),
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap(),
    );
    let mut doc = Document::build_indexed(source.clone());
    assert_eq!(frequency_value(&doc), (25., true));
    let range = doc.extent();
    set_document_rate(&mut doc, 37.5);
    assert_eq!(frequency_value(&doc), (37.5, true));
    assert_eq!(doc.extent(), range);
    assert!(doc.data.x.is_empty());
    assert_eq!(
        source.metadata().axis,
        janus_services::indexed_csv::CsvAxis::Regular { hz: 25. }
    );
    drop(doc);
    drop(source);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn numeric_presets_and_free_values_use_one_validation() {
    assert_eq!(parse_number("237", (80., 1200.), true), Some(237.));
    assert_eq!(parse_number("237.5", (80., 1200.), true), None);
    assert_eq!(parse_number("37.5", (0.001, 1_000_000.), false), Some(37.5));
    assert_eq!(parse_number("NaN", (0.001, 1_000_000.), false), None);
}

#[test]
fn numeric_field_leaves_room_for_the_largest_chart_height_and_unit() {
    // Reserve 48px for the native unit/chevron and 16px for input insets.
    // The four digits of the maximum chart height need 32px at 8px each.
    assert!(std::hint::black_box(NUMERIC_FIELD_WIDTH) - 48. - 16. >= 32.);
    assert_eq!(parse_number("1200", (80., 1200.), true), Some(1200.));
    assert_eq!(parse_number("1201", (80., 1200.), true), None);
    assert_eq!(
        parse_number("1000", (0.001, 1_000_000.), false),
        Some(1000.)
    );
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
                c.clear_y_groups();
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
    let total = d.names().len();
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
            .map(|&col| (document_column_label(d, col), col == new, false))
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
        .map(|l| document_column_label(d, l.col))
        .collect::<Vec<_>>()
        .join(", ");
    let channels_trigger = if id.is_some() {
        let hint = format!("{title}: {summary}");
        Button::new(key.clone())
            .with_size(Size::Medium)
            .ghost()
            .w(px(TOOLBAR_HEIGHT))
            .h(px(TOOLBAR_HEIGHT))
            .p_0()
            .accessibility_label(hint.clone())
            .tooltip(hint)
            .child(Icon::new(IconId::Channels).size(px(control::INLINE_ICON)))
    } else {
        trigger(
            key.clone(),
            format!("{}/{} {title}", c.lines.len(), c.trace_limit),
            &format!("{title}: {summary}"),
        )
    };
    let mut popup = Popover::new(format!("choose-{key}"))
        .anchor(Anchor::TopLeft)
        .trigger(channels_trigger)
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
        let total = d.names().len();
        let mut list = div()
            .id(format!("{key}-list"))
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .max_h(px(CHANNEL_LIST_MAX_HEIGHT))
            .overflow_y_scroll();
        for (rank, col) in d.ordered_cols().into_iter().enumerate() {
            let name = if d.is_indexed() {
                compact_trace_name(&d.names()[col], 512)
            } else {
                d.names()[col].clone()
            };
            let checked = cols.contains(&col);
            list = list.child(
                div().flex_none().child(
                    Checkbox::new(format!("{key}-{col}"))
                        .label(format!("{} · {}", rank + 1, trace_label(d, col, 32)))
                        .tooltip(document_column_hint(d, col, en))
                        .accessibility_label(format!("{} · {name}", rank + 1))
                        .checked(checked)
                        .disabled(full && !checked)
                        .on_change(pane::listen(cx, move |app, _, _, cx| {
                            if let Some(c) = target(&mut app.plot_workspace, id) {
                                if id.is_some() {
                                    c.assign(col);
                                    c.channel_draft = Some(c.lines.iter().map(|l| l.col).collect());
                                } else {
                                    c.toggle_channel(col, total);
                                }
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
                .when(id.is_none(), |popup| {
                    popup.child(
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
                    )
                }),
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
        .trigger(
            plot_icon_button("plot-live-binding-trigger", IconId::Info, caption).tooltip(format!(
                "{caption}: {}",
                source.caption(protocol_source::endpoint_label(source))
            )),
        )
        .child(body)
        .into_any_element()
}
