//! Legacy theme system bridge
//!
//! This module provides compatibility with the old theme system while
//! gradually transitioning to the new enhanced theme system.

use crate::{
    theme::glass::ControlSurfaces,
    ui::{BadgeTone, Tokens, mix_rgb},
};
use std::rc::Rc;

use gpui_kit::{
    App,
    component::theme::{Theme, ThemeConfig},
};
use janus_services::ThemeMode as JanusThemeMode;

const LIGHT: &str = include_str!("../../../../assets/themes/janus-light.json");
const DARK: &str = include_str!("../../../../assets/themes/janus-dark.json");

/// Initialize the theme system with the default light theme
pub fn init(cx: &mut App) {
    apply(cx, JanusThemeMode::Light);
}

/// Apply a theme mode (Light/Dark/System)
pub fn apply(cx: &mut App, mode: JanusThemeMode) {
    apply_resolved(cx, mode, Tokens::for_theme(mode), 14);
}

pub(crate) fn apply_resolved(cx: &mut App, mode: JanusThemeMode, t: Tokens, size: u8) {
    apply_family(
        cx,
        mode,
        t,
        size,
        ".SystemUIFont",
        ControlSurfaces::default(),
    );
}
pub(crate) fn apply_family(
    cx: &mut App,
    mode: JanusThemeMode,
    t: Tokens,
    size: u8,
    family: &str,
    surfaces: ControlSurfaces,
) {
    crate::ui::list_style::install(cx, t, surfaces.list);
    let mut config = component_config(mode, t, size, surfaces);
    config.font_family = Some(family.to_owned().into());
    Theme::update(cx, |theme| theme.apply_config(&Rc::new(config)));
}

// Resolve once per theme change. Test the actual painted edge, including
// the darker/lighter end of the neutral hover wash.
fn glass_border_alpha(t: Tokens) -> u8 {
    (138..=255)
        .find(|&alpha| {
            [t.surface, t.background, t.surface_hover]
                .into_iter()
                .all(|base| {
                    let edge = crate::ui::composite(base, t.control_border(), alpha);
                    crate::ui::contrast(edge, base) >= 3.
                })
        })
        .unwrap_or(255)
}

// Kit paints disabled labels with half of muted.foreground. Keep the
// separate tab and table caption roles unchanged.
fn muted_for_controls(t: Tokens) -> u32 {
    (0..=20)
        .map(|step| mix_rgb(t.ink_muted, t.ink, step * 5))
        .find(|&color| {
            crate::ui::contrast(crate::ui::composite(t.surface, color, 127), t.surface) >= 3.
        })
        .unwrap_or(t.ink)
}

fn component_config(
    mode: JanusThemeMode,
    t: Tokens,
    size: u8,
    surfaces: ControlSurfaces,
) -> ThemeConfig {
    let json = match mode {
        JanusThemeMode::Dark => DARK,
        JanusThemeMode::System | JanusThemeMode::Light => LIGHT,
    };
    let mut config: ThemeConfig = serde_json::from_str(json).expect("invalid bundled Janus theme");
    config.font_size = Some(size.into());
    let c = &mut config.colors;
    macro_rules! paint {
        ($color:expr => $($slot:ident),+) => {{
            let code=format!("#{:06x}",$color);
            $(c.$slot=Some(code.clone().into());)+
        }};
    }
    paint!(t.background => background);
    if mode == JanusThemeMode::Dark && t.surface == Tokens::DARK_GRAY.surface {
        paint!(t.surface => button, list, table);
        paint!(t.surface_hover => button_hover, list_hover, table_hover, muted, secondary);
        paint!(t.overlay() => popover);
        paint!(t.chrome() => title_bar, sidebar, tab_bar, tab, status_bar, table_head);
        paint!(t.line => secondary_active);
    }
    paint!(t.ink_muted => tab_foreground, table_head_foreground);
    paint!(muted_for_controls(t) => muted_foreground);
    paint!(t.line => border, sidebar_border, title_bar_border, status_bar_border, table_row_border, chart_grid);
    paint!(t.control_border() => input);
    paint!(t.accent => primary, button_primary, accent_foreground, ring, caret, link, tab_active_foreground, sidebar_accent_foreground, sidebar_primary, list_active_border, table_active_border);
    paint!(t.accent_ink => primary_foreground, button_primary_foreground, sidebar_primary_foreground);
    paint!(t.surface => tab_active, sidebar_accent);
    paint!(t.accent_soft => accent, button_active, secondary_hover, selection, list_active, table_active);
    // Keep the foreground readable through the whole interaction.
    let anchor = if t.accent_ink == 0xffffff {
        0
    } else {
        0xffffff
    };
    paint!(mix_rgb(t.accent,anchor,10) => primary_hover, button_primary_hover, link_hover);
    paint!(mix_rgb(t.accent,anchor,20) => primary_active, button_primary_active, link_active);
    // Recording uses semantic success, not the user's configurable primary accent.
    let success_ink = BadgeTone::Ok.foreground(&t);
    let success_anchor = if success_ink == 0xffffff { 0 } else { 0xffffff };
    paint!(t.ok => success, button_success);
    paint!(success_ink => success_foreground, button_success_foreground);
    paint!(mix_rgb(t.ok, success_anchor, 10) => button_success_hover);
    paint!(mix_rgb(t.ok, success_anchor, 20) => button_success_active);
    // Tree and Select construct native items after page composition.
    c.list_hover = Some(surfaces.list.kit_hover(t));
    c.list_active = Some(surfaces.list.kit_active(t));
    // Kit Select, PopupMenu and Popover all use the popover token. Preserve
    // the original palette RGB and semantic states; never dim whole widgets.
    if surfaces.artwork && (surfaces.glass || surfaces.percent > 0) {
        let translucent = |color: &gpui_kit::SharedString, alpha: u8| {
            let color = color.trim_start_matches('#');
            debug_assert_eq!(color.len(), 6);
            format!("#{color}{alpha:02x}").into()
        };
        if surfaces.glass {
            // Kit renders Select after the page construction scope has ended.
            // Its trigger and popup use the same cached material as buttons.
            let radius = f32::from(crate::ui::design::glass::CONTROL_RADIUS) as usize;
            config.radius = Some(radius);
            config.radius_lg = Some(radius.max(config.radius_lg.unwrap_or_default()));
            if let Some(input) = &c.input {
                c.input = Some(translucent(input, glass_border_alpha(t)));
            }
        }
        if surfaces.glass {
            // Kit menus and nested submenus read the resolved popover color.
            // Use an accent-tinted wash and reserve the gradient for the
            // highlighted row, which reads the full accent background token.
            let panel = mix_rgb(t.surface, t.accent_soft, 24);
            c.popover = Some(format!("#{panel:06x}{:02x}", surfaces.popup_alpha()).into());
            let edge = mix_rgb(t.accent_soft, t.surface, 40);
            c.accent = Some(
                format!(
                    "linear-gradient(150deg, #{:06x}ed, #{edge:06x}ad)",
                    t.accent_soft
                )
                .into(),
            );
        } else if let Some(base) = &c.popover {
            c.popover = Some(translucent(base, surfaces.popup_alpha()));
        }
        // Keep state changes in Kit. Only the neutral fill gets the light-to-tint
        // wash, leaving semantic variants, outlines and focus rings independent.
        let wash = |base: &gpui_kit::SharedString, alpha: u8| -> gpui_kit::SharedString {
            let start = translucent(base, alpha);
            if !surfaces.glass {
                return start;
            }
            let end = mix_rgb(t.surface, t.accent_soft, 24);
            let fade = alpha * 2 / 3;
            format!("linear-gradient(155deg, {start}, #{end:06x}{fade:02x})").into()
        };
        if let Some(base) = &c.button {
            c.button = Some(wash(base, surfaces.button_alpha()));
        }
        if let Some(base) = &c.button_hover {
            c.button_hover = Some(wash(base, surfaces.button_hover_alpha()));
        }
        if let Some(base) = c.button_secondary.as_ref().or(c.secondary.as_ref()) {
            c.button_secondary = Some(wash(base, surfaces.button_alpha()));
        }
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn glass_submenu_keeps_all_visible_levels_disjoint(cx: &mut gpui_kit::TestAppContext) {
        use crate::ui::cascade_menu::{Cascade, Menu};
        use gpui_kit::{
            AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, base::Root,
            component::button::Button, div, point, px, size, test::TestWindowExt as _,
        };
        use std::cell::Cell;
        struct Host {
            right: bool,
            clicked: Rc<Cell<usize>>,
        }
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let clicked = self.clicked.clone();
                let slot = div().absolute().bottom(px(crate::ui::design::space::PAGE));
                let slot = if self.right {
                    slot.right(px(crate::ui::design::space::PAGE))
                } else {
                    slot.left(px(crate::ui::design::space::PAGE))
                };
                div().size_full().child(slot.child(Cascade::new(
                    "fixture",
                    Button::new("automation").label("Menu"),
                    move |_| {
                        let clicked = clicked.clone();
                        Menu::default().submenu("AT commands", |menu| {
                            menu.submenu("EC25", |menu| {
                                menu.submenu("AT", |menu| {
                                    menu.label("AT")
                                        .separator()
                                        .action("Send once", move |_, _| {
                                            clicked.set(clicked.get() + 1)
                                        })
                                })
                            })
                        })
                    },
                )))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        for (right, mode, t) in [
            (true, JanusThemeMode::Light, Tokens::LIGHT),
            (false, JanusThemeMode::Dark, Tokens::DARK),
        ] {
            cx.update(|cx| {
                apply_family(
                    cx,
                    mode,
                    t,
                    14,
                    ".SystemUIFont",
                    ControlSurfaces::new(true, true, 100),
                )
            });
            let clicked = Rc::new(Cell::new(0));
            let (_, cx) = cx.add_window_view(|window, cx| {
                let host = cx.new(|_| Host {
                    right,
                    clicked: clicked.clone(),
                });
                Root::new(host, window, cx)
            });
            cx.simulate_resize(size(px(1000.), px(520.)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.click("automation", cx);
            });
            cx.run_until_parked();
            for depth in 1..=4 {
                let mut bounds = cx.update(|w, cx| {
                    w.render_frame(cx);
                    w.find_all("popup-menu")
                        .into_iter()
                        .map(|e| e.bounds())
                        .collect::<Vec<_>>()
                });
                assert_eq!(bounds.len(), depth, "{bounds:?}");
                bounds.sort_by_key(|b| b.left());
                for a in &bounds {
                    assert!(a.left() >= px(0.) && a.right() <= px(1000.), "{bounds:?}");
                }
                for pair in bounds.windows(2) {
                    assert!(
                        pair[0].right() <= pair[1].left(),
                        "overlapping level {depth}: {bounds:?}"
                    );
                }
                let last = if right { bounds.first() } else { bounds.last() }.unwrap();
                cx.simulate_mouse_move(
                    point(last.center().x, last.top() + px(14.)),
                    None,
                    Default::default(),
                );
                cx.run_until_parked();
            }
            assert_eq!(clicked.get(), 0);
            cx.simulate_resize(size(px(340.), px(520.)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                let panels = w.find_all("popup-menu");
                assert_eq!(panels.len(), 1);
                assert!(panels[0].bounds().right() <= px(340.));
                w.click("cascade-back", cx);
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.find_all("popup-menu").is_empty());
                w.click("automation", cx);
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("down enter enter enter");
            assert_eq!(clicked.get(), 0);
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert_eq!(clicked.get(), 1);
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.find_all("popup-menu").is_empty());
                w.click("automation", cx);
            });
            cx.run_until_parked();
            for depth in 0..=3 {
                let panel = cx.update(|w, cx| {
                    w.render_frame(cx);
                    let panels = w.find_all("popup-menu");
                    assert_eq!(panels.len(), 1);
                    panels[0].bounds()
                });
                // At this width every level replaces its parent. The last
                // level also has a non-interactive preview before the action.
                let y = panel.bottom() - px(16.);
                cx.simulate_click(point(panel.center().x, y), Default::default());
                cx.run_until_parked();
                assert_eq!(clicked.get(), if depth == 3 { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn disabled_controls_and_popup_labels_keep_contrast() {
        use crate::ui::{composite, contrast};
        for (mode, t) in [
            (JanusThemeMode::Light, Tokens::LIGHT),
            (JanusThemeMode::Dark, Tokens::DARK),
            (JanusThemeMode::Dark, Tokens::DARK_GRAY),
        ] {
            for glass in [false, true] {
                for percent in [0, 50, 100] {
                    let cfg =
                        component_config(mode, t, 14, ControlSurfaces::new(true, glass, percent));
                    let parse =
                        |s: &str| u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap();
                    let muted = parse(cfg.colors.muted_foreground.as_ref().unwrap());
                    assert!(contrast(composite(t.surface, muted, 127), t.surface) >= 3.);
                    let popup = cfg.colors.popover.as_ref().unwrap();
                    let (color, alpha) = if popup.len() == 9 {
                        (parse(popup) >> 8, parse(popup) as u8)
                    } else {
                        (parse(popup), 255)
                    };
                    for backing in [0, 0xffffff] {
                        let panel = composite(backing, color, alpha);
                        assert!(
                            contrast(muted, panel) >= 4.5,
                            "{muted:06x} on {panel:06x}, glass={glass}, transparency={percent}"
                        );
                        assert!(contrast(t.ink, panel) >= 4.5);
                    }
                }
            }
        }
    }

    #[test]
    fn visible_artwork_transmits_through_neutral_buttons_and_popovers() {
        for (mode, base) in [
            (JanusThemeMode::Light, Tokens::LIGHT),
            (JanusThemeMode::Dark, Tokens::DARK),
            (JanusThemeMode::Dark, Tokens::DARK_GRAY),
        ] {
            for contrast in [false, true] {
                let t = base.with_appearance(0x7248c7, contrast);
                let get = |p| {
                    let mut theme = Theme::default();
                    theme.apply_config(&Rc::new(component_config(mode, t, 14, p)));
                    theme
                };
                let old = get(ControlSurfaces::default());
                for glass in [false, true] {
                    for (artwork, percent) in [(false, 65), (true, 0), (true, 65), (true, 100)] {
                        let p = ControlSurfaces::new(artwork && !contrast, glass, percent);
                        let theme = get(p);
                        if p.glass {
                            assert_eq!(theme.radius, crate::ui::design::glass::CONTROL_RADIUS);
                            assert_ne!(
                                theme.tokens.accent.background,
                                gpui_kit::Background::from(theme.accent)
                            );
                            assert_ne!(
                                theme.tokens.button.background,
                                gpui_kit::Background::from(theme.button)
                            );
                            let alpha = (theme.input.a * 255.).round() as u8;
                            for base in [t.surface, t.background, t.surface_hover] {
                                let edge = crate::ui::composite(base, t.control_border(), alpha);
                                assert!(
                                    crate::ui::contrast(edge, base) >= 3.,
                                    "{edge:06x} on {base:06x}"
                                );
                            }
                        } else {
                            assert_eq!(theme.radius, old.radius);
                            assert_eq!(theme.input, old.input);
                        }
                        if !p.artwork {
                            assert_eq!(theme.button, old.button);
                            assert_eq!(theme.button_secondary, old.button_secondary);
                            assert_eq!(theme.popover, old.popover);
                        } else {
                            assert!(
                                theme.button.a < 1.,
                                "neutral button must transmit wallpaper"
                            );
                            assert!(
                                theme.button_secondary.a < 1.,
                                "secondary button must transmit wallpaper"
                            );
                            assert!(
                                theme.popover.a < 1.,
                                "opened dropdown must transmit wallpaper"
                            );
                            assert!(theme.popover.a > theme.button.a);
                            assert!(
                                (theme.popover.a - f32::from(p.popup_alpha()) / 255.).abs() < 0.01
                            );
                            assert!(theme.button_hover.a > theme.button.a);
                            // Test the actual composited popup even over a bright/dark
                            // unrelated component, rather than assuming the wallpaper.
                            let fg = gpui_kit::Rgba::from(theme.popover_foreground);
                            let bg = gpui_kit::Rgba::from(theme.popover);
                            let rgb = |r: f32, g: f32, b: f32| {
                                ((r * 255.).round() as u32) << 16
                                    | ((g * 255.).round() as u32) << 8
                                    | (b * 255.).round() as u32
                            };
                            for backing in [0., 1.] {
                                let blend = |v| v * bg.a + backing * (1. - bg.a);
                                assert!(
                                    crate::ui::contrast(
                                        rgb(fg.r, fg.g, fg.b),
                                        rgb(blend(bg.r), blend(bg.g), blend(bg.b))
                                    ) >= 4.5
                                );
                            }
                        }
                        assert_eq!(theme.button_primary, old.button_primary);
                        assert_eq!(theme.button_danger, old.button_danger);
                        assert_eq!(theme.button_success, old.button_success);
                        assert_eq!(theme.button_active, old.button_active);
                        assert_eq!(theme.button_secondary_hover, old.button_secondary_hover);
                        assert_eq!(theme.button_secondary_active, old.button_secondary_active);
                        assert_eq!(theme.button_foreground, old.button_foreground);
                        assert_eq!(theme.popover_foreground, old.popover_foreground);
                        assert_eq!(theme.list_active, old.list_active);
                        assert_eq!(theme.ring, old.ring);
                        assert_eq!(theme.background, old.background);
                    }
                }
            }
        }
    }

    #[test]
    fn recording_success_button_preserves_contrast_in_every_state() {
        for (mode, base) in [
            (JanusThemeMode::Light, Tokens::LIGHT),
            (JanusThemeMode::Dark, Tokens::DARK),
            (JanusThemeMode::Dark, Tokens::DARK_GRAY),
        ] {
            for hc in [false, true] {
                let t = base.with_appearance(0x7248c7, hc);
                let config = component_config(mode, t, 14, ControlSurfaces::default());
                let read = |slot: Option<gpui_kit::SharedString>| {
                    u32::from_str_radix(slot.unwrap().trim_start_matches('#'), 16).unwrap()
                };
                let colors = config.colors;
                let fg = read(colors.button_success_foreground);
                assert_eq!(read(colors.button_success.clone()), t.ok);
                for bg in [
                    colors.button_success,
                    colors.button_success_hover,
                    colors.button_success_active,
                ] {
                    assert!(crate::ui::contrast(fg, read(bg)) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn same_mode_appearance_changes_reach_component_controls() {
        for mode in [JanusThemeMode::Light, JanusThemeMode::Dark] {
            let base = Tokens::for_theme(mode);
            for hc in [false, true] {
                let mut t = base.with_appearance(0x7248c7, hc);
                if !hc {
                    t.set_window_background(base.surface);
                }
                assert_ne!(base.accent, t.accent);
                let config = component_config(mode, t, 17, ControlSurfaces::default());
                assert_eq!(config.font_size, Some(17.));
                let mut theme = Theme::default();
                theme.apply_config(&Rc::new(config));
                let cfg = serde_json::to_value(if theme.mode.is_dark() {
                    &*theme.dark_theme
                } else {
                    &*theme.light_theme
                })
                .unwrap();
                // Check the raw accent independently of the Kit alpha clamp.
                assert_eq!(
                    cfg["colors"]["list.active.background"],
                    format!("#{:06x}22", t.accent)
                );
                assert!((theme.list_active.a - 34. / 255.).abs() < 0.01);
                assert!(theme.list_hover.a < theme.list_active.a);
                for (slot, color) in [
                    ("background", t.background),
                    ("border", t.line),
                    ("primary.background", t.accent),
                    ("primary.foreground", t.accent_ink),
                    ("ring", t.accent),
                    ("selection.background", t.accent_soft),
                    ("muted.foreground", muted_for_controls(t)),
                ] {
                    assert_eq!(cfg["colors"][slot], format!("#{color:06x}"), "{slot}");
                }
            }
        }
    }
}
