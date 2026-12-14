use super::preferences::Tint;
use super::*;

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
        if en {
            "Background tint"
        } else {
            "背景色调"
        },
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
    input: [Option<Entity<InputState>>; 4],
    bad: [bool; 4],
}
impl Edits {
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
            Tint::Mist => recipes::tint_rgb("azure", 0x5284b9),
            Tint::Jade => recipes::tint_rgb("jade", 0x369678),
            Tint::Lilac => recipes::tint_rgb("violet", 0x9862bb),
            Tint::Sand => recipes::tint_rgb("amber", 0xc4914a),
            Tint::Rose => 0xc65778,
            Tint::Indigo => visual::COLORS[4],
            Tint::Red => visual::COLORS[6],
            Tint::Teal => visual::COLORS[8],
            Tint::Slate => recipes::tint_rgb("slate", 0x31363e),
            Tint::Custom => self.custom_background.unwrap_or(0x808080),
            _ => return None,
        })
    }
    // Arke's ground and paper, not its native alpha. The Windows contrast
    // probe and actual shell paint both use tinted_shell below.
    fn mica_paper(&self, t: Tokens) -> Option<(u32, u32)> {
        use crate::theme::material::{Material, PICKER};
        if self.contrast
            || self.tint_choice() != Tint::Default
            || PICKER.get(self.material) != Some(&Material::MicaAlt)
        {
            return None;
        }
        let (ground, paper) = if t.ink == Tokens::LIGHT.ink {
            (0xf3f3f3, 0xfbfbfb)
        } else if self.dark_gray {
            (0x1c1c1c, 0x272727)
        } else {
            (0x101012, 0x18191b)
        };
        // Rebuild from the reference pair, not the already-blended page.
        let ground = crate::ui::mix_rgb(paper, ground, u32::from(self.opacity.min(100)));
        Some((ground, paper))
    }

    // Keep opaque paper scoped to Settings, and never weaken accent legibility.
    pub(crate) fn settings_paper(&self, mut t: Tokens) -> Tokens {
        if let Some((ground, paper)) = self.mica_paper(t)
            && [t.ink, t.ink_muted, t.accent].into_iter().all(|fg| {
                [ground, paper]
                    .into_iter()
                    .all(|bg| crate::ui::contrast(fg, bg) >= 4.5)
            })
        {
            t.background = ground;
            t.surface = paper;
        }
        t
    }

    pub(crate) fn tinted_shell(&self, mut t: Tokens) -> Tokens {
        if self.contrast {
            return t;
        }
        if let Some((ground, _)) = self.mica_paper(t) {
            t.set_window_background(ground);
        } else if self.tint_choice() == Tint::Workspace {
            t.set_window_background(t.surface);
        } else if let Some(c) = self.hue() {
            let shell = wash(t, c, 24);
            t.set_window_background(crate::ui::mix_rgb(
                t.surface,
                shell,
                u32::from(self.opacity.min(100)),
            ));
        }
        t
    }
    pub(crate) fn tinted_material(&self) -> bool {
        !self.contrast && self.tint_choice() != Tint::Default
    }
    pub fn appearance_tokens(&self, mut t: Tokens) -> Tokens {
        // The caller already resolved System; previews pass their own base.
        if self.dark_gray && !self.contrast && t == Tokens::DARK {
            t = Tokens::DARK_GRAY;
        }
        if let Some(c) = self.hue() {
            // Preserve muted recipe and legacy values within their original
            // brightness band. Never apply an arbitrary saturated RGB verbatim.
            let legacy = self.tint.is_none()
                && [0, 8, 16].into_iter().all(|shift: u32| {
                    let value = (c >> shift) & 255;
                    if t.ink == Tokens::DARK.ink {
                        value <= 64
                    } else {
                        value >= 220
                    }
                });
            let candidate = if legacy { c } else { wash(t, c, 11) };
            if [t.ink, t.ink_muted, t.accent]
                .into_iter()
                .all(|ink| crate::ui::contrast(ink, candidate) >= 4.5)
            {
                t.set_window_background(candidate);
            }
        }
        if self.opacity < 100 && !self.contrast {
            t.blend_window_background(self.opacity);
        }
        let mut styled = t.with_appearance(self.accent_rgb(), self.contrast);
        styled.density = self.density;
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
            let hex = s.strip_prefix('#').unwrap_or(s);
            if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let color = u32::from_str_radix(hex, 16).ok()?;
            if i == 1 {
                self.follow_windows_accent = false;
                self.custom_accent = Some(color)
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
        _ => format!("#{:06X}", v.custom_background.unwrap_or(0x808080)),
    };
    let width = px(if i == 0 || i == 3 { 66. } else { 114. });
    if let Some(input) = &p.edits.input[i] {
        return div()
            .w(width)
            .border_1()
            .rounded_md()
            .border_color(rgb(if p.edits.bad[i] { t.danger } else { t.line }))
            .child(Input::new(input).aria_label(accessible_name))
            .into_any_element();
    }
    Button::new(("appearance-edit", i))
        .outline()
        .w(width)
        .label(label.clone())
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
        (true, true) => &["Solid", "Mica", "Acrylic", "Mica Alt", "Glass"],
        (true, false) => &["纯色", "Mica", "Acrylic", "Mica Alt", "玻璃"],
        (false, true) => &["Compact", "Standard", "Comfortable"],
        (false, false) => &["紧凑", "标准", "舒适"],
    };
    let v = &p.state.draft;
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
    fn default_mica_alt_neutralizes_only_shell_and_settings_paper() {
        use super::Tint;
        for (base, gray, ground, paper) in [
            (Tokens::LIGHT, true, 0xf3f3f3, 0xfbfbfb),
            (Tokens::DARK, false, 0x101012, 0x18191b),
            (Tokens::DARK, true, 0x1c1c1c, 0x272727),
        ] {
            let mut v = Values {
                material: 3,
                dark_gray: gray,
                ..Default::default()
            };
            let t = v.appearance_tokens(base);
            let shell = v.tinted_shell(t);
            let settings = v.settings_paper(t);
            assert_eq!(shell.background, ground);
            assert_eq!(shell.surface, t.surface);
            assert_eq!((settings.background, settings.surface), (ground, paper));
            assert_eq!(settings.status_surface(), t.status_surface());
            assert_eq!(settings.accent, t.accent);
            for bg in [ground, paper, settings.accent_soft] {
                for fg in [settings.ink, settings.ink_muted, settings.accent] {
                    assert!(crate::ui::contrast(fg, bg) >= 4.5);
                }
            }
            v.opacity = 50;
            let half = crate::ui::mix_rgb(paper, ground, 50);
            assert_eq!(v.tinted_shell(t).background, half);
            assert_eq!(v.settings_paper(t).background, half);
            v.opacity = 100;
            for m in [0, 1, 2, 4] {
                v.material = m;
                assert_eq!(v.tinted_shell(t), t);
                assert_eq!(v.settings_paper(t), t);
            }
            v.material = 3;
            v.contrast = true;
            assert_eq!(v.tinted_shell(t), t);
            assert_eq!(v.settings_paper(t), t);
            v.contrast = false;
            for tint in super::TINTS.into_iter().filter(|&x| x != Tint::Default) {
                v.tint = Some(tint);
                assert_eq!(v.settings_paper(t), t);
                assert_eq!(v.mica_paper(t), None);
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
    fn two_level_tint_limits_chroma_and_preserves_reading_surfaces() {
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
                    if v.hue().is_some() {
                        assert!(span(content.background) <= 11);
                    } else {
                        assert_eq!(content.background, base.background);
                    }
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
    fn material_roundtrip_preserves_requested_index() {
        let mut v = Values::default();
        for index in 0..=4 {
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
        v.material = 5;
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
        assert_ne!(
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
            assert_ne!(t.background, base.background);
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
            assert_eq!(v.appearance_tokens(base).background, base.surface);
            v.edit(3, "50%").unwrap();
            assert_ne!(v.appearance_tokens(base).background, base.background);
            assert_ne!(v.appearance_tokens(base).background, base.surface);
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
