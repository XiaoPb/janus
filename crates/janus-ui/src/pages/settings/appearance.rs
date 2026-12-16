use super::preferences::Tint;
use super::*;
use gpui_kit::base::input::{InputEvent, InputState};

// Fallbacks for optional theme recipes; never paint controls directly with these.
pub(super) const CUSTOM_BACKGROUND_DEFAULT: u32 = 0x808080;
const MIST_FALLBACK: u32 = 0x5284b9;
const JADE_FALLBACK: u32 = 0x369678;
const LILAC_FALLBACK: u32 = 0x9862bb;
const SAND_FALLBACK: u32 = 0xc4914a;
const SLATE_FALLBACK: u32 = 0x31363e;
const ROSE_TINT: u32 = 0xc65778;
const TINTS: [Tint; 13] = [
    Tint::Default,
    Tint::Accent,
    Tint::Workspace,
    Tint::Mist,
    Tint::Indigo,
    Tint::Lilac,
    Tint::Rose,
    Tint::Red,
    Tint::Sand,
    Tint::Jade,
    Tint::Teal,
    Tint::Slate,
    Tint::Custom,
];

pub(super) fn tint_picker(p: &Preferences, en: bool, cx: &mut Context<JanusApp>) -> AnyElement {
    let names = if en {
        [
            "Default",
            "Follow accent",
            "Workspace base",
            "Blue",
            "Indigo",
            "Violet",
            "Rose",
            "Red",
            "Amber",
            "Green",
            "Teal",
            "Graphite",
            "Custom",
        ]
    } else {
        [
            "默认",
            "跟随强调色",
            "与工作区同底色",
            "蓝色",
            "靛蓝",
            "紫色",
            "桃红",
            "红色",
            "琥珀",
            "绿色",
            "青色",
            "石墨",
            "自定义",
        ]
    };
    let current = p.state.draft.tint_choice();
    choice(
        "settings-background-tint",
        if en { "Frame tint" } else { "外框色调" },
        &names,
        TINTS.iter().position(|&v| v == current).unwrap_or(0),
        cx,
        |p, i| {
            p.edits.clear(2);
            p.state.draft.tint = Some(TINTS[i]);
        },
    )
}

// Project the source hue onto a neutral at theme brightness. The channel
// span, not raw RGB brightness, controls the strength of the wash.
fn wash(base: Tokens, color: u32, span: i32) -> u32 {
    let center = if base.ink == Tokens::DARK.ink {
        26
    } else {
        240
    };
    let channels = [
        (color >> 16) as i32,
        ((color >> 8) & 255) as i32,
        (color & 255) as i32,
    ];
    let [r, g, b] = channels;
    let y = (54 * r + 183 * g + 19 * b) / 256;
    let range = (r.max(g).max(b) - r.min(g).min(b)).max(40);
    channels.into_iter().fold(0, |rgb, c| {
        (rgb << 8) | (center + (c - y) * span / range).clamp(0, 255) as u32
    })
}

#[derive(Default)]
pub(super) struct Edits {
    pub(super) hue_drag: bool,
    frame_options: bool,
    input: [Option<Entity<InputState>>; 8],
    bad: [bool; 8],
}
impl Edits {
    pub(super) fn frame_options_open(&self) -> bool {
        self.frame_options || self.bad[3]
    }
    // The editor is live: keep partial input visible and editable, and never
    // clear the last valid draft merely because the group is collapsed.
    pub(super) fn toggle_frame_options(&mut self) -> Option<&Entity<InputState>> {
        if self.bad[3] {
            return self.input[3].as_ref();
        }
        self.frame_options = !self.frame_options;
        None
    }
    pub(super) fn invalid_mqtt_bubbles(&self) -> bool {
        self.bad[4..].contains(&true)
    }
    pub(super) fn invalid(&self) -> bool {
        self.bad.contains(&true)
    }
    pub(super) fn clear(&mut self, i: usize) {
        self.input[i] = None;
        self.bad[i] = false;
    }
}
impl Values {
    pub(super) fn tint_choice(&self) -> Tint {
        self.tint.unwrap_or(if self.custom_background.is_some() {
            Tint::Custom
        } else {
            Tint::Default
        })
    }
    fn hue(&self) -> Option<u32> {
        if self.contrast {
            return None;
        }
        Some(match self.tint_choice() {
            Tint::Accent => self.accent_rgb(),
            Tint::Mist => recipes::tint_rgb("azure", MIST_FALLBACK),
            Tint::Jade => recipes::tint_rgb("jade", JADE_FALLBACK),
            Tint::Lilac => recipes::tint_rgb("violet", LILAC_FALLBACK),
            Tint::Sand => recipes::tint_rgb("amber", SAND_FALLBACK),
            Tint::Rose => ROSE_TINT,
            Tint::Indigo => visual::COLORS[4],
            Tint::Red => visual::COLORS[6],
            Tint::Teal => visual::COLORS[8],
            Tint::Slate => recipes::tint_rgb("slate", SLATE_FALLBACK),
            Tint::Custom => self.custom_background.unwrap_or(CUSTOM_BACKGROUND_DEFAULT),
            _ => return None,
        })
    }
    // Only the title, navigation and gutters consume this copy. Never write
    // a shell wash to page, status, GPUI control or chart background tokens.
    pub(crate) fn tinted_shell(&self, mut t: Tokens) -> Tokens {
        use crate::theme::material::{Material, PICKER};
        if self.contrast {
            return t;
        }
        if self.tint_choice() == Tint::Workspace {
            t.set_window_background(t.surface);
        } else if let Some(c) = self.hue() {
            t.set_window_background(wash(t, c, 24));
        } else if PICKER.get(self.material) == Some(&Material::MicaAlt) {
            t.set_window_background(t.background);
        }
        if self.opacity < 100 {
            t.blend_window_background(self.opacity);
        }
        // A dark/light extreme in an explicit frame colour must not push
        // the entire workspace to a different palette. Adapt shell ink only.
        let adapt = |fg| {
            (0..=10)
                .map(|step| crate::ui::mix_rgb(fg, t.ink, step * 10))
                .find(|&c| crate::ui::contrast(c, t.background) >= 4.5)
                .unwrap_or(t.ink)
        };
        t.ink_muted = adapt(t.ink_muted);
        t.accent = adapt(t.accent);
        t
    }
    pub(crate) fn tinted_material(&self) -> bool {
        !self.contrast && self.tint_choice() != Tint::Default
    }
    pub fn appearance_tokens(&self, mut t: Tokens) -> Tokens {
        // The caller already resolved System; previews pass their own base.
        let dark = t == Tokens::DARK || t == Tokens::DARK_GRAY;
        if self.dark_gray && !self.contrast && t == Tokens::DARK {
            t = Tokens::DARK_GRAY;
        }
        let mut styled = t.with_appearance(self.accent_rgb(), self.contrast);
        styled.density = self.density;
        styled.mqtt_bubble_overrides = self.mqtt_bubbles.for_mode(dark);
        styled
    }
    fn edit(&mut self, i: usize, s: &str) -> Option<()> {
        let s = s.trim();
        if i == 3 {
            let n = s.strip_suffix('%').unwrap_or(s).trim();
            if !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            self.opacity = n.parse::<u8>().ok().filter(|&n| n <= 100)?;
        } else if i == 0 {
            if !s.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            self.size = s.parse().ok().filter(|v| (10..=24).contains(v))?;
        } else {
            if (4..8).contains(&i) && s.is_empty() {
                self.mqtt_bubbles.set(i - 4, None);
                return Some(());
            }
            let hex = s.strip_prefix('#').unwrap_or(s);
            if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let color = u32::from_str_radix(hex, 16).ok()?;
            if i == 1 {
                self.follow_windows_accent = false;
                self.custom_accent = Some(color)
            } else if (4..8).contains(&i) {
                self.mqtt_bubbles.set(i - 4, Some(color));
            } else {
                self.tint = Some(Tint::Custom);
                self.custom_background = Some(color)
            }
        }
        Some(())
    }
}
#[inline(never)]
pub(super) fn entry(
    i: usize,
    accessible_name: &'static str,
    p: &Preferences,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let v = &p.state.draft;
    let label = match i {
        0 => v.size.to_string(),
        3 => v.opacity.to_string(),
        1 => format!("#{:06X}", v.manual_accent_rgb()),
        4..=7 => {
            let index = i - 4;
            let base = if index >= 2 {
                Tokens::DARK
            } else {
                Tokens::LIGHT
            };
            format!(
                "#{:06X}",
                v.mqtt_bubbles
                    .get(index)
                    .unwrap_or_else(|| v.appearance_tokens(base).mqtt_bubble(index % 2 == 1).fill)
            )
        }
        _ => format!(
            "#{:06X}",
            v.custom_background.unwrap_or(CUSTOM_BACKGROUND_DEFAULT)
        ),
    };
    let width = px(if i == 0 || i == 3 {
        metrics::NUMERIC_WIDTH
    } else {
        metrics::HEX_WIDTH
    });
    if let Some(input) = &p.edits.input[i] {
        return div()
            .w(width)
            .border_1()
            .rounded(crate::ui::design::corner::MD)
            .border_color(rgb(if p.edits.bad[i] { t.danger } else { t.line }))
            .child(
                Styled::h(
                    regular_input(input).bordered(false),
                    px(control::FORM - 2. * space::HAIRLINE),
                )
                .aria_label(accessible_name),
            )
            .into_any_element();
    }
    regular_button(Button::new(("appearance-edit", i)))
        .outline()
        .w(width)
        .label(label.clone())
        .when(i == 3 || i >= 4, |button| {
            button.accessibility_label(format!("{accessible_name}: {label}"))
        })
        .on_click(cx.listener(move |app, _, window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(label.clone()));
            cx.subscribe_in(
                &input,
                window,
                move |app, input, event: &InputEvent, _, cx| {
                    let p = &mut app.preferences;
                    if matches!(event, InputEvent::Change)
                        && p.edits.input[i].as_ref() == Some(input)
                    {
                        p.edits.bad[i] = p.state.draft.edit(i, &input.read(cx).value()).is_none();
                        p.state.note = None;
                        cx.notify();
                    }
                },
            )
            .detach();
            let handle = input.read(cx).focus_handle(cx);
            window.on_next_frame(move |w, cx| w.focus(&handle, cx));
            app.preferences.edits.input[i] = Some(input);
            cx.notify();
        }))
        .into_any_element()
}
#[inline(never)]
pub(super) fn picker(
    material: bool,
    p: &Preferences,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let names: &[&'static str] = match (material, en) {
        (true, true) => &[
            "Solid",
            "Mica",
            "Acrylic",
            "Mica Alt",
            "Glass",
            "Transparent",
        ],
        (true, false) => &["纯色", "Mica", "Acrylic", "Mica Alt", "玻璃", "透明"],
        (false, true) => &["Compact", "Standard", "Comfortable"],
        (false, false) => &["紧凑", "标准", "舒适"],
    };
    let v = &p.state.draft;
    let names = if material && !cfg!(windows) {
        &names[..5]
    } else {
        names
    };
    let idx = if material {
        v.material
    } else {
        v.density as usize
    };
    let (id, title) = if material {
        (
            "settings-material",
            if en { "Material" } else { "窗口材质" },
        )
    } else {
        ("settings-density", if en { "Density" } else { "界面密度" })
    };
    choice(id, title, names, idx, cx, move |p, i| {
        if material {
            p.state.draft.material = i;
            p.state.draft.native_transparent = i == 5;
            p.state.draft.native_acrylic = crate::theme::material::PICKER.get(i)
                == Some(&crate::theme::material::Material::Acrylic);
        } else {
            if let Some(density) = crate::ui::ListDensity::ALL.get(i) {
                p.state.draft.density = *density;
            }
        }
    })
}
#[cfg(test)]
mod tests {
    use super::{Appearance, Tokens, Values};

    // Exercise the live tint menu, not just the portable family schema.
    #[test]
    fn material_matrix() {
        use super::{TINTS, Tint, recipes, visual};
        use crate::theme::material::{Material, PICKER, glass_stops, resolve};
        use crate::ui::{contrast, mix_rgb};

        for (tint, id) in [
            (Tint::Mist, "azure"),
            (Tint::Jade, "jade"),
            (Tint::Lilac, "violet"),
            (Tint::Sand, "amber"),
            (Tint::Slate, "slate"),
        ] {
            let v = Values {
                tint: Some(tint),
                ..Default::default()
            };
            let expected = recipes::tint_rgb(id, u32::MAX);
            assert_ne!(expected, u32::MAX);
            assert_eq!(v.hue(), Some(expected));
        }

        let mut minima = [f64::INFINITY; 3];
        let mut cases = 0;
        let mut verify = |v: Values, base: Tokens| {
            let Values {
                material,
                contrast: high,
                dark_gray,
                opacity,
                tint,
                ..
            } = v;
            let kind = PICKER[material];
            let t = v.appearance_tokens(base);
            let resolved = resolve(material, high);
            let shell = resolved.shell_tokens(v.tinted_shell(t));
            let paint = resolved.backdrop(&shell, opacity);
            let stops = if !high && kind == Material::Glass {
                assert_ne!(paint, shell.shell_backdrop());
                assert_ne!(resolved.frame(&shell), shell.line);
                glass_stops(&shell, opacity)
            } else {
                // Without a verified compositor even native requests are opaque.
                assert_eq!(paint, shell.shell_backdrop());
                assert_eq!(resolved.frame(&shell), shell.line);
                shell.shell_stops()
            };
            let mut check = |fg, bg, slot: usize| {
                let ratio = contrast(fg, bg);
                minima[slot] = minima[slot].min(ratio);
                assert!(
                    ratio >= [4.5, 7., 3.][slot],
                    "{kind:?} {tint:?} high={high} gray={dark_gray} opacity={opacity} #{fg:06x} / #{bg:06x}: {ratio}"
                );
            };
            for step in [0, 25, 50, 75, 100] {
                let bg = mix_rgb(stops[0], stops[1], step);
                for fg in [shell.ink, shell.ink_muted, shell.accent] {
                    check(fg, bg, high as usize);
                }
            }
            for bg in [
                t.surface,
                t.status_surface(),
                t.overlay(),
                t.accent_soft,
                t.surface_hover,
            ] {
                for fg in [t.ink, t.ink_muted, t.accent] {
                    check(fg, bg, high as usize);
                }
            }
            check(t.accent_ink, t.accent, high as usize);
            check(t.control_border(), t.surface, 2);
            for channel in t.chart_colors() {
                check(channel, t.surface, 2);
            }
            cases += 1;
        };
        for (base, dark_gray) in [
            (Tokens::LIGHT, false),
            (Tokens::DARK, false),
            (Tokens::DARK, true),
        ] {
            for high in [false, true] {
                for material in 0..PICKER.len() {
                    for tint in TINTS {
                        for opacity in [0, 50, 100] {
                            for accent in 0..visual::COLORS.len() {
                                let v = Values {
                                    material,
                                    dark_gray,
                                    contrast: high,
                                    accent,
                                    opacity,
                                    tint: Some(tint),
                                    custom_background: Some(0xff0088),
                                    follow_windows_accent: false,
                                    custom_accent: None,
                                    ..Default::default()
                                };
                                verify(v, base);
                            }
                        }
                    }
                }
            }
        }
        // Portable packages are not picker entries. Project just their RGB
        // inputs through the same custom controls, not a separate loader.
        for family in crate::theme::family::builtins().unwrap().into_values() {
            let rgb = |s: &str| u32::from_str_radix(&s[1..], 16).unwrap();
            for (base, variant) in [
                (Tokens::LIGHT, family.variants.light),
                (Tokens::DARK, family.variants.dark),
            ] {
                for material in 0..PICKER.len() {
                    for contrast in [false, true] {
                        verify(
                            Values {
                                material,
                                contrast,
                                opacity: 100,
                                tint: Some(Tint::Custom),
                                custom_background: Some(rgb(&variant.background)),
                                custom_accent: Some(rgb(&variant.accent)),
                                follow_windows_accent: false,
                                ..Default::default()
                            },
                            base,
                        );
                    }
                }
            }
        }
        eprintln!("{cases} material cases: minimum text / high / non-text {minima:?}");
    }

    #[test]
    fn frame_options_are_transient_and_invalid_input_stays_visible() {
        let mut edits = super::Edits::default();
        assert!(!edits.frame_options_open());
        edits.toggle_frame_options();
        assert!(edits.frame_options_open());
        edits.bad[3] = true;
        edits.toggle_frame_options();
        assert!(edits.frame_options_open() && edits.invalid());
        edits.bad[3] = false;
        edits.bad[0] = true;
        edits.toggle_frame_options();
        assert!(!edits.frame_options_open() && edits.invalid());
        edits.toggle_frame_options();
        assert!(edits.frame_options_open());
        assert!(!super::Edits::default().frame_options_open());
    }
    #[test]
    fn density_migrates_and_controls_row_spacing_without_recoloring() {
        use crate::ui::ListDensity;
        let mut data = serde_json::to_value(Values::default()).unwrap();
        data.as_object_mut().unwrap().remove("density");
        for flag in [true, false] {
            data["compact"] = flag.into();
            let v: Values = serde_json::from_value(data.clone()).unwrap();
            assert_eq!(
                v.density,
                if flag {
                    ListDensity::Compact
                } else {
                    ListDensity::Comfortable
                }
            );
        }
        for (density, expected) in ListDensity::ALL.into_iter().zip([4., 8., 10.]) {
            let v = Values {
                density,
                ..Values::default()
            };
            let loaded: Values = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
            for base in [Tokens::LIGHT, Tokens::DARK] {
                let t = loaded.appearance_tokens(base);
                assert_eq!(t.density.padding(8.), expected);
                assert_eq!(t.surface, base.surface);
            }
        }
    }
    #[test]
    fn dark_gray_follows_resolved_mode_and_respects_high_contrast() {
        use janus_services::ThemeMode::{Dark, Light};
        let mut v = Values {
            dark_gray: true,
            ..Values::default()
        };
        for (requested, system, expected) in [
            (0, Dark, Tokens::DARK_GRAY),
            (0, Light, Tokens::LIGHT),
            (1, Dark, Tokens::LIGHT),
            (2, Light, Tokens::DARK_GRAY),
        ] {
            v.theme = requested;
            let base = Tokens::for_theme(crate::resolve_theme(v.theme_mode(), system));
            let t = v.appearance_tokens(base);
            assert_eq!(t.surface, expected.surface);
            for bg in [
                t.surface,
                t.background,
                t.surface_hover,
                t.overlay(),
                t.chrome(),
                t.accent_soft,
            ] {
                for fg in [t.ink, t.ink_muted, t.accent] {
                    assert!(crate::ui::contrast(fg, bg) >= 4.5);
                }
            }
        }
        v.contrast = true;
        let hc = v.appearance_tokens(Tokens::DARK);
        v.dark_gray = false;
        assert_eq!(hc, v.appearance_tokens(Tokens::DARK));
        let mut old = serde_json::to_value(&v).unwrap();
        old.as_object_mut().unwrap().remove("dark_gray");
        assert_eq!(serde_json::from_value::<Values>(old).unwrap(), v);
    }
    #[test]
    fn workspace_is_neutral_across_materials_tints_and_accents() {
        use super::Tint;
        for (base, gray, ground, paper) in [
            (Tokens::LIGHT, false, 0xf3f3f3, 0xfbfbfb),
            (Tokens::DARK, false, 0x101012, 0x18191b),
            (Tokens::DARK, true, 0x1c1c1c, 0x272727),
        ] {
            for material in 0..=4 {
                for tint in super::TINTS {
                    for opacity in [0, 50, 100] {
                        let mut v = Values {
                            material,
                            dark_gray: gray,
                            tint: Some(tint),
                            custom_background: Some(0xff0088),
                            opacity,
                            ..Default::default()
                        };
                        let before = v.appearance_tokens(base);
                        let shell = v.tinted_shell(before);
                        v.custom_accent = Some(0x00a64e);
                        let after = v.appearance_tokens(base);
                        let other = v.tinted_shell(after);
                        assert_eq!(
                            (before.background, before.surface, before.status_surface()),
                            (ground, paper, ground)
                        );
                        assert_ne!(before.accent, after.accent);
                        assert_ne!(before.accent_soft, after.accent_soft);
                        let mut normalized = after;
                        normalized.accent = before.accent;
                        normalized.accent_ink = before.accent_ink;
                        normalized.accent_soft = before.accent_soft;
                        assert_eq!(normalized, before);
                        if tint == Tint::Accent && opacity > 0 {
                            assert_ne!(shell.background, other.background);
                        } else {
                            assert_eq!(shell.background, other.background);
                        }
                        if tint == Tint::Workspace {
                            assert_eq!(shell.background, paper);
                        }
                        if tint == Tint::Default && opacity == 100 {
                            assert_eq!(shell.background, ground);
                        }
                        for t in [before, after, shell, other] {
                            for fg in [t.ink, t.ink_muted, t.accent] {
                                for bg in [t.background, t.surface, t.status_surface()] {
                                    assert!(
                                        crate::ui::contrast(fg, bg) >= 4.5,
                                        "{fg:06x} on {bg:06x}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn named_tints_are_distinct_and_independent_of_theme_mode() {
        use super::Tint;
        let mut colors = std::collections::HashSet::new();
        let mut v = Values {
            theme: 2,
            material: 3,
            custom_accent: Some(0xaabbcc),
            custom_background: Some(0xccbb00),
            ..Values::default()
        };
        for tint in [
            Tint::Mist,
            Tint::Jade,
            Tint::Lilac,
            Tint::Sand,
            Tint::Rose,
            Tint::Slate,
        ] {
            v.tint = Some(tint);
            let coat = v.tinted_shell(v.appearance_tokens(Tokens::DARK));
            assert!(colors.insert(coat.background));
            assert_eq!(
                (v.theme, v.material, v.accent_rgb(), v.custom_background),
                (2, 3, 0xaabbcc, Some(0xccbb00))
            );
        }
    }
    #[test]
    fn tint_snapshot_apply_discard_and_legacy_rgb() {
        use super::{Drafts, MemoryOnly, Tint};
        let mut state = Drafts::default();
        state.draft.edit(2, "#ff00aa").unwrap();
        state.draft.opacity = 73;
        state.apply(&mut MemoryOnly).unwrap();
        for tint in super::TINTS {
            state.draft.tint = Some(tint);
            if state.dirty(Appearance) {
                state.apply(&mut MemoryOnly).unwrap();
            }
            state.reset();
            state.discard();
            let saved = serde_json::to_value(&state.applied).unwrap();
            let loaded: Values = serde_json::from_value(saved).unwrap();
            assert_eq!(loaded, state.draft);
            assert_eq!(loaded.tint_choice(), tint);
            assert_eq!(loaded.custom_background, Some(0xff00aa));
            assert_eq!(loaded.opacity, 73);
        }
        let mut old = serde_json::to_value(state.applied).unwrap();
        old.as_object_mut().unwrap().remove("tint");
        let legacy: Values = serde_json::from_value(old).unwrap();
        assert_eq!(legacy.tint_choice(), Tint::Custom);
        assert_ne!(legacy.appearance_tokens(Tokens::LIGHT).background, 0xff00aa);
    }
    #[test]
    fn only_shell_tint_has_chroma_and_reading_surfaces_are_protected() {
        use super::Tint;
        let span = |c: u32| {
            let rgb = [c >> 16, (c >> 8) & 255, c & 255];
            rgb.iter().max().unwrap() - rgb.iter().min().unwrap()
        };
        for base in [Tokens::LIGHT, Tokens::DARK] {
            for tint in super::TINTS {
                for c in [0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0] {
                    let mut v = Values {
                        tint: Some(tint),
                        custom_background: Some(c),
                        custom_accent: Some(c),
                        ..Values::default()
                    };
                    let content = v.appearance_tokens(base);
                    let shell = v.tinted_shell(content);
                    assert_eq!(content.surface, base.surface);
                    assert_eq!(content.background, base.background);
                    assert_eq!(content.status_surface(), base.status_surface());
                    assert!(span(shell.background) <= 24);
                    if tint == Tint::Workspace {
                        assert_eq!(shell.background, base.surface);
                    }
                    if matches!(tint, Tint::Custom | Tint::Accent) && c == 0xff0000 {
                        assert!(span(shell.background) > span(content.background));
                    }
                    for bg in [content.background, shell.background] {
                        for ink in [content.ink, content.ink_muted] {
                            assert!(crate::ui::contrast(ink, bg) >= 4.5);
                        }
                    }
                    v.contrast = true;
                    assert!(!v.tinted_material());
                    assert_eq!(
                        v.tinted_shell(v.appearance_tokens(base)).background,
                        base.background
                    );
                }
            }
        }
    }
    #[test]
    fn old_acrylic_requests_need_confirmation_before_desktop_blur() {
        let mut v = Values {
            material: 2,
            ..Values::default()
        };
        for consent in [false, true] {
            v.native_acrylic = consent;
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(json.contains("native_acrylic"), consent);
            let restored: Values = serde_json::from_str(&json).unwrap();
            assert_eq!(restored.material, 2);
            assert_eq!(restored.native_acrylic, consent);
        }
    }

    #[test]
    fn material_roundtrip_preserves_requested_index() {
        let mut v = Values::default();
        for index in 0..crate::theme::material::PICKER.len() {
            v.material = index;
            assert!(
                v.validate(super::super::preferences::Section::Appearance)
                    .is_ok()
            );
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(
                serde_json::from_str::<Values>(&json).unwrap().material,
                index
            );
        }
        v.material = crate::theme::material::PICKER.len();
        assert!(
            v.validate(super::super::preferences::Section::Appearance)
                .is_err()
        );
    }
    #[test]
    fn invalid_edits_keep_previous_value() {
        let mut v = Values::default();
        for s in ["10", "24"] {
            assert!(v.edit(0, s).is_some())
        }
        for s in ["9", "25", "10.2", "-2", ""] {
            assert!(v.edit(0, s).is_none());
            assert_eq!(v.size, 24);
        }
        assert!(v.edit(1, "#123AbC").is_some());
        for s in ["123", "+12345", "ffgfff", "#00000000"] {
            assert!(v.edit(1, s).is_none());
            assert_eq!(v.accent_rgb(), 0x123abc);
        }
    }
    #[test]
    fn earlier_snapshot_and_theme_fallback() {
        let old = serde_json::to_string(&Values::default()).unwrap();
        assert!(!old.contains("custom_"));
        let mut v: Values = serde_json::from_str(&old).unwrap();
        v.edit(2, "#e8ebf1").unwrap();
        assert_eq!(v.custom_background, Some(0xe8ebf1));
        assert_ne!(v.appearance_tokens(Tokens::LIGHT).background, 0xe8ebf1);
        assert_eq!(
            v.appearance_tokens(Tokens::DARK).background,
            Tokens::DARK.background
        );
        v.contrast = true;
        assert_eq!(
            v.appearance_tokens(Tokens::LIGHT).background,
            Tokens::LIGHT.background
        );
        v.custom_accent = Some(0x1000000);
        assert!(v.validate(Appearance).is_err());
    }

    #[test]
    fn saturated_background_keeps_a_visible_tint_and_readable_text() {
        let mut v = Values::default();
        v.edit(2, "#ff00a0").unwrap();
        for base in [Tokens::LIGHT, Tokens::DARK] {
            let t = v.appearance_tokens(base);
            assert_eq!(t.background, base.background);
            assert_ne!(v.tinted_shell(t).background, base.background);
            assert_ne!(t.background, base.surface);
            for ink in [t.ink, t.ink_muted, t.accent] {
                assert!(crate::ui::contrast(ink, t.background) >= 4.5);
            }
        }
        assert_eq!(v.custom_background, Some(0xff00a0));
    }
    #[test]
    fn opacity_roundtrips_and_blends_only_window_background() {
        let mut old = serde_json::to_value(Values::default()).unwrap();
        old.as_object_mut().unwrap().remove("opacity");
        let mut v: Values = serde_json::from_value(old).unwrap();
        assert_eq!(v.opacity, 100);
        for base in [Tokens::LIGHT, Tokens::DARK] {
            v.edit(3, "100%").unwrap();
            assert_eq!(v.appearance_tokens(base).background, base.background);
            v.edit(3, "0").unwrap();
            assert_eq!(
                v.tinted_shell(v.appearance_tokens(base)).background,
                base.surface
            );
            v.edit(3, "50%").unwrap();
            assert_eq!(v.appearance_tokens(base).background, base.background);
            let shell = v.tinted_shell(v.appearance_tokens(base));
            assert_ne!(shell.background, base.background);
            assert_ne!(shell.background, base.surface);
            v.contrast = true;
            assert_eq!(v.appearance_tokens(base).background, base.background);
            v.contrast = false;
        }
        for invalid in ["-1", "101", "88.5", "%", "100%%", ""] {
            assert!(v.edit(3, invalid).is_none());
            assert_eq!(v.opacity, 50);
        }
        assert_eq!(
            v,
            serde_json::from_str::<Values>(&serde_json::to_string(&v).unwrap()).unwrap()
        );
        v.opacity = 101;
        assert!(v.validate(Appearance).is_err());
    }
}

#[::core::prelude::v1::test]
fn mqtt_bubble_hex_edits_only_touch_the_selected_mode_and_direction() {
    let mut values = Values::default();
    assert!(values.edit(4, "#123456").is_some());
    assert!(values.edit(7, "FEDCBA").is_some());
    assert_eq!(
        values
            .appearance_tokens(Tokens::LIGHT)
            .mqtt_bubble_overrides,
        [Some(0x123456), None]
    );
    values.dark_gray = true;
    assert_eq!(
        values.appearance_tokens(Tokens::DARK).mqtt_bubble_overrides,
        [None, Some(0xfedcba)]
    );
    assert!(values.edit(4, "#xyz789").is_none());
    assert_eq!(values.mqtt_bubbles.get(0), Some(0x123456));
    assert!(values.edit(4, "").is_some());
    assert_eq!(values.mqtt_bubbles.get(0), None);
    assert_eq!(values.mqtt_bubbles.get(3), Some(0xfedcba));
}
