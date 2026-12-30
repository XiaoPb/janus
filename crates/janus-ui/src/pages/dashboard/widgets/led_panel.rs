//! Multi-field read-only LED panel. Each state comes from the same record,
//! never from a previous sample, text coercion or a command sent to a device.
use super::*;
use gpui_kit::component::tooltip::Tooltip;

const LIMIT: usize = 16;
const LABEL_LIMIT: usize = 64;
const LAMP_DIAMETER: f32 = control::ICON_COMPACT - space::XXS;
const TILE_W: f32 = 92.;
const TILE_H: f32 = control::FORM * 2.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LampColor {
    #[default]
    Green,
    Accent,
    Amber,
    Red,
}

impl LampColor {
    fn token(self, t: Tokens) -> u32 {
        match self {
            Self::Green => t.ok,
            Self::Accent => t.accent,
            Self::Amber => t.warn,
            Self::Red => t.danger,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub label: String,
    pub color: LampColor,
    pub bit: Option<u8>,
    pub invert: bool,
}

impl Entry {
    pub fn valid(&self) -> bool {
        self.label.len() <= LABEL_LIMIT
            && !self.label.chars().any(char::is_control)
            && self.bit.is_none_or(|n| n < 64)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub entries: Vec<Entry>,
}

impl Settings {
    pub fn valid(&self) -> bool {
        self.entries.len() <= LIMIT && self.entries.iter().all(Entry::valid)
    }
}

fn state(value: Option<Value<'_>>, entry: &Entry) -> Option<bool> {
    let value = value?;
    let on = if let Some(index) = entry.bit {
        value.bit(index)?
    } else {
        // A bit mask is not inferred for floating-point protocol fields.
        match value {
            Value::Number(n) if n.is_finite() => n != 0.,
            Value::Signed(n) => n != 0,
            Value::Unsigned(n) => n != 0,
            _ => return None,
        }
    };
    Some(on ^ entry.invert)
}

fn columns(width: f32) -> usize {
    ((width + space::SM) / (TILE_W + space::SM))
        .floor()
        .clamp(1., 8.) as usize
}

fn cell(
    index: usize,
    label: String,
    value: Option<Value<'_>>,
    entry: &Entry,
    t: Tokens,
    en: bool,
) -> impl IntoElement {
    let on = state(value, entry);
    let lamp = entry.color.token(t);
    let (fill_color, border, ink, label_status) = match on {
        Some(true) => (lamp, lamp, lamp, word(en, "开启", "On")),
        Some(false) => (t.line, t.ink_muted, t.ink_muted, word(en, "关闭", "Off")),
        None => (t.surface, t.warn, t.warn, word(en, "未知", "Unknown")),
    };
    let raw = value
        .map(format::raw)
        .unwrap_or_else(|| word(en, "缺测", "Missing").into());
    let rule = match entry.bit {
        Some(bit) => format!("Bit {bit}"),
        None => word(en, "非零", "Nonzero").into(),
    };
    let tooltip = format!(
        "{label}\n{label_status} · {rule}{}\n{raw}",
        if entry.invert {
            word(en, " · 反转", " · Inverted")
        } else {
            ""
        }
    );
    stack()
        .flex_1()
        .min_w_0()
        .h(px(TILE_H))
        .items_center()
        .justify_center()
        .gap(px(space::XXS))
        .child(
            div()
                .flex_none()
                .size(px(LAMP_DIAMETER))
                .rounded(ui::design::corner::FULL)
                .border_1()
                .border_color(rgb(border))
                .bg(rgb(fill_color))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(ink))
                .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                .when(on.is_none(), |d| d.child("?")),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_center()
                .truncate()
                .text_color(rgb(t.ink))
                .child(label),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_center()
                .truncate()
                .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                .text_color(rgb(ink))
                .child(label_status),
        )
        .id(("dashboard-led-panel", index))
        .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
}

pub(super) fn render(
    values: &[Option<Value<'_>>],
    widget: &Widget,
    settings: &Settings,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    if !settings.valid() || widget.series.is_empty() || widget.series.len() > LIMIT {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(word(en, "指示灯设置无效", "Invalid LED settings"), t));
    }
    let cols = columns(width).min(widget.series.len());
    let default = Entry::default();
    // The dashboard card body is already height-bounded and scrollable.
    // Center the natural grid if it fits, but never shrink rows or center
    // past the top edge when a short card needs to scroll.
    let rows = widget.series.len().div_ceil(cols);
    let grid_h = rows as f32 * TILE_H + rows.saturating_sub(1) as f32 * space::SM;
    let mut body = stack()
        .w_full()
        .min_h(px(height.max(grid_h)))
        .flex_none()
        .justify_center()
        .gap(px(space::SM));
    for (r, lines) in widget.series.chunks(cols).enumerate() {
        let mut line = row().w_full().h(px(TILE_H)).flex_none().gap(px(space::SM));
        for (c, series) in lines.iter().enumerate() {
            let i = r * cols + c;
            let entry = settings.entries.get(i).unwrap_or(&default);
            let label = if entry.label.trim().is_empty() {
                series.field.label()
            } else {
                entry.label.clone()
            };
            line = line.child(cell(i, label, values.get(i).and_then(|v| *v), entry, t, en));
        }
        // Keep columns identical even on a partial final row.
        for _ in lines.len()..cols {
            line = line.child(div().flex_1().min_w_0());
        }
        body = body.child(line);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_nonzero_and_bit_states_preserve_unknown_under_inversion() {
        let mut e = Entry::default();
        assert_eq!(state(None, &e), None);
        assert_eq!(state(Some(Value::Number(-0.)), &e), Some(false));
        assert_eq!(state(Some(Value::Number(-0.1)), &e), Some(true));
        assert_eq!(state(Some(Value::Number(f64::NAN)), &e), None);
        assert_eq!(state(Some(Value::Text("1")), &e), None);
        assert_eq!(state(Some(Value::Words(1, 0)), &e), None);
        e.bit = Some(63);
        assert_eq!(state(Some(Value::Unsigned(1 << 63)), &e), Some(true));
        assert_eq!(state(Some(Value::Signed(-1)), &e), None);
        assert_eq!(state(Some(Value::Number(1.)), &e), None);
        e.invert = true;
        assert_eq!(state(None, &e), None);
        assert_eq!(state(Some(Value::Unsigned(0)), &e), Some(true));
        assert_eq!(state(Some(Value::Unsigned(1 << 63)), &e), Some(false));
    }
    #[test]
    fn settings_and_responsive_grid_are_bounded() {
        let mut s = Settings::default();
        assert!(s.valid());
        s.entries.push(Entry {
            bit: Some(31),
            color: LampColor::Red,
            label: "Ready".into(),
            invert: true,
        });
        assert!(s.valid());
        assert_eq!(
            serde_json::from_str::<Settings>(&serde_json::to_string(&s).unwrap()).unwrap(),
            s
        );
        s.entries[0].bit = Some(64);
        assert!(!s.valid());
        s.entries[0].bit = None;
        s.entries[0].label = "line\nfeed".into();
        assert!(!s.valid());
        s.entries[0].label = "x".repeat(LABEL_LIMIT + 1);
        assert!(!s.valid());
        assert_eq!(columns(0.), 1);
        assert_eq!(columns(200.), 2);
        assert_eq!(columns(10000.), 8);
    }
}
