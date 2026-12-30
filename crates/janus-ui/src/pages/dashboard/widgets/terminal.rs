//! A read-only transport chunk log. It never creates a connection, re-decodes
//! data or synthesizes bytes from protocol values. No send path exists here.
use super::*;
use gpui_kit::ScrollHandle;
use janus_services::dashboard::RawRx;

const DISPLAY_ROWS: usize = 64;
const TIMESTAMP_WIDTH: f32 = 88.;
const DIRECTION_WIDTH: f32 = 24.;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub hex: bool,
    pub timestamps: bool,
    pub follow: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            hex: false,
            timestamps: true,
            follow: true,
        }
    }
}
impl Settings {
    pub(crate) fn valid(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Live,
    Paused,
    Stale,
    Disconnected,
    Missing,
}

// Log text is a chunk preview, not a line decoder. Explicit escapes ensure
// newline, NUL, ESC and direction-control characters do not change UI layout.
fn printable(bytes: &[u8]) -> String {
    let mut text = String::new();
    for ch in String::from_utf8_lossy(bytes).chars() {
        match ch {
            '\r' => text.push_str("\\r"),
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            '\\' => text.push_str("\\\\"),
            ch if ch.is_control()
                || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                use std::fmt::Write;
                let _ = write!(text, "\\u{{{:04X}}}", ch as u32);
            }
            ch => text.push(ch),
        }
    }
    text
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len().saturating_mul(3));
    for (i, byte) in bytes.iter().enumerate() {
        if i != 0 {
            text.push(' ');
        }
        let _ = write!(text, "{byte:02X}");
    }
    text
}

fn payload(raw: &RawRx, settings: &Settings) -> String {
    let mut value = if settings.hex {
        hex(raw.bytes())
    } else {
        printable(raw.bytes())
    };
    if raw.truncated() {
        use std::fmt::Write;
        let _ = write!(value, "  … [{}/{} B]", raw.bytes().len(), raw.original_len);
    }
    value
}

fn line(raw: &RawRx, settings: &Settings, id: u32, t: Tokens) -> Div {
    let mut item = row()
        .items_start()
        .w_full()
        .flex_none()
        .gap(px(space::XS))
        .border_b_1()
        .border_color(rgb(t.line))
        .pb(px(space::XS));
    if settings.timestamps {
        item = item.child(
            hint(crate::pages::terminal::format_timestamp_ms(raw.time_ms), t)
                .w(px(TIMESTAMP_WIDTH))
                .flex_none()
                .truncate(),
        );
    }
    let value = payload(raw, settings);
    let full = value.clone();
    item.child(
        div()
            .w(px(DIRECTION_WIDTH))
            .flex_none()
            .text_color(rgb(t.accent))
            .child("RX"),
    )
    .child(
        div()
            .id(format!("dashboard-terminal-{id}-{}", raw.seq))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(rgb(t.ink))
            .child(value)
            .tooltip(move |win, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(win, cx)
            }),
    )
}

pub(crate) fn render(
    feed: Option<&Feed>,
    settings: &Settings,
    status: Status,
    widget_id: u32,
    t: Tokens,
    en: bool,
    scroll: Option<&ScrollHandle>,
) -> Div {
    let label = match status {
        Status::Live => word(en, "实时", "Live"),
        Status::Paused => word(en, "已暂停", "Paused"),
        Status::Stale => word(en, "数据过期", "Stale"),
        Status::Disconnected => word(en, "已断开", "Disconnected"),
        Status::Missing => word(en, "未绑定", "Not bound"),
    };
    let mut result = stack().size_full().min_w_0().gap(px(space::XS)).child(
        row()
            .w_full()
            .flex_none()
            .justify_between()
            .gap(px(space::XS))
            .child(hint(word(en, "只读 · RX", "Read-only · RX"), t).truncate())
            .child(
                hint(
                    format!(
                        "{} · {label}",
                        if settings.hex {
                            "HEX"
                        } else {
                            word(en, "文本", "Text")
                        }
                    ),
                    t,
                )
                .truncate(),
            ),
    );
    let Some(feed) = feed.filter(|_| status != Status::Missing) else {
        return result.child(
            stack()
                .flex_1()
                .items_center()
                .justify_center()
                .child(hint(label, t)),
        );
    };
    if !feed.raw_supported() {
        return result.child(stack().flex_1().items_center().justify_center().child(hint(
            word(
                en,
                "此来源不支持独立原始接收日志",
                "No exact RX log for this source",
            ),
            t,
        )));
    }
    let mut body = stack()
        .id(("dashboard-terminal-rx", u64::from(widget_id)))
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .overflow_y_scroll()
        .gap(px(space::XS))
        .font_family("monospace")
        .text_size(px(crate::theme::typography::FONT_SIZE_SM));
    if let Some(handle) = scroll {
        body = body.track_scroll(handle);
    }
    let recent: Vec<_> = feed.raw_rows().rev().take(DISPLAY_ROWS).collect();
    if recent.is_empty() {
        body = body.child(hint(word(en, "等待接收数据…", "Waiting for RX…"), t));
    }
    // With a tracked viewport, conventional chronological order and scroll-to-
    // bottom are controlled by the card owner. Without one, newest-first is
    // visible immediately, avoiding an invisible live tail below the fold.
    if settings.follow && scroll.is_none() {
        for raw in &recent {
            body = body.child(line(raw, settings, widget_id, t));
        }
    } else {
        for raw in recent.iter().rev() {
            body = body.child(line(raw, settings, widget_id, t));
        }
    }
    let (received, omitted) = feed.raw_watermark();
    let summary = format!(
        "{}/{} {}{}",
        recent.len(),
        received,
        word(en, "数据块", "chunks"),
        if omitted > 0 {
            format!(" · {omitted} {}", word(en, "已省略", "omitted"))
        } else {
            String::new()
        }
    );
    result = result
        .child(body)
        .child(hint(summary, t).flex_none().truncate());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_is_actual_byte_values_and_text_does_not_execute_control() {
        let bytes = b"A\x00\r\n\t\xFF";
        assert_eq!(hex(bytes), "41 00 0D 0A 09 FF");
        assert_eq!(printable(bytes), "A\\u{0000}\\r\\n\\t\u{fffd}");
        assert_eq!(printable("中\u{202e}".as_bytes()), "中\\u{202E}");
    }
    #[test]
    fn terminal_settings_roundtrip_and_no_unknown_options() {
        let s = Settings::default();
        assert!(s.follow && s.timestamps && !s.hex && s.valid());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        assert!(serde_json::from_str::<Settings>(r#"{"send":true}"#).is_err());
    }
}
