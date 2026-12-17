use gpui_kit::{
    Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px, rgb,
};
use unicode_width::UnicodeWidthChar;

use super::{TerminalEncoding, live_log::terminal_ansi};
use crate::ui::{Tokens, design::space};

/// Map a user's explicit key gesture, never received terminal data.
pub(super) fn key_bytes(
    key: &gpui_kit::Keystroke,
    encoding: TerminalEncoding,
) -> Option<Result<Vec<u8>, &'static str>> {
    let m = key.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let sequence: Option<&[u8]> = match key.key.as_str() {
        "enter" if !m.shift => Some(b"\r"),
        "backspace" if !m.shift => Some(b"\x7f"),
        "tab" if !m.shift => Some(b"\t"),
        "up" if !m.shift => Some(b"\x1b[A"),
        "down" if !m.shift => Some(b"\x1b[B"),
        "right" if !m.shift => Some(b"\x1b[C"),
        "left" if !m.shift => Some(b"\x1b[D"),
        _ => None,
    };
    if let Some(bytes) = sequence {
        return Some(Ok(bytes.to_vec()));
    }
    let text = key.key_char.as_deref()?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(encoding.encode(text).and_then(|bytes| {
        if bytes.len() > 4096 {
            Err("单次发送最多 4096 字节")
        } else {
            Ok(bytes)
        }
    }))
}

pub(super) fn screen_label(en: bool) -> &'static str {
    if en { "VT100 screen" } else { "VT100 屏幕" }
}

const ROWS: usize = 24;
const COLS: usize = 80;
const INGRESS: usize = 4096;

#[derive(Clone, Default)]
struct Cell {
    text: String,
    width: usize, // Zero for blank or continuation, 1/2 for a glyph.
    continuation: bool,
    ink: Option<u8>,
}

struct Screen {
    cells: Vec<Cell>,
    first_row: usize,
    row: usize,
    col: usize,
    ink: Option<u8>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            cells: vec![Cell::default(); ROWS * COLS],
            first_row: 0,
            row: 0,
            col: 0,
            ink: None,
        }
    }
}

impl Screen {
    fn index(&self, row: usize, col: usize) -> usize {
        ((self.first_row + row) % ROWS) * COLS + col
    }

    fn line(&self, row: usize) -> &[Cell] {
        let start = self.index(row, 0);
        &self.cells[start..start + COLS]
    }

    fn newline(&mut self) {
        if self.row + 1 < ROWS {
            self.row += 1;
        } else {
            let clear = self.first_row * COLS;
            self.cells[clear..clear + COLS].fill(Cell::default());
            self.first_row = (self.first_row + 1) % ROWS;
        }
    }

    fn erase(&mut self, index: usize) {
        if self.cells[index].continuation && !index.is_multiple_of(COLS) {
            self.cells[index - 1] = Cell::default();
        }
        if self.cells[index].width == 2 && index % COLS + 1 < COLS {
            self.cells[index + 1] = Cell::default();
        }
        self.cells[index] = Cell::default();
    }
}

impl vte::Perform for Screen {
    fn print(&mut self, ch: char) {
        let Some(width) = ch.width() else { return };
        if width == 0 {
            if self.col > 0 {
                let mut index = self.index(self.row, self.col - 1);
                if self.cells[index].continuation && self.col > 1 {
                    index -= 1;
                }
                let cell = &mut self.cells[index];
                if cell.width > 0 && cell.text.len() + ch.len_utf8() <= 16 {
                    cell.text.push(ch);
                }
            }
            return;
        }
        if self.col + width > COLS {
            self.col = 0;
            self.newline();
        }
        let index = self.index(self.row, self.col);
        self.erase(index);
        if width == 2 {
            self.erase(index + 1);
            self.cells[index + 1].continuation = true;
        }
        self.cells[index] = Cell {
            text: ch.to_string(),
            width,
            continuation: false,
            ink: self.ink,
        };
        self.col += width;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.col = 0,
            b'\n' | 0x0b | 0x0c => {
                self.col = self.col.min(COLS - 1);
                self.newline();
            }
            8 => self.col = self.col.min(COLS - 1).saturating_sub(1),
            b'\t' => self.col = ((self.col / 8 + 1) * 8).min(COLS - 1),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        let first = params
            .iter()
            .next()
            .and_then(|p| p.first())
            .copied()
            .unwrap_or(0);
        let n = usize::from(first.max(1));
        let current = self.row * COLS + self.col.min(COLS - 1);
        match action {
            'A' => {
                self.col = self.col.min(COLS - 1);
                self.row = self.row.saturating_sub(n);
            }
            'B' => {
                self.col = self.col.min(COLS - 1);
                self.row = (self.row + n).min(ROWS - 1);
            }
            'C' => self.col = (self.col + n).min(COLS - 1),
            'D' => self.col = self.col.min(COLS - 1).saturating_sub(n),
            'G' => self.col = (n - 1).min(COLS - 1),
            'H' | 'f' => {
                let second = params
                    .iter()
                    .nth(1)
                    .and_then(|p| p.first())
                    .copied()
                    .unwrap_or(1);
                self.row = (n - 1).min(ROWS - 1);
                self.col = usize::from(second.max(1) - 1).min(COLS - 1);
            }
            'J' | 'K' => {
                let (start, end) = if action == 'J' {
                    (0, ROWS * COLS)
                } else {
                    (self.row * COLS, (self.row + 1) * COLS)
                };
                let range = match first {
                    0 => current..end,
                    1 => start..current + 1,
                    2 => start..end,
                    _ => return,
                };
                for index in range {
                    self.erase(self.index(index / COLS, index % COLS));
                }
            }
            'm' => {
                let mut codes = params
                    .iter()
                    .filter(|group| group.len() <= 1)
                    .map(|p| p.first().copied().unwrap_or(0));
                if params.is_empty() {
                    self.ink = None;
                }
                while let Some(code) = codes.next() {
                    match code {
                        0 | 39 => self.ink = None,
                        30..=37 => self.ink = Some((code - 30) as u8),
                        90..=97 => self.ink = Some((code - 90 + 8) as u8),
                        38 | 48 | 58 => match codes.next() {
                            Some(2) => {
                                for _ in 0..3 {
                                    codes.next();
                                }
                            }
                            Some(5) => {
                                codes.next();
                            }
                            _ => break,
                        },
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// Passive, per-UART view. No callback or reference to Janus's send path.
pub(in crate::pages::connect) struct TerminalScreen {
    parser: vte::Parser,
    decoder: encoding_rs::Decoder,
    encoding: TerminalEncoding,
    epoch: u64,
    screen: Screen,
}

impl std::fmt::Debug for TerminalScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalScreen").finish_non_exhaustive()
    }
}

impl TerminalScreen {
    pub(in crate::pages::connect) fn new(epoch: u64, encoding: TerminalEncoding) -> Self {
        Self {
            parser: vte::Parser::new(),
            decoder: encoding.codec().new_decoder_without_bom_handling(),
            encoding,
            epoch,
            screen: Screen::default(),
        }
    }

    pub(in crate::pages::connect) fn feed(
        &mut self,
        epoch: u64,
        encoding: TerminalEncoding,
        data: &[u8],
    ) {
        if self.epoch != epoch || self.encoding != encoding {
            *self = Self::new(epoch, encoding);
        }
        let mut text = String::new();
        for chunk in data.chunks(INGRESS) {
            text.clear();
            text.reserve(self.decoder.max_utf8_buffer_length(chunk.len()).unwrap());
            let _ = self.decoder.decode_to_string(chunk, &mut text, false);
            self.parser.advance(&mut self.screen, text.as_bytes());
        }
    }

    pub(super) fn smoke_starts_with(&self, prefix: &str) -> bool {
        self.screen
            .line(0)
            .iter()
            .map(|cell| cell.text.as_str())
            .collect::<String>()
            .starts_with(prefix)
    }

    pub(super) fn view(
        &self,
        t: &Tokens,
        family: gpui_kit::SharedString,
        font: f32,
        dark: bool,
    ) -> Div {
        div().flex_1().min_h_0().min_w_0().px(px(space::SM)).child(
            div()
                .id("uart-vt100-screen")
                .h_full()
                .overflow_scroll()
                .font_family(family)
                .text_size(px(font))
                .children((0..ROWS).map(|row| self.screen.line(row)).map(|line| {
                    let mut row = div().flex().flex_shrink_0().h(px(font * 1.4));
                    let mut text = String::new();
                    let mut ink = None;
                    let flush = |row: Div, text: &mut String, ink: Option<u8>| {
                        if text.is_empty() {
                            row
                        } else {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_color(rgb(
                                        ink.map_or(t.ink, |i| terminal_ansi::indexed(i, dark))
                                    ))
                                    .child(std::mem::take(text)),
                            )
                        }
                    };
                    for cell in line.iter().filter(|c| !c.continuation) {
                        if ink != cell.ink {
                            row = flush(row, &mut text, ink);
                            ink = cell.ink;
                        }
                        if cell.text.is_empty() {
                            text.push('\u{a0}');
                        } else {
                            text.push_str(&cell.text);
                        }
                    }
                    flush(row, &mut text, ink)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uart_view_consumes_unframed_rx_without_touching_history_or_transmitting() {
        let mut s = super::super::Session::new(1, "uart", 0);
        s.profile.line_rx = true;
        s.screen = Some(Box::new(TerminalScreen::new(s.epoch, s.encoding)));
        s.receive_chunk(s.epoch, b"prompt: ", 0);
        s.receive_chunk(s.epoch, b"\x1b[6n", 1);
        let screen = &s.screen.as_ref().unwrap().screen;
        let row: String = screen.cells[..COLS]
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(row, "prompt: ");
        assert!(s.lines.is_empty());
        assert_eq!((s.rx, s.tx), (12, 0));
        s.receive_chunk(s.epoch, b"\r\n", 2);
        assert_eq!(&s.lines[0].data, b"prompt: \x1b[6n\r\n");
        assert_eq!(s.tx, 0);
        s.clear();
        assert!(
            s.screen
                .as_ref()
                .unwrap()
                .screen
                .cells
                .iter()
                .all(|c| c.text.is_empty())
        );
    }

    #[test]
    fn explicit_lf_cancels_pending_wrap_and_scrolls_in_logical_order() {
        let mut view = TerminalScreen::new(1, TerminalEncoding::Utf8);
        view.feed(1, TerminalEncoding::Utf8, &[b'a'; COLS]);
        view.feed(1, TerminalEncoding::Utf8, b"\nX");
        assert_eq!(view.screen.row, 1);
        assert_eq!(view.screen.line(1)[COLS - 1].text, "X");
        for i in 2..=ROWS {
            view.feed(1, TerminalEncoding::Utf8, format!("\r\n{i:02}").as_bytes());
        }
        assert_eq!(view.screen.first_row, 1);
        assert_eq!(view.screen.line(0)[COLS - 1].text, "X");
        let last = &view.screen.line(ROWS - 1);
        assert_eq!(format!("{}{}", last[0].text, last[1].text), "24");
        view.feed(1, TerminalEncoding::Utf8, b"\x1b[1;1H\x1b[2K");
        assert!(view.screen.line(0).iter().all(|c| c.text.is_empty()));
        assert_eq!(view.screen.line(ROWS - 1)[0].text, "2");
    }

    #[test]
    fn keyboard_maps_user_keys_and_never_sends_shortcuts_or_controls_from_text() {
        let encode = |key: &str, text: Option<&str>, modifiers| {
            key_bytes(
                &gpui_kit::Keystroke {
                    key: key.into(),
                    key_char: text.map(str::to_owned),
                    modifiers,
                },
                TerminalEncoding::Gbk,
            )
        };
        let plain = gpui_kit::Modifiers::default();
        assert_eq!(encode("enter", None, plain).unwrap().unwrap(), b"\r");
        assert_eq!(encode("backspace", None, plain).unwrap().unwrap(), b"\x7f");
        assert_eq!(encode("tab", None, plain).unwrap().unwrap(), b"\t");
        assert_eq!(encode("up", None, plain).unwrap().unwrap(), b"\x1b[A");
        assert_eq!(
            encode("a", Some("中"), plain).unwrap().unwrap(),
            [0xd6, 0xd0]
        );
        assert!(encode("a", Some("😀"), plain).unwrap().is_err());
        assert!(
            encode(
                "c",
                Some("c"),
                gpui_kit::Modifiers {
                    control: true,
                    ..plain
                }
            )
            .is_none()
        );
        assert!(encode("x", Some("\x1b]52"), plain).is_none());
    }

    #[test]
    fn unsupported_extended_color_never_consumes_following_basic_color() {
        let mut view = TerminalScreen::new(1, TerminalEncoding::Utf8);
        view.feed(
            1,
            TerminalEncoding::Utf8,
            b"\x1b[38:2::10:20:30;31mA\x1b[38;2;10;20;30;32mB\x1b[0mC",
        );
        assert_eq!(view.screen.cells[0].ink, Some(1));
        assert_eq!(view.screen.cells[1].ink, Some(2));
        assert_eq!(view.screen.cells[2].ink, None);
    }

    #[test]
    fn partial_prompt_and_escapes_update_without_newline_and_never_echo() {
        let mut view = TerminalScreen::new(1, TerminalEncoding::Utf8);
        for part in [
            b"boot 10%".as_slice(),
            b"\rboot 2",
            b"0%\x1b[",
            b"2DOK",
            b"\x1b]52;c;ignored\x07\x1b[6n",
        ] {
            view.feed(1, TerminalEncoding::Utf8, part);
        }
        let row: String = view.screen.cells[..COLS]
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(row, "boot 2OK");
    }

    #[test]
    fn split_multibyte_and_oversized_control_strings_are_bounded_and_epoch_resets() {
        let mut view = TerminalScreen::new(1, TerminalEncoding::Gbk);
        view.feed(1, TerminalEncoding::Gbk, b"\xd6");
        assert_eq!(view.screen.col, 0);
        view.feed(1, TerminalEncoding::Gbk, b"\xd0");
        assert_eq!(view.screen.cells[0].text, "中");
        view.feed(1, TerminalEncoding::Gbk, b"\x1b]52;");
        let hostile = vec![b'x'; 128 * 1024];
        view.feed(1, TerminalEncoding::Gbk, &hostile);
        view.feed(1, TerminalEncoding::Gbk, b"\x07\x1b[9999;9999H@\x1b[2J");
        assert!(view.screen.cells.iter().all(|c| c.text.is_empty()));
        view.feed(2, TerminalEncoding::Utf8, b"new");
        assert_eq!(view.screen.cells[0].text, "n");
    }
}
