use super::*;

#[derive(Default)]
pub(super) struct Edits {
    input: [Option<Entity<InputState>>; 4],
    bad: [bool; 4],
}
impl Edits {
    pub(super) fn bad_custom(&self) -> bool {
        self.bad[1..].contains(&true)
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
    pub fn appearance_tokens(&self, mut t: Tokens) -> Tokens {
        // Preserve the theme's text contrast in system, light, dark and high contrast modes.
        if let Some(bg) = self
            .custom_background
            .filter(|&bg| bg <= 0xffffff && !self.contrast)
        {
            // Prefer the requested RGB verbatim. For saturated or midtone
            // colors, tint toward a readable surface instead of silently
            // rejecting the whole color when just one channel is out of range.
            let dark = t.ink == Tokens::DARK.ink;
            let channels = [bg >> 16, (bg >> 8) & 255, bg & 255];
            let opposite = if dark {
                channels.iter().all(|&c| c >= 220)
            } else {
                channels.iter().all(|&c| c <= 64)
            };
            if !opposite {
                for weight in (0..=100).step_by(5) {
                    let candidate = crate::ui::mix_rgb(bg, t.surface, weight);
                    if [t.ink, t.ink_muted, t.accent]
                        .iter()
                        .all(|&ink| crate::ui::contrast(ink, candidate) >= 4.5)
                    {
                        t.set_window_background(candidate);
                        break;
                    }
                }
            }
        }
        if self.opacity < 100 && !self.contrast {
            t.blend_window_background(self.opacity);
        }
        t.with_appearance(self.accent_rgb(), self.contrast)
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
                self.custom_accent = Some(color)
            } else {
                self.custom_background = Some(color)
            }
        }
        Some(())
    }
}
#[inline(never)]
pub(super) fn entry(
    i: usize,
    p: &Preferences,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let v = &p.state.draft;
    let label = match i {
        0 => v.size.to_string(),
        3 => v.opacity.to_string(),
        1 => format!("#{:06X}", v.accent_rgb()),
        _ => format!("#{:06X}", v.custom_background.unwrap_or(t.background)),
    };
    let width = px(if i == 0 || i == 3 { 66. } else { 114. });
    if let Some(input) = &p.edits.input[i] {
        return div()
            .w(width)
            .border_1()
            .rounded_md()
            .border_color(rgb(if p.edits.bad[i] { t.danger } else { t.line }))
            .child(Input::new(input).aria_label(
                [
                    "px",
                    "Accent #RRGGBB",
                    "Background #RRGGBB",
                    "Background opacity %",
                ][i],
            ))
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
        (false, true) => &["Comfortable", "Compact"],
        (false, false) => &["舒适", "紧凑"],
    };
    let v = &p.state.draft;
    let idx = if material {
        v.material
    } else {
        usize::from(v.compact)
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
            p.state.draft.compact = i == 1;
        }
    })
}
#[cfg(test)]
mod tests {
    use super::{Appearance, Tokens, Values};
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
        assert_eq!(v.appearance_tokens(Tokens::LIGHT).background, 0xe8ebf1);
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
