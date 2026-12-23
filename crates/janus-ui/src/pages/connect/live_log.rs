//! The GPUI Kit Textarea is backed by gpui-base and supports readonly
//! selection. Only this bounded presentation is transformed; the transport,
//! recording sinks and paused source own their original bytes.
use super::*;
use gpui_kit::base::input::TextDecoration;
use std::fmt::Write as _;
#[path = "terminal_ansi.rs"]
pub(super) mod terminal_ansi;

// Avoid turning a large binary ring into an unbounded, 3x-expanded editable
// document. Keep complete newest records.
const VIEW_BYTES: usize = 1024 * 1024;

#[derive(PartialEq, Eq)]
struct Format {
    english: bool,
    filter_revision: Option<(u64, u64)>,
    rx_paths: Vec<janus_services::ble::Path>,
    rx_only: bool,
    hex: bool,
    ansi_dark: Option<bool>,
    encoding: Option<TerminalEncoding>,
    display_clock: Option<janus_core::time::DisplayClock>,
}

#[derive(PartialEq, Eq)]
struct Key {
    format: Format,
    first: Option<u64>,
    last: Option<u64>,
    wrap: bool,
}

#[derive(Default)]
pub(super) struct Projection {
    pub(super) text: String,
    first: Option<u64>,
    matches: usize,
    limited: bool,
    colors: Vec<TextDecoration>,
}

#[cfg(test)]
pub(super) fn log_text(
    s: &Session,
    query: &str,
    english: bool,
    clock: impl Fn(u64) -> String,
) -> Projection {
    project(s, log_filter(s, query), english, false, clock)
}

type LogStreamKey<'a> = (bool, Option<janus_services::ble::Path>, &'a str);

#[derive(Default)]
pub(super) struct LogDecoder<'a> {
    codecs: std::collections::HashMap<LogStreamKey<'a>, encoding_rs::Decoder>,
    text: String,
}
impl<'a> LogDecoder<'a> {
    pub(super) fn decode(&mut self, s: &Session, row: &'a super::super::device_mock::Line) -> &str {
        self.text.clear();
        let key = (row.tx, row.gatt, row.route.as_str());
        let decoder = self.codecs.entry(key).or_insert_with(|| {
            s.effective_encoding()
                .codec()
                .new_decoder_without_bom_handling()
        });
        let final_chunk = matches!(s.kind, "mqtt" | "udp") || row.data.len() > VIEW_BYTES;
        let input = &row.data[..row.data.len().min(VIEW_BYTES)];
        self.text
            .reserve(decoder.max_utf8_buffer_length(input.len()).unwrap());
        let _ = decoder.decode_to_string(input, &mut self.text, final_chunk);
        if final_chunk {
            self.codecs.remove(&key);
        }
        &self.text
    }
}

fn logical_text(content: &str) -> std::borrow::Cow<'_, str> {
    let content = content
        .strip_suffix("\r\n")
        .or_else(|| content.strip_suffix(['\r', '\n']))
        .unwrap_or(content);
    if content.contains('\r') {
        content.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        content.into()
    }
}

/// Evaluate exactly one captured row at a time. Stateful text/ANSI decoding
/// must run even on an excluded row, as later records can complete its bytes.
pub(super) fn filtered_rows(
    s: &Session,
    matcher: Option<&log_filter::Matcher>,
) -> Option<Vec<usize>> {
    let gatt = s
        .network
        .as_ref()
        .map(network::Link::gatt_filter)
        .unwrap_or_default();
    if matcher.is_none() && !s.rx_only && gatt.is_empty() {
        return None;
    }
    let count = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
    let mut decoder = LogDecoder::default();
    let mut ansi: std::collections::HashMap<LogStreamKey<'_>, terminal_ansi::Stream> =
        std::collections::HashMap::new();
    let mut visible = String::new();
    let mut colors = Vec::new();
    Some(
        (0..count)
            .filter(|&index| {
                let Some(row) = current_row(s, index) else {
                    return false;
                };
                let eligible = !(s.rx_only && row.tx)
                    && (row.tx
                        || gatt.is_empty()
                        || row.gatt.is_some_and(|path| gatt.contains(&path)));
                let Some(matcher) = matcher else {
                    return eligible;
                };
                let raw = &row.data[..row.data.len().min(VIEW_BYTES)];
                // Mixed Extended and text rules still share this single logical row.
                let normalized;
                let value = if s.display_hex {
                    if !eligible {
                        return false;
                    }
                    visible.clear();
                    for (i, byte) in raw.iter().take(VIEW_BYTES / 3).enumerate() {
                        if i != 0 {
                            visible.push(' ');
                        }
                        let _ = write!(visible, "{byte:02X}");
                    }
                    visible.as_str()
                } else {
                    normalized = logical_text(decoder.decode(s, row));
                    if s.ansi {
                        let key = (row.tx, row.gatt, row.route.as_str());
                        visible.clear();
                        colors.clear();
                        if s.kind == "udp" {
                            ansi.remove(&key);
                        }
                        ansi.entry(key).or_default().append(
                            &normalized,
                            false,
                            &mut visible,
                            &mut colors,
                        );
                        visible.as_str()
                    } else {
                        normalized.as_ref()
                    }
                };
                eligible && matcher.matches(value, raw)
            })
            .collect(),
    )
}

fn project(
    s: &Session,
    rows: Option<Vec<usize>>,
    english: bool,
    dark: bool,
    clock: impl Fn(u64) -> String,
) -> Projection {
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
        if matches!(s.kind, "ble" | "mqtt" | "udp")
            || s.kind == "rtt" && row.route.starts_with("Up ")
        {
            // Translate only the synthetic RX suffix, never topic names, TX or payload bytes.
            let suffix = (english && s.kind == "mqtt" && !row.tx)
                .then(|| row.route.rsplit_once(" · "))
                .flatten();
            match suffix {
                Some((topic, "新消息")) => {
                    let _ = write!(line, "{topic} · New message  ");
                }
                Some((topic, "保留消息")) => {
                    let _ = write!(line, "{topic} · Retained  ");
                }
                _ => {
                    let _ = write!(line, "{}  ", row.route);
                }
            }
        }
        let header = line.len();
        if s.kind == "udp" && row.data.is_empty() {
            line.push_str(if english {
                "<empty datagram>"
            } else {
                "<\u{7a7a}\u{6570}\u{636e}\u{62a5}>"
            });
        } else if s.display_hex {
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
        tail.push((std::mem::take(&mut line), header, row, idx));
        if result.limited {
            break;
        }
    }
    tail.reverse();
    result.text.reserve(used.min(VIEW_BYTES));
    let mut streams = std::collections::HashMap::new();
    let mut decoder = LogDecoder::default();
    let searching = rows.is_some() && !s.display_hex;
    let mut cursor = 0;
    let mut scratch = String::new();
    let mut scratch_colors = Vec::new();
    for (i, (line, header, row, idx)) in tail.into_iter().enumerate() {
        if searching {
            for j in cursor..idx {
                if let Some(hidden) = current_row(s, j) {
                    let content = logical_text(decoder.decode(s, hidden));
                    if s.ansi {
                        let key = (hidden.tx, hidden.gatt, hidden.route.as_str());
                        scratch.clear();
                        scratch_colors.clear();
                        if s.kind == "udp" {
                            streams.remove(&key);
                        }
                        streams
                            .entry(key)
                            .or_insert_with(terminal_ansi::Stream::default)
                            .append(&content, dark, &mut scratch, &mut scratch_colors);
                    }
                }
            }
        }
        cursor = idx + 1;
        if i != 0 {
            result.text.push('\n');
        }
        if s.display_hex || header > line.len() || s.kind == "udp" && row.data.is_empty() {
            result.text.push_str(&line);
            continue;
        }
        result.text.push_str(&line[..header]);
        let key = (row.tx, row.gatt, row.route.as_str());
        let content = logical_text(decoder.decode(s, row));
        if s.ansi {
            if s.kind == "udp" {
                streams.remove(&key);
            }
            streams
                .entry(key)
                .or_insert_with(terminal_ansi::Stream::default)
                .append(&content, dark, &mut result.text, &mut result.colors);
        } else {
            result.text.push_str(&content);
        }
        if result.text.len() > VIEW_BYTES || row.data.len() > VIEW_BYTES {
            let end = result
                .text
                .floor_char_boundary((VIEW_BYTES - 3).min(result.text.len()));
            result.text.truncate(end);
            result.text.push('…');
            result.colors.retain_mut(|span| {
                span.range.end = span.range.end.min(end);
                span.range.start < span.range.end
            });
            result.limited = true;
            break;
        }
    }
    result
}

pub(super) struct LiveLog {
    pub(super) editor: Entity<TextareaState>,
    key: Option<Key>,
    first: Option<u64>,
    holding: bool,
    // Pressing the mouse can temporarily collapse the old selection before
    // the new drag starts. Only resume on release (including outside).
    pressed: bool,
    resume_on_clear: bool,
    pub(super) matches: usize,
    pub(super) latest: bool,
}

// Log leading is a text metric, independent of the composer/control height.
fn log_line_height(typography: &TerminalType) -> f32 {
    const LOG_LINE_FLOOR: f32 = 24.;
    const LINE_LEADING: f32 = 1.4;
    const MAX_LOG_LEADING: f32 = 1.5;
    (typography.size * LINE_LEADING)
        .ceil()
        .max(LOG_LINE_FLOOR)
        .min((typography.size * MAX_LOG_LEADING).ceil())
}

fn at_bottom(state: &TextareaState) -> bool {
    state.content_height_f64() + state.scroll_y_f64()
        <= f64::from(f32::from(state.input_bounds().size.height)) + 2.
}
fn has_selection(state: &TextareaState) -> bool {
    state.selections().iter().any(|(r, _)| !r.is_empty())
}

impl LiveLog {
    pub(super) fn new(id: u64, window: &mut Window, cx: &mut Cx<'_>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).rows(1));
        // Selection changes do not change the projection key. In particular,
        // clearing one must wake a quiet session without waiting for more I/O.
        cx.observe(&editor, move |app, editor, cx| {
            let Some(f) = app.devices_ui.fields.get_mut(&id) else {
                return;
            };
            let state = editor.read(cx);
            if has_selection(state) {
                f.log.resume_on_clear |= at_bottom(state);
            } else if !f.log.pressed && (f.log.holding || f.log.resume_on_clear) {
                cx.notify();
            }
        })
        .detach();
        Self {
            editor,
            key: None,
            first: None,
            holding: false,
            pressed: false,
            resume_on_clear: false,
            matches: 0,
            latest: false,
        }
    }

    pub(super) fn view(
        &self,
        id: u64,
        typography: &TerminalType,
        en: bool,
        glass: &crate::theme::glass::Glass,
        t: Tokens,
        cx: &mut Cx<'_>,
    ) -> Div {
        use gpui_kit::MouseButton;
        let release = move |app: &mut JanusApp,
                            _: &gpui_kit::MouseUpEvent,
                            _: &mut Window,
                            cx: &mut Cx<'_>| {
            if let Some(f) = app.devices_ui.fields.get_mut(&id)
                && std::mem::take(&mut f.log.pressed)
            {
                cx.notify();
            }
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .w_full()
            .px(px(space::SM))
            .pb(px(space::SM))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .capture_any_mouse_down(crate::JanusApp::window_listener(
                        cx,
                        move |app, event: &gpui_kit::MouseDownEvent, _, cx| {
                            if event.button == MouseButton::Left
                                && let Some(f) = app.devices_ui.fields.get_mut(&id)
                            {
                                let state = f.log.editor.read(cx);
                                if state.input_bounds().contains(&event.position) {
                                    f.log.pressed = true;
                                    f.log.resume_on_clear |= at_bottom(state);
                                }
                            }
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        crate::JanusApp::window_listener(cx, release),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        crate::JanusApp::window_listener(cx, release),
                    )
                    .children(glass.session_projection(
                        t,
                        crate::theme::glass::Layer::Log,
                        crate::ui::design::corner::MD,
                    ))
                    .child(
                        glass
                            .style(
                                Textarea::new(&self.editor),
                                t,
                                crate::theme::glass::Layer::Log,
                            )
                            .when(
                                glass
                                    .session_projection_opacity(t, crate::theme::glass::Layer::Log)
                                    .is_some(),
                                |el| el.bg(gpui_kit::rgba(0)),
                            )
                            .readonly(true)
                            .aria_label(if en {
                                "Receive and transmit log"
                            } else {
                                "收发记录"
                            })
                            .font_family(typography.family.clone())
                            .text_size(px(typography.size))
                            .line_height(px(log_line_height(typography)))
                            .h(gpui_kit::relative(1.)),
                    )
                    .children(glass.edge_layer(
                        t,
                        crate::theme::glass::Layer::Log,
                        crate::ui::design::corner::MD,
                        0.75,
                    )),
            )
    }
}

impl DeviceWorkspace {
    pub(crate) fn sync_log(
        &mut self,
        kind: &'static str,
        prefs: &crate::pages::settings::Preferences,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let Some(id) = self.active_terminal_id(kind) else {
            self.sync_landing_editor(kind, prefs, window, cx);
            return;
        };
        let (Some(s), Some(f)) = (self.mock.sessions.get(&id), self.fields.get_mut(&id)) else {
            return;
        };
        let p = prefs.applied();
        // Match the shell locale, including screenshot overrides and live changes.
        let english = self.search_language == Some(Language::English);
        let n = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
        use gpui_kit::component::theme::ActiveTheme;
        let key = Key {
            format: Format {
                english,
                filter_revision: f.log_filter.revision(s.epoch),
                rx_paths: s
                    .network
                    .as_ref()
                    .map(network::Link::gatt_filter)
                    .unwrap_or_default()
                    .to_vec(),
                rx_only: s.rx_only,
                hex: s.display_hex,
                encoding: (!s.display_hex).then(|| s.effective_encoding()),
                ansi_dark: (s.ansi && !s.display_hex).then(|| cx.theme().is_dark()),
                display_clock: s
                    .stamp
                    .then(|| janus_core::time::DisplayClock::new(p.utc, p.twelve, p.millis)),
            },
            first: current_row(s, 0).map(|r| r.seq),
            last: current_row(s, n.saturating_sub(1)).map(|r| r.seq),
            wrap: s.wrap,
        };
        let log = &mut f.log;
        let latest = std::mem::take(&mut log.latest);
        let state = log.editor.read(cx);
        let selections = state.selections();
        let selecting = selections.iter().any(|(r, _)| !r.is_empty());
        if !s.scroll || s.paused.is_some() || latest {
            log.resume_on_clear = false;
        } else if selecting && at_bottom(state) {
            log.resume_on_clear = true;
        }
        if log.pressed && !latest && !selecting {
            // Do not replace the document under the anchor between press
            // and the first drag event. Release always schedules a refresh.
            return;
        }
        let resume = !log.pressed && !selecting && std::mem::take(&mut log.resume_on_clear);
        if log.key.as_ref() == Some(&key) && !latest && !log.holding {
            if resume {
                log.editor
                    .update(cx, |state, cx| state.set_scroll_y_f64(-1e9, cx));
            }
            return;
        }
        let same_format = log.key.as_ref().is_some_and(|k| k.format == key.format);
        let wrap_changed = log.key.as_ref().is_none_or(|k| k.wrap != key.wrap);
        let selected = same_format && selecting && !latest && n != 0;
        if selected && log.holding {
            return;
        }
        let projection = project(
            s,
            filtered_rows(s, f.log_filter.applied(s.epoch)),
            english,
            key.format.ansi_dark.unwrap_or(false),
            |time| {
                key.format
                    .display_clock
                    .as_ref()
                    .map_or_else(String::new, |clock| {
                        if s.hardware {
                            clock.format(time)
                        } else {
                            fixture_clock(time, clock)
                        }
                    })
            },
        );
        if selected && projection.first != log.first {
            log.holding = true;
            return;
        }
        let changed =
            log.first != projection.first || log.matches != projection.matches || !same_format;
        let pinned = at_bottom(state);
        let follow = latest
            || resume
            || (s.scroll
                && s.paused.is_none()
                && !selected
                && (pinned || !same_format || log.first.is_none()));
        let offset = state.scroll_offset();

        log.holding = false;
        log.matches = projection.matches;
        log.first = projection.first;
        log.key = Some(key);
        if !changed && !wrap_changed && !latest && !resume {
            return;
        }
        log.editor.update(cx, |state, cx| {
            if wrap_changed {
                state.set_soft_wrap(s.wrap, window, cx);
            }
            if changed {
                // gpui-base set_value resets the selection, scroll and undo
                // stack. Restore UTF-8 byte anchors and viewport atomically.
                state.set_value(projection.text, window, cx);
                state.set_decorations(projection.colors, cx);
                if selected {
                    state.set_selections(selections, cx);
                }
                if same_format && !follow {
                    state.set_scroll_offset(offset, cx);
                }
            }
            if latest && selecting {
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
    /// Draw the complete BLE shell. In particular, compare actual child bounds
    /// against the status bar, not the editor's requested height.
    pub(crate) fn smoke_composer(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        assert!(app.read(cx).is_mock());
        let probe: ComposerProbe = Default::default();
        let (editor, draft) = app.update(cx, |m, cx| {
            m.rail.compact = false;
            m.set_language_choice(Language::English, cx);
            m.goto(crate::Route::Ble);
            assert!(m.devices_ui.stage_scene("ble-second", window, cx));
            let ui = &mut m.devices_ui;
            ui.composer_probe = Some(probe.clone());
            let f = &ui.fields[&ui.active_tab("ble").unwrap()];
            (f.log.editor.clone(), f.draft.clone())
        });
        let lh = terminal_line(app.read(cx).preferences.applied().terminal_size);
        for compact in [false, true] {
            app.update(cx, |m, cx| {
                m.rail.compact = compact;
                cx.notify();
            });
            let mut data = Vec::new();
            for rows in [1, 3, 6, 8, 1] {
                draft.update(cx, |state, cx| {
                    state.set_value(vec!["READ"; rows].join("\n"), window, cx);
                });
                for _ in 0..5 {
                    probe.set(None);
                    window.refresh();
                    window.draw(cx).clear(cx);
                }
                let (input, send) = probe.take().expect("composer drawn");
                let status = app.read(cx).layout_probe.as_ref().unwrap().status_top();
                let bottom = f32::from(input.bottom());
                let send_bottom = f32::from(send.bottom());
                let height = f32::from(input.size.height);
                let log = f32::from(editor.read(cx).input_bounds().size.height);
                eprintln!(
                    "JANUS_COMPOSER compact={compact} rows={rows} log_h={log} height={height} bottom={bottom} send_bottom={send_bottom} status_top={status}"
                );
                assert!(bottom < status && (bottom - send_bottom).abs() <= 1.);
                assert!(height <= composer_height(lh, rows) + 1. && height >= 29.);
                assert!((f32::from(send.size.height) - composer_height(lh, 1)).abs() <= 1.);
                assert!(log >= LOG_VIEWPORT_MIN - 1.);
                // A short editor must not waste enough space for another row.
                if height + 1. < composer_height(lh, rows) {
                    assert!(log < LOG_VIEWPORT_MIN + lh + 1.);
                }
                if rows == 8 {
                    draft.update(cx, |state, cx| state.set_scroll_y_f64(-1e9, cx));
                    window.refresh();
                    window.draw(cx).clear(cx);
                    assert!(draft.read(cx).scroll_y_f64() < 0.);
                    assert_eq!(draft.read(cx).value().lines().count(), rows);
                }
                data.push((log, bottom));
            }
            let [(one, bottom), (three, _), (six, _), (eight, _), (reset, _)] = data[..] else {
                unreachable!()
            };
            assert!(
                one + 1. >= three
                    && three + 1. >= six
                    && (six - eight).abs() <= 1.
                    && (one - reset).abs() <= 1.
            );
            assert!(data.iter().all(|(_, b)| (b - bottom).abs() <= 1.));
        }
        app.update(cx, |m, _| m.devices_ui.composer_probe = None);
    }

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

        // Dispatch to this hidden GPUI window only. No operating-system events.
        let pointer = |down: bool, window: &mut Window, cx: &mut gpui_kit::App| {
            use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
            let position = editor.read(cx).input_bounds().center();
            let event = if down {
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                })
            } else {
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                })
            };
            window.dispatch_event(event, cx);
            draw(window, cx);
        };
        let at_tail = |cx: &gpui_kit::App| {
            let state = editor.read(cx);
            state.content_height_f64() + state.scroll_y_f64()
                <= f64::from(f32::from(state.input_bounds().size.height)) + 2.
        };
        assert!(!at_tail(cx));
        pointer(true, window, cx);
        assert!(editor.read(cx).selected_range().is_empty());
        assert!(!at_tail(cx), "mouse-down could start a drag");
        pointer(false, window, cx);
        assert!(
            at_tail(cx),
            "clearing a selection must resume before another packet"
        );
        append(90, cx);
        draw(window, cx);
        assert!(
            at_tail(cx),
            "follow must remain pinned after the next append"
        );
        pointer(true, window, cx);
        append(90, cx);
        draw(window, cx);
        pointer(false, window, cx);
        assert!(
            at_tail(cx),
            "a gesture with an empty selection resumes follow"
        );
        let select = |window: &mut Window, cx: &mut gpui_kit::App| {
            editor.update(cx, |state, cx| {
                state.set_selected_range_with_direction(4.."RX  序号🙂0\nTX  序号".len(), true, cx);
                state.set_scroll_y_f64(-100., cx);
            });
            draw(window, cx);
        };
        // No sequence or format change throughout this selection gesture:
        // repainting the same projection must still consume the release.
        pointer(true, window, cx);
        select(window, cx);
        pointer(false, window, cx);
        assert_eq!(editor.read(cx).selected_value(), selected);
        assert!(!at_tail(cx));
        pointer(true, window, cx);
        pointer(false, window, cx);
        assert!(
            at_tail(cx),
            "quiet selection release resumes with no new packet"
        );
        for pause in [false, true] {
            app.update(cx, |m, cx| {
                let s = m.devices_ui.mock.sessions.get_mut(&id).unwrap();
                s.scroll = pause;
                if pause {
                    s.pause();
                }
                cx.notify();
            });
            select(window, cx);
            append(90, cx);
            draw(window, cx);
            pointer(true, window, cx);
            pointer(false, window, cx);
            assert!(!at_tail(cx), "disabled or paused follow must not resume");
            let model = &app.read(cx).devices_ui.mock.sessions[&id];
            assert_eq!(model.paused.is_some(), pause);
            assert_eq!(model.scroll, pause);
        }
        app.update(cx, |m, cx| {
            m.devices_ui.mock.sessions.get_mut(&id).unwrap().pause();
            cx.notify();
        });
        draw(window, cx);
        editor.update(cx, |state, cx| state.set_scroll_y_f64(-100., cx));
        draw(window, cx);
        append(90, cx);
        draw(window, cx);
        assert!(!at_tail(cx), "manual history browsing stays put");
        app.update(cx, |m, cx| {
            let ui = &mut m.devices_ui;
            let epoch = ui.mock.sessions[&id].epoch;
            ui.action(id, epoch, Action::Latest, window, cx);
            cx.notify();
        });
        draw(window, cx);
        assert!(
            at_tail(cx),
            "explicit latest still works after browsing history"
        );
        select(window, cx);
        assert_eq!(editor.read(cx).selected_value(), selected);
        append(1, cx);
        draw(window, cx);
        assert_eq!(editor.read(cx).selected_value(), selected);
        assert!(app.read(cx).devices_ui.fields[&id].log.holding);
        editor.update(cx, |state, cx| state.set_selected_range(0..0, cx));
        draw(window, cx);
        assert_eq!(editor.read(cx).value().as_ref(), "RX  append");
        let undo = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        let redo = if cfg!(target_os = "macos") {
            "cmd-shift-z"
        } else {
            "ctrl-y"
        };
        for key in ["ctrl-a", "backspace", undo, redo] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), cx);
            draw(window, cx);
            assert_eq!(editor.read(cx).value().as_ref(), "RX  append");
            if key == "ctrl-a" {
                assert_eq!(editor.read(cx).selected_value().as_ref(), "RX  append");
            }
        }
        // Incoming history is a read-only projection, but the separate
        // writable composer must keep the toolkit's editing history.
        let draft = app.read(cx).devices_ui.fields[&id].draft.clone();
        draft.update(cx, |state, cx| {
            state.set_value("11", window, cx);
            state.focus(window, cx);
            state.replace_all("22", window, cx);
        });
        draw(window, cx);
        assert_eq!(draft.read(cx).value().as_ref(), "22");
        window.dispatch_keystroke(gpui_kit::Keystroke::parse(undo).unwrap(), cx);
        draw(window, cx);
        assert_eq!(draft.read(cx).value().as_ref(), "11");
        window.dispatch_keystroke(gpui_kit::Keystroke::parse(redo).unwrap(), cx);
        draw(window, cx);
        assert_eq!(draft.read(cx).value().as_ref(), "22");
        // Native Ctrl/Cmd+F from the ordinary focused composer opens the panel,
        // but neither applying nor clicking outside should close it.
        window.dispatch_keystroke(
            gpui_kit::Keystroke::parse(if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            })
            .unwrap(),
            cx,
        );
        draw(window, cx);
        let epoch = app.update(cx, |m, cx| {
            let s = m.devices_ui.mock.sessions.get_mut(&id).unwrap();
            s.max_lines = 100;
            s.ingest(s.epoch, false, b"FILTER_OK\r\n".to_vec(), 90, String::new());
            let f = m.devices_ui.fields.get_mut(&id).unwrap();
            // Verify Ctrl/Cmd+F reached this exact active session.
            f.log_filter.smoke_apply(s.epoch, window, cx);
            cx.notify();
            s.epoch
        });
        draw(window, cx);
        assert!(editor.read(cx).value().ends_with("FILTER_OK"));
        assert_eq!(app.read(cx).devices_ui.fields[&id].log.matches, 1);
        use gpui_kit::{
            MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point,
        };
        let panel_bounds = |cx: &gpui_kit::App| {
            app.read(cx).devices_ui.fields[&id]
                .log_filter
                .smoke_panel_bounds()
                .expect("rendered filter panel")
        };
        let (surface, original) = panel_bounds(cx);
        let grip = original.origin
            + point(
                px(3. * space::SM),
                px(2. * space::SM + control::TERMINAL / 2.),
            );
        let focus_before = window.focused(cx);
        let click = |down: bool, position, window: &mut Window, cx: &mut gpui_kit::App| {
            let event = if down {
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                })
            } else {
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                })
            };
            window.dispatch_event(event, cx);
            draw(window, cx);
        };
        let move_pointer = |position, window: &mut Window, cx: &mut gpui_kit::App| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Default::default(),
                }),
                cx,
            );
            draw(window, cx);
        };
        click(true, grip, window, cx);
        move_pointer(grip + point(px(-20.), px(20.)), window, cx);
        // Continue after leaving both the original grip and the workspace edge.
        move_pointer(surface.origin - point(px(20.), px(20.)), window, cx);
        let (_, bounded) = panel_bounds(cx);
        assert_eq!(bounded.origin, surface.origin);
        let middle = surface.origin + point(px(90.), px(130.));
        move_pointer(middle, window, cx);
        click(false, middle, window, cx);
        let (_, moved) = panel_bounds(cx);
        assert_ne!(moved.origin, original.origin);
        assert_ne!(moved.origin, bounded.origin);
        assert_eq!(window.focused(cx), focus_before);
        let bounds = editor.read(cx).input_bounds();
        let position = point(bounds.origin.x + px(space::XS), bounds.center().y);
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
        draw(window, cx);
        assert!(app.read(cx).devices_ui.fields[&id].log_filter.open(epoch));
        app.update(cx, |m, cx| {
            m.goto(crate::Route::Home);
            cx.notify();
        });
        draw(window, cx);
        app.update(cx, |m, cx| {
            m.goto(crate::Route::Uart);
            cx.notify();
        });
        draw(window, cx);
        assert!(app.read(cx).devices_ui.fields[&id].log_filter.open(epoch));
        assert_eq!(app.read(cx).devices_ui.fields[&id].log.matches, 1);
        assert_eq!(panel_bounds(cx).1.origin, moved.origin);
        eprintln!("JANUS_LOG_FILTER_DRAG_OK bounds=true focus=true restore=true");
        app.update(cx, |m, cx| {
            m.devices_ui
                .fields
                .get_mut(&id)
                .unwrap()
                .log_filter
                .smoke_clear(epoch);
            cx.notify();
        });
        draw(window, cx);
        assert!(app.read(cx).devices_ui.fields[&id].log.matches > 1);
        eprintln!(
            "JANUS_LOG_FILTER_OK hotkey=true applied=true outside=true tab_restore=true clear=true"
        );
        eprintln!(
            "JANUS_LIVE_LOG append=ok viewport=ok resume=ok quiet=ok disabled=ok pause=ok history=ok rollover=ok select_all=ok readonly=ok composer_undo=ok"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applied_filter_matches_logical_rows_and_keeps_hidden_stream_prefix() {
        use log_filter::{Logic, Matcher, Mode, Rule};
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.rx_only = true;
        s.ansi = true;
        s.encoding = TerminalEncoding::Gbk;
        for (i, (tx, bytes)) in [
            (false, b"\x1b[31m\xd6".as_slice()),
            (true, b"\xd0ERR42\r\n"),
            (false, b"\xd0ERR42\r\n"),
            (false, b"NO MATCH\r\n"),
        ]
        .into_iter()
        .enumerate()
        {
            s.ingest(s.epoch, tx, bytes.to_vec(), i as u64, String::new());
        }
        let matcher = |mode, pattern: &str| {
            Matcher::compile(
                &[Rule {
                    pattern: pattern.into(),
                    mode,
                    case_sensitive: true,
                }],
                Logic::All,
                |text| s.encoding.encode(text),
            )
            .unwrap()
        };
        let anchored = matcher(Mode::Regex, "^\u{4e2d}ERR42$");
        let rows = filtered_rows(&s, Some(&anchored));
        assert_eq!(rows, Some(vec![2]));
        let result = project(&s, rows, false, false, |_| unreachable!());
        assert_eq!(result.text, "\u{4e2d}ERR42");
        assert_eq!(result.colors.len(), 1);
        assert_eq!(result.colors[0].range, 0..result.text.len());
        let extended = matcher(Mode::Extended, r"ERR42\r\n");
        assert_eq!(filtered_rows(&s, Some(&extended)), Some(vec![2]));
        assert_eq!(filtered_rows(&s, None), Some(vec![0, 2, 3]));
        assert_eq!(s.lines.len(), 4);
        assert_eq!(&s.lines[2].data, b"\xd0ERR42\r\n");
    }

    #[test]
    fn log_leading_tracks_small_fonts_without_changing_large_rows() {
        for size in 10..=24 {
            let ty = TerminalType {
                family: "Consolas".into(),
                size: size.into(),
                line: terminal_line(size),
            };
            let line = log_line_height(&ty);
            assert!((ty.size * 1.4..=(ty.size * 1.5).ceil()).contains(&line));
            if size >= 16 {
                assert_eq!(line, (ty.size * 1.4).ceil().max(24.));
            }
        }
    }

    #[test]
    fn fragmented_gb18030_decodes_before_ansi_and_redecodes_retained_bytes() {
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.rx_only = true;
        s.ansi = true;
        s.encoding = TerminalEncoding::Gb18030;
        s.ingest(
            s.epoch,
            false,
            b"\x1b[31m\x94\x39".to_vec(),
            0,
            String::new(),
        );
        let waiting = log_text(&s, "", false, |_| unreachable!());
        assert!(!waiting.text.contains('\u{fffd}'));
        s.ingest(
            s.epoch,
            false,
            b"\xFC\x36\x1b[0m".to_vec(),
            1,
            String::new(),
        );
        let projected = log_text(&s, "", false, |_| unreachable!());
        assert!(projected.text.ends_with("😀"));
        assert_eq!(&projected.text[projected.colors[0].range.clone()], "😀");
        let filtered = log_text(&s, "😀", false, |_| unreachable!());
        assert_eq!(filtered.matches, 1);
        assert_eq!(filtered.text, "😀");
        assert_eq!(filtered.colors.len(), 1);
        s.encoding = TerminalEncoding::Utf8;
        assert_ne!(
            log_text(&s, "", false, |_| unreachable!()).text,
            projected.text
        );
        assert_eq!(&s.lines[0].data, b"\x1b[31m\x94\x39");
    }

    #[test]
    fn ansi_projection_is_reversible_and_isolated_by_direction() {
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.rx_only = false;
        let data = b"\x1b[32mOK";
        s.ingest(s.epoch, false, data.to_vec(), 0, String::new());
        s.ingest(s.epoch, true, b"TX-TEXT".to_vec(), 1, String::new());
        s.ingest(s.epoch, false, b"DONE\x1b[0m!".to_vec(), 2, String::new());
        let view = |s: &Session| log_text(s, "", false, |_| unreachable!());
        let raw = view(&s);
        assert!(raw.text.contains("\x1b[32mOK"));
        assert!(raw.colors.is_empty());
        s.ansi = true;
        let ansi = view(&s);
        assert_eq!(ansi.text, "RX  OK\nTX  TX-TEXT\nRX  DONE!");
        assert_eq!(ansi.colors.len(), 2);
        assert_eq!(&ansi.text[ansi.colors[1].range.clone()], "DONE");
        s.display_hex = true;
        let hex = view(&s);
        assert!(hex.text.contains("1B 5B 33 32 6D 4F 4B"));
        assert!(hex.colors.is_empty());
        s.display_hex = false;
        s.ansi = false;
        assert_eq!(view(&s).text, raw.text);
    }

    #[test]
    fn mqtt_locale_changes_only_the_mock_rx_annotation() {
        let mut s = Session::new(1, "mqtt", 0);
        s.stamp = false;
        for tx in [false, true] {
            s.ingest(
                s.epoch,
                tx,
                "新消息".as_bytes().to_vec(),
                0,
                "设备 · 新消息".into(),
            );
        }
        let en = log_text(&s, "", true, |_| unreachable!()).text;
        assert!(en.contains("RX  设备 · New message  新消息"));
        assert!(en.contains("TX  设备 · 新消息  新消息"));
        assert!(
            !log_text(&s, "", false, |_| unreachable!())
                .text
                .contains("New message")
        );
    }

    #[test]
    fn bounded_tail_keeps_newest_complete_records_and_marks_truncation() {
        let mut s = Session::new(1, "uart", 0);
        s.stamp = false;
        s.rx_only = true;
        let huge = "🙂".repeat(VIEW_BYTES / 4 + 3);
        s.ingest(s.epoch, false, huge.into_bytes(), 0, "".into());
        let giant = log_text(&s, "", false, |_| unreachable!());
        assert!(giant.limited && giant.text.len() <= VIEW_BYTES && giant.text.ends_with('…'));
        s.ingest(s.epoch, false, b"recent".to_vec(), 0, "".into());
        let tail = log_text(&s, "", false, |_| unreachable!());
        assert_eq!(tail.text, "recent");
        assert!(tail.limited);
        assert_eq!(tail.matches, 2);
        assert_eq!(s.lines.len(), 2);
    }
}
