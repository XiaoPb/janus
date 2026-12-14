//! Windows material provider. The locked renderer binds its premultiplied swap chain
//! or fails creation. A style bit alone is not proof of compositor output.
use super::{Backdrop, Material, Provider, Resolution, resolve};
use crate::ui::{Tokens, contrast, mix_rgb};
use gpui_kit::{Window, WindowBackgroundAppearance as Appearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};
use windows::{
    UI::ViewManagement::{AccessibilitySettings, UISettings},
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::*,
        UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_NOREDIRECTIONBITMAP},
    },
};

#[derive(Default)]
pub(super) struct State {
    checked: Option<(Instant, Key)>,
    original_dark: Option<i32>,
    pending_clear: bool,
    alpha_clear: bool,
    last_report: Option<(Key, Capabilities, Option<i32>, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    hwnd: isize,
    target: i32,
    dark: bool,
    alpha: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Capabilities {
    ex_style: u32,
    composition: bool,
    high_contrast: Option<bool>,
    effects: Option<bool>,
}

impl Capabilities {
    fn allowed(self) -> bool {
        self.ex_style & WS_EX_NOREDIRECTIONBITMAP.0 != 0
            && self.composition
            && self.high_contrast == Some(false)
            && self.effects == Some(true)
    }
    fn read(hwnd: HWND) -> Self {
        // SAFETY: a live, borrowed GPUI window, never looked up by process name or foreground focus.
        unsafe {
            Self {
                ex_style: GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                composition: DwmIsCompositionEnabled().is_ok_and(|v| v.as_bool()),
                high_contrast: AccessibilitySettings::new()
                    .and_then(|a| a.HighContrast())
                    .ok(),
                effects: UISettings::new()
                    .and_then(|s| s.AdvancedEffectsEnabled())
                    .ok(),
            }
        }
    }
}

fn allowed_target(material: Material, high: bool, probe: bool) -> Option<i32> {
    if high || (!probe && material != Material::MicaAlt) {
        return None;
    }
    target(material)
}

fn target(material: Material) -> Option<i32> {
    match material {
        Material::Mica => Some(DWMSBT_MAINWINDOW.0),
        Material::Acrylic => Some(DWMSBT_TRANSIENTWINDOW.0),
        Material::MicaAlt => Some(DWMSBT_TABBEDWINDOW.0),
        _ => None,
    }
}

// Bound the shell tint against black and white, not just a sample wallpaper.
// Both the lightest and darkest possible backgrounds must stay on the same
// side of each text color. No budget means an opaque application backdrop.
fn alpha(t: &Tokens, opacity: u8) -> Option<u8> {
    let budget = 8 + (100 - u32::from(opacity.min(100))) / 5;
    for amount in (1..=budget).rev() {
        let low = mix_rgb(t.background, 0, amount);
        let high = mix_rgb(t.background, 0xffffff, amount);
        if [t.ink, t.ink_muted, t.accent].iter().all(|&fg| {
            (contrast(fg, 0) < contrast(low, 0) || contrast(fg, 0) > contrast(high, 0))
                && contrast(fg, low) >= 4.5
                && contrast(fg, high) >= 4.5
        }) {
            return Some(255 - (255 * amount / 100) as u8);
        }
    }
    None
}

// Mica Alt is already tinted by Windows. A second 92-95% application
// coat used to erase almost all of its remaining spatial colour variation.
// Preserve the main ink, including the translucent tab hover, and adapt
// only the secondary shell colours rather than sacrificing the whole layer.
fn mica_alt_alpha(t: &Tokens, opacity: u8) -> Option<u8> {
    let budget = 30 + (100 - u32::from(opacity.min(100))) / 10;
    for amount in (1..=budget).rev() {
        let a = 255 - (255 * amount / 100) as u8;
        let [low, high] = extremes(t.background, a);
        if readable(t.ink, low, high, 4.5)
            && readable(t.ink, mix_rgb(low, t.ink, 6), mix_rgb(high, t.ink, 6), 4.5)
        {
            return Some(a);
        }
    }
    None
}

// Premultiplied 8-bit background over any system colour. Round each bound
// outwards, including the upper bound of the quantized alpha itself.
fn extremes(bg: u32, a: u8) -> [u32; 2] {
    let a = u32::from(a);
    let bound = |shift: u32| {
        let c = (bg >> shift) & 255;
        [
            (c * a / 255) << shift,
            ((c * a).div_ceil(255) + 255 - a) << shift,
        ]
    };
    let [r, g, b] = [16, 8, 0].map(bound);
    [r[0] | g[0] | b[0], r[1] | g[1] | b[1]]
}

fn readable(fg: u32, low: u32, high: u32, threshold: f64) -> bool {
    (contrast(fg, 0) < contrast(low, 0) || contrast(fg, 0) > contrast(high, 0))
        && contrast(fg, low) >= threshold
        && contrast(fg, high) >= threshold
}

pub(super) fn shell_tokens(mut t: Tokens, a: u8) -> Tokens {
    let [low, high] = extremes(t.background, a);
    let adapt = |fg, threshold| {
        (0..10)
            .map(|step| mix_rgb(fg, t.ink, step * 10))
            .find(|&c| readable(c, low, high, threshold))
            .unwrap_or(t.ink)
    };
    t.ink_muted = adapt(t.ink_muted, 4.5);
    t.accent = adapt(t.accent, 4.5);
    t.ok = adapt(t.ok, 3.);
    t.rail_violet = adapt(t.rail_violet, 3.);
    t
}

fn get(hwnd: HWND, attr: DWMWINDOWATTRIBUTE) -> Option<i32> {
    let mut value = 0i32;
    // SAFETY: both queried attributes use a four-byte BOOL or enum.
    unsafe { DwmGetWindowAttribute(hwnd, attr, (&raw mut value).cast(), 4) }.ok()?;
    Some(value)
}

fn set(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: i32) -> bool {
    // SAFETY: DWM copies the four-byte input synchronously.
    unsafe { DwmSetWindowAttribute(hwnd, attr, (&raw const value).cast(), 4) }.is_ok()
        && get(hwnd, attr) == Some(value)
}

impl State {
    fn clear(&mut self, window: &Window, hwnd: HWND) {
        if !self.pending_clear {
            return;
        }
        self.alpha_clear = false;
        window.set_background_appearance(Appearance::Opaque);
        // GPUI Opaque clears the accent policy, not SYSTEMBACKDROP_TYPE.
        let cleared = set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE.0);
        let restored = self
            .original_dark
            .is_none_or(|value| set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, value));
        if cleared && restored {
            self.original_dark = None;
            self.pending_clear = false;
        }
    }

    fn request(&mut self, window: &Window, hwnd: HWND, key: Key, caps: Capabilities) -> bool {
        let current = get(hwnd, DWMWA_SYSTEMBACKDROP_TYPE);
        let dark = get(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE);
        if !caps.allowed() || current.is_none() || dark.is_none() {
            return false;
        }
        if self.alpha_clear && current == Some(key.target) && dark == Some(key.dark.into()) {
            return true;
        }
        self.original_dark = self.original_dark.or(dark);
        self.pending_clear = true;
        if !set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, key.dark.into()) {
            return false;
        }
        // Both variants request an alpha clear. For desktop Acrylic override
        // the preliminary Mica attribute synchronously before the next paint;
        // never use Blurred (legacy private ACCENT policy).
        window.set_background_appearance(if key.target == DWMSBT_TABBEDWINDOW.0 {
            Appearance::MicaAltBackdrop
        } else {
            Appearance::MicaBackdrop
        });
        self.alpha_clear = true;
        set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, key.target)
    }
}

impl Backdrop {
    pub(crate) fn sync(
        &mut self,
        window: &Window,
        index: usize,
        high: bool,
        opacity: u8,
        t: &Tokens,
        dark: bool,
    ) {
        let base = resolve(index, high);
        let desired = allowed_target(base.requested, high, super::probe_enabled());
        if desired.is_none() && !self.native.pending_clear {
            self.resolved = None;
            self.native.checked = None;
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            self.resolved = Some(base);
            self.native.checked = None;
            return;
        };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            self.resolved = Some(base);
            return;
        };
        let hwnd = HWND(raw.hwnd.get() as *mut _);
        // State is scoped to this JanusApp/window. Don't transfer a prior HWND's defaults.
        if self
            .native
            .checked
            .is_some_and(|(_, k)| k.hwnd != raw.hwnd.get())
        {
            self.native = State::default();
        }
        let key = Key {
            hwnd: raw.hwnd.get(),
            target: desired.unwrap_or(DWMSBT_NONE.0),
            dark,
            alpha: if desired == Some(DWMSBT_TABBEDWINDOW.0) {
                mica_alt_alpha(t, opacity)
            } else {
                alpha(t, opacity)
            }
            .unwrap_or(255),
        };
        if self.native.checked.is_some_and(|(at, previous)| {
            key == previous && at.elapsed() < Duration::from_millis(800)
        }) {
            return;
        }
        self.native.checked = Some((Instant::now(), key));
        let caps = Capabilities::read(hwnd);
        let accepted =
            desired.is_some() && key.alpha < 255 && self.native.request(window, hwnd, key, caps);
        if !accepted {
            self.native.clear(window, hwnd);
        }
        self.resolved = Some(if accepted {
            Resolution {
                effective: base.requested,
                provider: Provider::SystemRequested(key.alpha),
                fallback: None,
                ..base
            }
        } else {
            base
        });
        let report = (key, caps, get(hwnd, DWMWA_SYSTEMBACKDROP_TYPE), accepted);
        if super::probe_enabled() && self.native.last_report != Some(report) {
            eprintln!(
                "Janus backdrop probe (request, capabilities, DWM readback, accepted; pixels unverified): {report:?}"
            );
            self.native.last_report = Some(report);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_mica_alt_can_leave_probe_mode() {
        for probe in [false, true] {
            assert_eq!(
                super::super::PICKER.map(|m| allowed_target(m, true, probe)),
                [None; 5]
            );
        }
        assert_eq!(
            super::super::PICKER.map(|m| allowed_target(m, false, false)),
            [None, None, None, Some(4), None]
        );
        assert_eq!(
            super::super::PICKER.map(|m| allowed_target(m, false, true)),
            [None, Some(2), Some(3), Some(4), None]
        );
    }

    #[test]
    fn capability_policy_fails_closed() {
        let ok = Capabilities {
            ex_style: WS_EX_NOREDIRECTIONBITMAP.0,
            composition: true,
            high_contrast: Some(false),
            effects: Some(true),
        };
        assert!(ok.allowed());
        for blocked in [
            Capabilities { ex_style: 0, ..ok },
            Capabilities {
                composition: false,
                ..ok
            },
            Capabilities {
                high_contrast: Some(true),
                ..ok
            },
            Capabilities {
                high_contrast: None,
                ..ok
            },
            Capabilities {
                effects: Some(false),
                ..ok
            },
            Capabilities {
                effects: None,
                ..ok
            },
        ] {
            assert!(!blocked.allowed());
        }
    }
    #[test]
    fn mica_alt_preserves_visible_system_contribution_and_safe_ink() {
        for t in [Tokens::LIGHT, Tokens::DARK] {
            for opacity in [0, 50, 100] {
                let a = mica_alt_alpha(&t, opacity).unwrap();
                assert!((153..=179).contains(&a), "{a}");
                let shell = shell_tokens(t, a);
                let [lo, hi] = extremes(t.background, a);
                for fg in [shell.ink, shell.ink_muted, shell.accent] {
                    assert!(readable(fg, lo, hi, 4.5));
                }
                for fg in [shell.ok, shell.rail_violet] {
                    assert!(readable(fg, lo, hi, 3.));
                }
                assert_eq!(shell.background, t.background);
                assert_eq!(shell.surface, t.surface);
                assert_eq!(shell.status_surface(), t.status_surface());
                assert!(contrast(shell.accent, shell.accent_soft) >= 4.5);
                assert_eq!(resolve(3, true).shell_tokens(t), t);
                assert_eq!(resolve(3, false).shell_tokens(t), t);
            }
            let mut invalid = t;
            invalid.background = t.ink;
            assert_eq!(mica_alt_alpha(&invalid, 100), None);
        }
    }

    #[test]
    fn mapping_and_tint_are_bounded() {
        assert_eq!(
            super::super::PICKER.map(target),
            [None, Some(2), Some(3), Some(4), None]
        );
        for mut t in [Tokens::LIGHT, Tokens::DARK] {
            for opacity in [0, 50, 100] {
                assert!(matches!(alpha(&t, opacity), Some(180..=254)));
            }
            t.background = t.ink;
            assert_eq!(alpha(&t, 100), None);
        }
    }
}
