//! Sample only while following Windows, once per second on the existing UI tick.
//! The UI thread shares one snapshot across kit controls, shell tint and content.
use super::Values;
use std::cell::Cell;

thread_local! {
    // Outer None means we haven't queried yet; inner None means unavailable.
    static SAMPLE: Cell<Option<Option<u32>>> = const { Cell::new(None) };
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn read_windows() -> Option<u32> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let color = UISettings::new()
        .ok()?
        .GetColorValue(UIColorType::Accent)
        .ok()?;
    Some(u32::from_be_bytes([0, color.R, color.G, color.B]))
}

#[cfg(all(windows, not(test)))]
use read_windows as read;

#[cfg(any(not(windows), test))]
fn read() -> Option<u32> {
    None
}

impl Values {
    pub fn windows_accent_rgb(&self) -> Option<u32> {
        SAMPLE.get().unwrap_or_else(|| {
            let rgb = read();
            SAMPLE.set(Some(rgb));
            rgb
        })
    }

    pub fn accent_rgb(&self) -> u32 {
        if self.follow_windows_accent
            && let Some(rgb) = self.windows_accent_rgb()
        {
            return rgb;
        }
        self.manual_accent_rgb()
    }

    pub(crate) fn refresh_system_accent(&self) -> bool {
        if !self.follow_windows_accent {
            return false;
        }
        let next = Some(read());
        SAMPLE.replace(next) != next
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Appearance, Drafts, MemoryOnly, Tokens, preferences::Tint};
    use super::*;

    #[test]
    fn system_accent_preserves_manual_value_and_handles_loss() {
        let mut d = Drafts::default();
        d.draft.custom_accent = Some(0x112233);
        d.apply(&mut MemoryOnly).unwrap();
        let old = serde_json::to_value(&d.applied).unwrap();
        assert!(old.get("follow_windows_accent").is_none());
        assert!(
            !serde_json::from_value::<Values>(old)
                .unwrap()
                .follow_windows_accent
        );
        SAMPLE.set(Some(Some(0xabcdef)));
        assert!(!d.applied.refresh_system_accent());
        d.draft.follow_windows_accent = true;
        assert!(d.dirty(Appearance));
        assert_eq!(d.applied.accent_rgb(), 0x112233);
        d.apply(&mut MemoryOnly).unwrap();
        let saved = serde_json::to_string(&d.applied).unwrap();
        let v: Values = serde_json::from_str(&saved).unwrap();
        assert!(v.follow_windows_accent);
        assert_eq!(v.accent_rgb(), 0xabcdef);
        assert_eq!(v.manual_accent_rgb(), 0x112233);
        assert!(v.refresh_system_accent());
        assert_eq!(v.accent_rgb(), 0x112233);
        assert!(!v.refresh_system_accent());
        assert_eq!(serde_json::to_string(&v).unwrap(), saved);
        SAMPLE.set(None);
    }

    #[test]
    fn system_accent_drives_tokens_and_follow_accent_backdrop() {
        let mut v = Values {
            follow_windows_accent: true,
            tint: Some(Tint::Accent),
            custom_accent: Some(0x123456),
            ..Values::default()
        };
        for base in [Tokens::LIGHT, Tokens::DARK] {
            for high in [false, true] {
                v.contrast = high;
                for color in [0, 0xffffff, 0xffff00, 0xff0000, 0x00ff33, 0x0000ff] {
                    SAMPLE.set(Some(Some(color)));
                    let manual = Values {
                        follow_windows_accent: false,
                        custom_accent: Some(color),
                        ..v.clone()
                    };
                    let t = v.appearance_tokens(base);
                    let expected = manual.appearance_tokens(base);
                    assert_eq!(t, expected);
                    assert_eq!(v.tinted_shell(t), manual.tinted_shell(expected));
                    for bg in [t.background, t.surface, t.accent_soft] {
                        assert!(crate::ui::contrast(t.accent, bg) >= if high { 7. } else { 4.5 });
                    }
                }
            }
        }
        SAMPLE.set(None);
    }
}
