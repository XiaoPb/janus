//! Per-binding protocol candidates. The service validates each draft; the UI
//! stores semantic IDs only. A change never creates or submits a command ticket.
use super::*;
use gpui_kit::{
    App, IntoElement, RenderOnce, SharedString, Subscription, WeakEntity,
    component::{
        combobox::{Combobox, ComboboxEvent, ComboboxState},
        searchable_list::{SearchableListItem, SearchableVec},
    },
};
use janus_services::function_mask;

const FUNCTION_MENU_WIDTH: f32 = 290.;
const FUNCTION_MENU_MAX_HEIGHT: f32 = 258.;

#[derive(Clone, PartialEq, Eq)]
struct Item {
    id: u8,
    title: SharedString,
}
impl SearchableListItem for Item {
    type Value = u8;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &u8 {
        &self.id
    }
}
type Items = SearchableVec<Item>;
struct Local {
    state: Entity<ComboboxState<Items>>,
    _subscription: Subscription,
}

pub(super) fn summary(protocol: &str, mask: u32, en: bool) -> String {
    let (known, unknown) = function_mask::selected(protocol, mask);
    let mut names = known.iter().map(|v| v.name.to_owned()).collect::<Vec<_>>();
    if unknown != 0 {
        names.push(format!(
            "{} {}",
            tr(en, "未识别", "Unknown"),
            unknown.count_ones()
        ));
    }
    if names.is_empty() {
        tr(en, "无", "None")
    } else {
        names.join(" · ")
    }
}
impl Queries {
    fn replace_functions(&mut self, field: String, ids: Vec<u8>) {
        self.reset();
        if ids.is_empty() {
            self.functions.remove(&field);
        } else {
            self.functions.insert(field, ids);
        }
    }
}
fn unique(selection: &[u8]) -> Vec<u8> {
    let mut ids = Vec::new();
    for id in selection {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    ids
}

#[derive(IntoElement)]
pub(super) struct Picker {
    id: u64,
    field: String,
    page: usize,
    binding: StreamBinding,
    app: WeakEntity<JanusApp>,
    selected: Vec<u8>,
    events: bool,
    slots: Option<&'static [command_schema::Choice]>,
    en: bool,
}
pub(super) fn picker(
    tab: &Tab,
    r: &CommandRow,
    c: &'static Control,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Picker {
    let field = key(r, c);
    let selected = tab
        .queries
        .functions
        .get(&field)
        .cloned()
        .unwrap_or_default();
    Picker {
        id: tab.id,
        events: r.id == "report_event",
        slots: (r.id == "report_event" || (r.state == RowState::Sampling && c.id == "slot_en"))
            .then_some(c.options.as_slice()),
        field,
        page: tab.queries.page,
        binding: tab.lease.binding,
        app: cx.weak_entity(),
        selected,
        en,
    }
}
impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            field,
            page,
            binding,
            app,
            selected,
            events,
            slots,
            en,
        } = self;
        let catalog = function_mask::choices(binding.protocol.id);
        let local = window.use_keyed_state(
            format!(
                "mask-{id}-{}-{}-{}-{page}-{field}-{en}",
                binding.device_id, binding.generation, binding.protocol.id
            ),
            cx,
            move |w, cx: &mut Context<Local>| {
                let items = SearchableVec::new(if let Some(opts) = slots {
                    opts.iter()
                        .map(|o| Item {
                            id: o.value as u8,
                            title: tr(en, &o.label, &o.label_en).into(),
                        })
                        .collect::<Vec<_>>()
                } else {
                    catalog
                        .iter()
                        .map(|o| {
                            let label = if en { o.label_en } else { o.label };
                            Item {
                                id: o.id,
                                title: if label == o.name {
                                    o.name.into()
                                } else {
                                    format!("{} · {label}", o.name).into()
                                },
                            }
                        })
                        .collect::<Vec<_>>()
                });
                let state = cx.new(|cx| {
                    ComboboxState::new(items, vec![], w, cx)
                        .multiple(true)
                        .searchable(true)
                });
                let subscription = cx.subscribe_in(
                    &state,
                    w,
                    move |_, _, e: &ComboboxEvent<Items>, window, cx| {
                        let ComboboxEvent::Change(values) = e else {
                            return;
                        };
                        let ids = unique(values);
                        let _ = app.update(cx, |app, cx| {
                            app.with_session_window(window, cx, |app, _, cx| {
                                let Some(tab) =
                                    app.protocol_panel.live.desk.current().filter(|tab| {
                                        app.route == Route::Protocols
                                            && tab.id == id
                                            && tab.lease.binding == binding
                                            && tab.queries.page == page
                                            && tab.lease.valid(app)
                                    })
                                else {
                                    return;
                                };
                                let valid = if let Some(opts) = slots {
                                    ids.iter()
                                        .all(|id| opts.iter().any(|o| o.value == u32::from(*id)))
                                } else {
                                    app.service
                                        .protocol_function_mask(tab.lease.binding, &ids)
                                        .is_ok()
                                };
                                if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                                    if valid {
                                        tab.queries.replace_functions(field.clone(), ids);
                                    } else {
                                        tab.queries.reset();
                                    }
                                    cx.notify();
                                }
                            })
                        });
                    },
                );
                Local {
                    state,
                    _subscription: subscription,
                }
            },
        );
        let state = local.read(cx).state.clone();
        if state.read(cx).selected_values() != selected {
            state.update(cx, |s, cx| s.set_selected_values(&selected, window, cx));
        }
        div().w_full().min_w_0().h(px(control::FORM)).child(
            Combobox::new(&state)
                .cleanable(true)
                .highlight_matches(true)
                .disabled(catalog.is_empty())
                .empty(|_, _| div())
                .placeholder(if events {
                    tr(en, "关闭事件上报", "Disable event reporting")
                } else if slots.is_some() {
                    tr(en, "默认槽位", "Default slots")
                } else {
                    String::new()
                })
                .search_placeholder("")
                .menu_width(px(FUNCTION_MENU_WIDTH))
                .menu_max_h(px(FUNCTION_MENU_MAX_HEIGHT))
                .w_full()
                .h(px(control::FORM)),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_drafts_clear_independently_and_revoke_preview() {
        let mut a = Queries::default();
        let mut b = Queries::default();
        a.focus = Some("version");
        a.replace_functions("start.fn".into(), unique(&[1, 6, 1]));
        assert!(a.focus.is_none());
        assert_eq!(a.functions["start.fn"], [1, 6]);
        a.replace_functions("mode.fn".into(), vec![0]);
        b.replace_functions("start.fn".into(), vec![3]);
        a.replace_functions("start.fn".into(), vec![]);
        assert!(!a.functions.contains_key("start.fn"));
        assert_eq!(a.functions["mode.fn"], [0]);
        assert_eq!(b.functions["start.fn"], [3]);
    }
    #[test]
    fn readback_uses_protocol_specific_names_and_only_unknown_count() {
        assert_eq!(summary("gh-uprotocol", 4, true), "HRV");
        assert_eq!(summary("gh-rpc", 4, true), "SPO2");
        assert_eq!(summary("gh-uprotocol", 0x80010002, false), "HR · 未识别 2");
        assert_eq!(summary("gh-uprotocol", 0, false), "无");
    }
}
