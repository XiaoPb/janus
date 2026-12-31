//! Per-card background overrides. Theme defaults remain byte-compatible with V2 layouts.
use super::*;
use gpui_kit::{
    App, IntoElement, RenderOnce, WeakEntity,
    component::{
        color_picker::{ColorPickerState, ColorSelect},
        slider::{Slider, SliderState, SliderValue},
    },
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CardAppearance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<u8>,
}

#[derive(Clone, Copy)]
pub(super) struct Surface {
    pub fill: u32,
    pub tokens: Tokens,
}

fn theme_opacity(t: Tokens) -> u8 {
    (crate::theme::glass::fill(t, t.surface, crate::theme::glass::Layer::Panel).a * 100.).round()
        as u8
}

impl CardAppearance {
    pub fn is_default(&self) -> bool {
        self.color.is_none() && self.opacity.is_none()
    }
    pub fn valid(self) -> bool {
        self.color.is_none_or(|c| c <= 0xffffff) && self.opacity.is_none_or(|n| n <= 100)
    }
    pub(super) fn resolve(self, t: Tokens, high_contrast: bool) -> Option<Surface> {
        if self.is_default() || high_contrast {
            return None;
        }
        self.resolve_at(
            t,
            high_contrast,
            self.opacity.unwrap_or_else(|| theme_opacity(t)),
        )
    }
    fn resolve_at(self, mut t: Tokens, high_contrast: bool, inherited: u8) -> Option<Surface> {
        if self.is_default() || high_contrast || !self.valid() {
            return None;
        }
        let color = self.color.unwrap_or(t.surface);
        let opacity = self.opacity.unwrap_or(inherited);
        let alpha = (u32::from(opacity) * 255 + 50) / 100;
        // Custom fill replaces only the outer background; no subtree opacity.
        // For custom colors, estimate contrast against the theme's underlying surface.
        // Retain the theme's semantic/series colors and preserve high-contrast mode.
        let apparent = ui::mix_rgb(t.background, color, u32::from(opacity));
        let ink = |old| {
            if ui::contrast(old, apparent) >= 4.5 {
                old
            } else if ui::contrast(0x000000, apparent) >= ui::contrast(0xffffff, apparent) {
                0x000000
            } else {
                0xffffff
            }
        };
        if self.color.is_some() && opacity > 0 {
            t.ink = ink(t.ink);
            t.ink_muted = ink(t.ink_muted);
        }
        Some(Surface {
            fill: (color << 8) | alpha,
            tokens: t,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Target {
    owner: Uuid,
    id: u32,
    revision: u64,
}
impl Target {
    fn apply(self, w: &mut Workspace, appearance: CardAppearance) -> bool {
        if !w.editing
            || w.busy
            || w.recording.is_some()
            || w.doc.board_id != self.owner
            || w.selected != Some(self.id)
            || w.revision != self.revision
            || !appearance.valid()
        {
            return false;
        }
        let mut doc = w.doc.clone();
        let Some(card) = doc.widget(self.id) else {
            return false;
        };
        if card.appearance == appearance {
            return true;
        }
        card.appearance = appearance;
        w.commit(doc)
    }
}

#[derive(IntoElement)]
pub(super) struct Editor {
    target: Target,
    view: WeakEntity<JanusApp>,
    current: CardAppearance,
    en: bool,
    t: Tokens,
    high_contrast: bool,
}
impl Editor {
    pub(super) fn new(app: &JanusApp, card: &Widget, t: Tokens, cx: &Context<JanusApp>) -> Self {
        Self {
            target: Target {
                owner: app.dashboard.doc.board_id,
                id: card.id,
                revision: app.dashboard.revision,
            },
            view: cx.weak_entity(),
            current: card.appearance,
            en: app.language == Language::English,
            t,
            high_contrast: app.preferences.applied().contrast,
        }
    }
}
impl RenderOnce for Editor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            target,
            view,
            current,
            en,
            t,
            high_contrast,
        } = self;
        let w = |z, e| word(en, z, e);
        let scope = format!("{}-{}-{}", target.owner, target.id, target.revision);
        let picker =
            window.use_keyed_state(format!("card-background-color-{scope}"), cx, |win, cx| {
                let state = ColorPickerState::new(win, cx);
                if let Some(c) = current.color {
                    state.default_value(rgb(c))
                } else {
                    state
                }
            });
        let opacity = current.opacity.unwrap_or_else(|| theme_opacity(t));
        let slider =
            window.use_keyed_state(format!("card-background-opacity-{scope}"), cx, |_, _| {
                SliderState::new()
                    .step(1.)
                    .default_value(f32::from(opacity))
            });
        let value = slider.read(cx).value();
        let apply_view = view.clone();
        let theme_view = view.clone();
        let reset_view = view;
        let picker_apply = picker.clone();
        let slider_apply = slider.clone();
        stack()
            .w_full()
            .flex_none()
            .gap(px(space::XS))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(t.ink_muted))
                    .child(w("背景色", "Background color")),
            )
            .child(
                div().w_full().child(
                    ColorSelect::new(&picker)
                        .w_full()
                        .placeholder(w("跟随主题", "Theme color"))
                        .accessibility_label(w("选择组件背景色", "Choose widget background color")),
                ),
            )
            .child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(t.ink_muted))
                            .child(w("背景不透明度", "Background opacity")),
                    )
                    .child(div().text_sm().child(format!("{value}%"))),
            )
            .child(
                Slider::new(&slider)
                    .w_full()
                    .accessibility_label(w("背景不透明度", "Background opacity")),
            )
            .child(
                row()
                    .w_full()
                    .flex_none()
                    .gap(px(space::XS))
                    .flex_wrap()
                    .child(
                        ui::regular_button(Button::new("card-background-apply"))
                            .label(w("应用", "Apply"))
                            .on_click(move |_, _, cx| {
                                let SliderValue::Single(opacity) = slider_apply.read(cx).value()
                                else {
                                    return;
                                };
                                if !opacity.is_finite() || !(0. ..=100.).contains(&opacity) {
                                    return;
                                }
                                let color = picker_apply.read(cx).value().map(|color| {
                                    let c: gpui_kit::Rgba = color.into();
                                    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
                                    (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b)
                                });
                                let _ = apply_view.update(cx, |app, cx| {
                                    target.apply(
                                        &mut app.dashboard,
                                        CardAppearance {
                                            color,
                                            opacity: Some(opacity.round() as u8),
                                        },
                                    );
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        ui::regular_button(Button::new("card-background-theme"))
                            .label(w("主题色", "Theme color"))
                            .on_click(move |_, _, cx| {
                                let _ = theme_view.update(cx, |app, cx| {
                                    target.apply(
                                        &mut app.dashboard,
                                        CardAppearance {
                                            color: None,
                                            ..current
                                        },
                                    );
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        ui::regular_button(Button::new("card-background-reset"))
                            .label(w("恢复默认", "Reset"))
                            .on_click(move |_, _, cx| {
                                let _ = reset_view.update(cx, |app, cx| {
                                    target.apply(&mut app.dashboard, CardAppearance::default());
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .when(high_contrast, |d| {
                d.child(div().text_xs().text_color(rgb(t.ink_muted)).child(w(
                    "高对比度模式暂时使用主题背景，保留自定义设置。",
                    "High contrast uses the theme background; custom settings are retained.",
                )))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::dashboard::Group;
    fn board() -> (Board, u32, u32) {
        let mut b = Board::default();
        b.slots.push(Slot {
            id: 1,
            label: "A".into(),
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            max_age_ms: None,
        });
        let card = Card {
            source: fields::Source::Signal("CH1".into()),
            kind: Kind::Latest,
            span: 12,
            group: Group::Generic,
        };
        let first = b.append(1, 1, &card);
        let second = b.append(1, 1, &card);
        (b, first, second)
    }
    #[test]
    fn background_legacy_roundtrip_and_two_cards_independent() {
        let (mut b, a, other) = board();
        assert!(b.valid());
        let old = serde_json::to_string(&b).unwrap();
        assert!(!old.contains("appearance"));
        assert_eq!(serde_json::from_str::<Board>(&old).unwrap(), b);
        b.widget(a).unwrap().appearance = CardAppearance {
            color: Some(0x336699),
            opacity: Some(34),
        };
        b.widget(other).unwrap().appearance.opacity = Some(0);
        assert!(b.valid());
        let encoded = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Board>(&encoded).unwrap(), b);
        b.widget(a).unwrap().appearance.opacity = Some(101);
        assert!(!b.valid());
        b.widget(a).unwrap().appearance = CardAppearance {
            color: Some(0x1000000),
            opacity: Some(50),
        };
        assert!(!b.valid());
    }
    #[test]
    fn background_only_alpha_and_theme_fallback() {
        let t = Tokens::LIGHT;
        assert!(CardAppearance::default().resolve_at(t, false, 20).is_none());
        for (opacity, alpha) in [(0, 0), (50, 128), (100, 255)] {
            let a = CardAppearance {
                color: Some(0x123456),
                opacity: Some(opacity),
            };
            let style = a.resolve_at(t, false, 15).unwrap();
            assert_eq!(style.fill, 0x12345600 | alpha);
            assert_eq!(style.tokens.chart_colors(), t.chart_colors());
            assert_eq!(style.tokens.ok, t.ok);
            assert!(a.resolve_at(t, true, 15).is_none());
        }
        let a = CardAppearance {
            color: None,
            opacity: Some(0),
        };
        let style = a.resolve_at(t, false, 15).unwrap();
        assert_eq!(style.fill, t.surface << 8);
        assert_eq!(style.tokens, t);
        let dark_fill = CardAppearance {
            color: Some(0x101010),
            opacity: Some(100),
        }
        .resolve_at(t, false, 15)
        .unwrap();
        assert!(ui::contrast(dark_fill.tokens.ink, 0x101010) >= 4.5);
        let light_fill = CardAppearance {
            color: Some(0xfefefe),
            opacity: Some(100),
        }
        .resolve_at(Tokens::DARK, false, 15)
        .unwrap();
        assert!(ui::contrast(light_fill.tokens.ink, 0xfefefe) >= 4.5);
    }
    #[test]
    fn background_edit_guard_and_undo() {
        let (doc, a, b) = board();
        let mut w = Workspace {
            doc,
            editing: true,
            selected: Some(a),
            ..Default::default()
        };
        let target = Target {
            owner: w.doc.board_id,
            id: a,
            revision: w.revision,
        };
        let appearance = CardAppearance {
            color: Some(0x334455),
            opacity: Some(40),
        };
        assert!(target.apply(&mut w, appearance));
        assert_eq!(w.doc.get(a).unwrap().appearance, appearance);
        assert!(w.doc.get(b).unwrap().appearance.is_default());
        assert!(!target.apply(&mut w, CardAppearance::default()));
        w.history(false);
        assert!(w.doc.get(a).unwrap().appearance.is_default());
        w.history(true);
        assert_eq!(w.doc.get(a).unwrap().appearance, appearance);
    }
}
