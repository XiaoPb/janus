//! Sample only while following Windows, once per second on the existing UI tick.
//! The UI thread shares one snapshot across kit controls, shell tint and content.
use super::Values;
use std::cell::Cell;

thread_local! {
    // Outer None means we haven't queried yet; inner None means unavailable.
    static SAMPLE: Cell<Option<Option<u32>>> = const { Cell::new(None) };
}

#[cfg(all(windows, not(test)))]
fn read() -> Option<u32> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let color = UISettings::new()
        .ok()?
        .GetColorValue(UIColorType::Accent)
        .ok()?;
    Some(u32::from_be_bytes([0, color.R, color.G, color.B]))
}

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
