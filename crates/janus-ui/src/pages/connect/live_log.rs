//! The GPUI Kit 0.13 Textarea is backed by gpui-base and supports readonly
//! selection. Only this bounded presentation is transformed; the transport,
//! recording sinks and paused source own their original bytes.
use super::*;
use std::fmt::Write as _;

// Avoid turning a large binary ring into an unbounded, 3x-expanded editable
// document. Keep complete newest records and surface the cap explicitly.
const VIEW_BYTES: usize = 1024 * 1024;

#[derive(PartialEq, Eq)]
struct Format {
    query: String,
    rx_only: bool,
    hex: bool,
    clock: Option<(bool, bool, bool, bool)>,
}

#[derive(PartialEq, Eq)]
struct Key {
    format: Format,
    first: Option<u64>,
    last: Option<u64>,
    english: bool,
    wrap: bool,
}

#[derive(Default)]
pub(super) struct Projection {
    pub(super) text: String,
    first: Option<u64>,
    matches: usize,
    limited: bool,
}

pub(super) fn log_text(s: &Session, query: &str, clock: impl Fn(u64) -> String) -> Projection {
    let rows = log_filter(s, query);
    let matches = rows.as_ref().map_or_else(
        || s.paused.as_ref().map_or(s.lines.len(), Vec::len),
        Vec::len,
    );
    let mut result = Projection {
        matches,
        ..Default::default()
    };
    let mut tail = Vec::new();
    let mut used = 0;
    let mut line = String::new();
    for i in (0..matches).rev() {
        let idx = rows.as_ref().map_or(i, |v| v[i]);
        let Some(row) = current_row(s, idx) else {
            continue;
        };
        line.clear();
        if s.stamp {
            let _ = write!(line, "{}  ", clock(row.time));
        }
        if !s.rx_only {
            line.push_str(if row.tx { "TX  " } else { "RX  " });
        }
        if matches!(s.kind, "ble" | "mqtt") {
            let _ = write!(line, "{}  ", row.route);
        }
        if s.display_hex {
            for (j, b) in row.data.iter().take(VIEW_BYTES / 3 + 1).enumerate() {
                if j != 0 {
                    line.push(' ');
                }
                let _ = write!(line, "{b:02X}");
            }
        } else {
            let bytes = &row.data[..row.data.len().min(VIEW_BYTES)];
            let content = String::from_utf8_lossy(bytes);
            let content = content
                .strip_suffix("\r\n")
                .or_else(|| content.strip_suffix(['\r', '\n']))
                .unwrap_or(&content);
            if content.contains('\r') {
                line.push_str(&content.replace("\r\n", "\n").replace('\r', "\n"));
            } else {
                line.push_str(content);
            }
        }
        used += line.len() + usize::from(!tail.is_empty());
        if used > VIEW_BYTES || row.data.len() > VIEW_BYTES {
            result.limited = true;
            if !tail.is_empty() {
                break;
            }
            line.truncate(line.floor_char_boundary(VIEW_BYTES - 3));
            line.push('…');
        }
        result.first = Some(row.seq);
        tail.push(std::mem::take(&mut line));
        if result.limited {
            break;
        }
    }
    tail.reverse();
    result.text = tail.join("\n");
    result
}

pub(super) struct LiveLog {
    editor: Entity<TextareaState>,
    key: Option<Key>,
    first: Option<u64>,
    holding: bool,
    limited: bool,
    pub(super) matches: usize,
    pub(super) latest: bool,
}

impl LiveLog {
    pub(super) fn new(id: u64, window: &mut Window, cx: &mut Cx<'_>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).rows(8));
        // If a selected record was evicted, retain the old projection only
        // until the user collapses the selection, even on a quiet channel.
        cx.observe(&editor, move |app, editor, cx| {
            if app
                .devices_ui
                .fields
                .get(&id)
                .is_some_and(|f| f.log.holding)
                && editor.read(cx).selected_range().is_empty()
            {
                cx.notify();
            }
        })
        .detach();
        Self {
            editor,
            key: None,
            first: None,
            holding: false,
            limited: false,
            matches: 0,
            latest: false,
        }
    }

    pub(super) fn view(&self, s: &Session, en: bool, t: &Tokens) -> Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .w_full()
            .px_2()
            .pb_2()
            .child(
                div().flex_1().min_h_0().w_full().child(
                    Textarea::new(&self.editor)
                        .readonly(true)
                        .aria_label(if en {
                            "Receive and transmit log"
                        } else {
                            "收发记录"
                        })
                        .font_family("Consolas")
                        .text_size(px(s.font as f32))
                        .h(gpui_kit::relative(1.)),
                ),
            )
            .children(self.limited.then(|| {
                text(
                    if en {
                        "Showing the latest 1 MiB of display text"
                    } else {
                        "当前仅展示最近 1 MiB 的显示文本"
                    },
                    t.warn,
                )
            }))
            .children(self.holding.then(|| {
                text(
                    if en {
                        "Selection held during rollover; click in the log to resume"
                    } else {
                        "滚动缓冲已更新，单击日志取消选区后恢复显示"
                    },
                    t.ink_muted,
                )
            }))
    }
}

impl DeviceWorkspace {
    pub(crate) fn sync_log(
        &mut self,
        kind: &str,
        prefs: &crate::pages::settings::Preferences,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let Some(id) = self.active_tab(kind) else {
            return;
        };
        let (Some(s), Some(f)) = (self.mock.sessions.get(&id), self.fields.get_mut(&id)) else {
            return;
        };
        let p = prefs.applied();
        let english = p.english;
        let query = if f.tools.finding {
            f.query.read(cx).value().trim().to_owned()
        } else {
            String::new()
        };
        let n = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
        let key = Key {
            format: Format {
                query,
                rx_only: s.rx_only,
                hex: s.display_hex,
                clock: s.stamp.then_some((p.utc, p.slash, p.twelve, p.millis)),
            },
            first: current_row(s, 0).map(|r| r.seq),
            last: current_row(s, n.saturating_sub(1)).map(|r| r.seq),
            wrap: s.wrap,
            english,
        };
        let log = &mut f.log;
        let latest = std::mem::take(&mut log.latest);
        if log.key.as_ref() == Some(&key) && !latest && !log.holding {
            return;
        }
        let same_format = log.key.as_ref().is_some_and(|k| k.format == key.format);
        let wrap_changed = log.key.as_ref().is_none_or(|k| k.wrap != key.wrap);
        let state = log.editor.read(cx);
        let selections = state.selections();
        let selected =
            same_format && selections.iter().any(|(r, _)| !r.is_empty()) && !latest && n != 0;
        if selected && log.holding {
            return;
        }
        let projection = log_text(s, &key.format.query, |time| {
            let full = stamp(time, p.utc, p.slash, p.twelve, p.millis);
            full.split_once(' ')
                .and_then(|(_, time)| time.rsplit_once(' '))
                .map(|(clock, _)| clock.to_string())
                .unwrap_or(full)
        });
        if selected && projection.first != log.first {
            log.holding = true;
            return;
        }
        let placeholder = match (english, key.format.query.is_empty(), s.rx_only) {
            (true, false, _) => "No matching records",
            (false, false, _) => "无匹配记录",
            (true, true, true) => "Waiting for received data",
            (false, true, true) => "等待接收数据",
            (true, true, false) => "Waiting for data",
            (false, true, false) => "等待收发数据",
        };
        let changed =
            log.first != projection.first || log.matches != projection.matches || !same_format;
        let pinned = state.content_height_f64() + state.scroll_y_f64()
            <= f64::from(f32::from(state.input_bounds().size.height)) + 2.;
        let follow =
            latest || (s.scroll && !selected && (pinned || !same_format || log.first.is_none()));
        let offset = state.scroll_offset();

        log.holding = false;
        log.matches = projection.matches;
        log.first = projection.first;
        log.limited = projection.limited;
        let placeholder_changed =
            !same_format || log.key.as_ref().is_none_or(|k| k.english != english);
        log.key = Some(key);
        if !changed && !wrap_changed && !latest && !placeholder_changed {
            return;
        }
        log.editor.update(cx, |state, cx| {
            if placeholder_changed {
                state.set_placeholder(placeholder, window, cx);
            }
            if wrap_changed {
                state.set_soft_wrap(s.wrap, window, cx);
            }
            if changed {
                // gpui-base set_value resets the selection, scroll and undo
                // stack. Restore UTF-8 byte anchors and viewport atomically.
                state.set_value(projection.text, window, cx);
                if selected {
                    state.set_selections(selections, cx);
                }
                if same_format && !follow {
                    state.set_scroll_offset(offset, cx);
                }
            }
            if latest && !state.selected_range().is_empty() {
                let end = state.text().len();
                state.set_selected_range(end..end, cx);
            }
            if follow {
                state.set_scroll_y_f64(-1e9, cx);
            }
        });
    }
}

impl DeviceWorkspace {
    /// Hidden GPUI smoke only. Send no system events; leave clipboard untouched.
    pub(crate) fn smoke_live_log(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        assert!(app.read(cx).is_mock());
        let draw = |window: &mut Window, cx: &mut gpui_kit::App| {
            window.refresh();
            window.draw(cx).clear(cx);
        };
        let (id, editor) = app.update(cx, |m, cx| {
            m.goto(crate::Route::Uart);
            assert!(m.devices_ui.stage_scene("uart", window, cx));
            let ui = &mut m.devices_ui;
            let id = ui.active_tab("uart").unwrap();
            let s = ui.mock.sessions.get_mut(&id).unwrap();
            s.clear();
            s.stamp = false;
            for i in 0..80 {
                s.ingest(
                    s.epoch,
                    i % 2 == 1,
                    format!("序号🙂{i}").into_bytes(),
                    i,
                    String::new(),
                );
            }
            (id, ui.fields[&id].log.editor.clone())
        });
        draw(window, cx);
        editor.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range_with_direction(4.."RX  序号🙂0\nTX  序号".len(), true, cx);
            state.set_scroll_y_f64(-100., cx);
        });
        draw(window, cx);
        let selected = editor.read(cx).selected_value();
        let offset = editor.read(cx).scroll_y_f64();
        assert_eq!(selected.as_ref(), "序号🙂0\nTX  序号");
        assert!(offset < 0.);
        let append = |max_lines, cx: &mut gpui_kit::App| {
            app.update(cx, |m, cx| {
                let s = m.devices_ui.mock.sessions.get_mut(&id).unwrap();
                s.max_lines = max_lines;
                s.ingest(s.epoch, false, b"append".to_vec(), 81, String::new());
                cx.notify();
            });
        };
        append(90, cx);
        draw(window, cx);
        assert!(editor.read(cx).value().ends_with("append"));
        assert_eq!(editor.read(cx).selected_value(), selected);
        assert!(editor.read(cx).is_selection_reversed());
        assert!((editor.read(cx).scroll_y_f64() - offset).abs() < 1.);
        append(1, cx);
        draw(window, cx);
        assert_eq!(editor.read(cx).selected_value(), selected);
        assert!(app.read(cx).devices_ui.fields[&id].log.holding);
        editor.update(cx, |state, cx| state.set_selected_range(0..0, cx));
        draw(window, cx);
        assert_eq!(editor.read(cx).value().as_ref(), "RX  append");
        for key in ["ctrl-a", "backspace"] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), cx);
            draw(window, cx);
            assert_eq!(editor.read(cx).value().as_ref(), "RX  append");
            if key == "ctrl-a" {
                assert_eq!(editor.read(cx).selected_value().as_ref(), "RX  append");
            }
        }
        eprintln!("JANUS_LIVE_LOG append=ok viewport=ok rollover=ok select_all=ok readonly=ok");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_tail_keeps_newest_complete_records_and_marks_truncation() {
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.rx_only = true;
        let huge = "🙂".repeat(VIEW_BYTES / 4 + 3);
        s.ingest(s.epoch, false, huge.into_bytes(), 0, "".into());
        let giant = log_text(&s, "", |_| unreachable!());
        assert!(giant.limited && giant.text.len() <= VIEW_BYTES && giant.text.ends_with('…'));
        s.ingest(s.epoch, false, b"recent".to_vec(), 0, "".into());
        let tail = log_text(&s, "", |_| unreachable!());
        assert_eq!(tail.text, "recent");
        assert!(tail.limited);
        assert_eq!(tail.matches, 2);
        assert_eq!(s.lines.len(), 2);
    }
}
