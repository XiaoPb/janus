use gpui_kit::{Div, FocusHandle, ParentElement, Pixels, Styled, canvas, div, fill, px, rgb};
use unicode_width::UnicodeWidthChar;

use super::{TerminalEncoding, live_log::terminal_ansi};
use crate::ui::design::{corner, terminal_surface as palette};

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

pub(super) fn is_copy(key: &gpui_kit::Keystroke) -> bool {
    let m = key.modifiers;
    let modifier = if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    key.key == "c" && modifier && !m.alt && !m.shift && !m.function
}

pub(super) fn screen_label(en: bool) -> &'static str {
    if en { "VT100 screen" } else { "VT100 屏幕" }
}

const ROWS: usize = 24;
const COLS: usize = 80;
const INGRESS: usize = 4096;
const MAX_COLUMNS: usize = 512;
const MAX_ROWS: usize = 160;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct GridSize {
    pub(super) columns: usize,
    pub(super) rows: usize,
}

impl GridSize {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            columns: columns.clamp(2, MAX_COLUMNS),
            rows: rows.clamp(1, MAX_ROWS),
        }
    }

    pub(super) fn fit(
        size: gpui_kit::Size<gpui_kit::Pixels>,
        column: gpui_kit::Pixels,
        row: gpui_kit::Pixels,
    ) -> Option<Self> {
        let columns = f32::from(size.width) / f32::from(column);
        let rows = f32::from(size.height) / f32::from(row);
        // A minimized/unsized surface is not a request to destroy its grid.
        (columns.is_finite() && rows.is_finite() && columns >= 2. && rows >= 1.)
            .then(|| Self::new(columns.floor() as usize, rows.floor() as usize))
    }
}

#[derive(Clone, Default)]
struct Cell {
    text: String,
    width: usize, // Zero for blank or continuation, 1/2 for a glyph.
    continuation: bool,
    ink: Option<u8>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Selection {
    range: Option<(usize, usize)>,
    anchor: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct TerminalViewport {
    pub(super) bounds: gpui_kit::Bounds<Pixels>,
    pub(super) column: Pixels,
    pub(super) row_height: Pixels,
}

impl TerminalViewport {
    fn cell(self, point: gpui_kit::Point<Pixels>, size: GridSize) -> usize {
        let local = point - self.bounds.origin;
        let column = ((f32::from(local.x) / f32::from(self.column)) as usize).min(size.columns - 1);
        let row = ((f32::from(local.y) / f32::from(self.row_height)) as usize).min(size.rows - 1);
        row * size.columns + column
    }
}

#[derive(Clone, Copy)]
pub(super) enum SelectGesture {
    Begin(usize),
    Extend,
    End,
}

struct Screen {
    size: GridSize,
    cells: Vec<Cell>,
    first_row: usize,
    row: usize,
    col: usize,
    ink: Option<u8>,
    selection_watch: Option<(usize, usize)>,
    selection_overwritten: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Self::new(GridSize::new(COLS, ROWS))
    }
}

impl Screen {
    fn new(size: GridSize) -> Self {
        Self {
            size,
            cells: vec![Cell::default(); size.rows * size.columns],
            first_row: 0,
            row: 0,
            col: 0,
            ink: None,
            selection_watch: None,
            selection_overwritten: false,
        }
    }

    fn resize(&mut self, size: GridSize) -> bool {
        if self.size == size {
            return false;
        }
        let mut next = Self::new(size);
        // Keep cursor-bearing rows visible on a vertical shrink. Preserve
        // logical, not physical ring order, and do not reparse old RX.
        let first = self.row.saturating_sub(size.rows - 1);
        let height = size.rows.min(self.size.rows - first);
        let width = size.columns.min(self.size.columns);
        for row in 0..height {
            let src = self.index(first + row, 0);
            let dst = row * size.columns;
            for (out, input) in next.cells[dst..dst + width]
                .iter_mut()
                .zip(&mut self.cells[src..src + width])
            {
                *out = std::mem::take(input);
            }
            if next.cells[dst + width - 1].width == 2 {
                next.cells[dst + width - 1] = Cell::default();
            }
        }
        next.row = self.row - first;
        next.col = if size.columns < self.size.columns {
            self.col.min(size.columns - 1)
        } else {
            self.col
        };
        next.ink = self.ink;
        *self = next;
        true
    }

    fn index(&self, row: usize, col: usize) -> usize {
        ((self.first_row + row) % self.size.rows) * self.size.columns + col
    }

    fn line(&self, row: usize) -> &[Cell] {
        let start = self.index(row, 0);
        &self.cells[start..start + self.size.columns]
    }

    fn newline(&mut self) {
        if self.row + 1 < self.size.rows {
            self.row += 1;
        } else {
            self.selection_overwritten |= self.selection_watch.is_some();
            let clear = self.first_row * self.size.columns;
            self.cells[clear..clear + self.size.columns].fill(Cell::default());
            self.first_row = (self.first_row + 1) % self.size.rows;
        }
    }

    fn mark_selection_write(&mut self, index: usize) {
        if let Some((start, end)) = self.selection_watch {
            let cols = self.size.columns;
            let row = (index / cols + self.size.rows - self.first_row) % self.size.rows;
            self.selection_overwritten |= (start..=end).contains(&(row * cols + index % cols));
        }
    }

    fn erase(&mut self, index: usize) {
        if self.cells[index].continuation && !index.is_multiple_of(self.size.columns) {
            self.mark_selection_write(index - 1);
            self.cells[index - 1] = Cell::default();
        }
        if self.cells[index].width == 2 && index % self.size.columns + 1 < self.size.columns {
            self.mark_selection_write(index + 1);
            self.cells[index + 1] = Cell::default();
        }
        if self.cells[index].width != 0 || self.cells[index].continuation {
            self.mark_selection_write(index);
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
                if self.cells[index].width > 0 && self.cells[index].text.len() + ch.len_utf8() <= 16
                {
                    self.mark_selection_write(index);
                    self.cells[index].text.push(ch);
                }
            }
            return;
        }
        if self.col + width > self.size.columns {
            self.col = 0;
            self.newline();
        }
        let index = self.index(self.row, self.col);
        self.mark_selection_write(index);
        self.erase(index);
        if width == 2 {
            self.mark_selection_write(index + 1);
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
                self.col = self.col.min(self.size.columns - 1);
                self.newline();
            }
            8 => self.col = self.col.min(self.size.columns - 1).saturating_sub(1),
            b'\t' => self.col = ((self.col / 8 + 1) * 8).min(self.size.columns - 1),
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
        let current = self.row * self.size.columns + self.col.min(self.size.columns - 1);
        match action {
            'A' => {
                self.col = self.col.min(self.size.columns - 1);
                self.row = self.row.saturating_sub(n);
            }
            'B' => {
                self.col = self.col.min(self.size.columns - 1);
                self.row = (self.row + n).min(self.size.rows - 1);
            }
            'C' => self.col = (self.col + n).min(self.size.columns - 1),
            'D' => self.col = self.col.min(self.size.columns - 1).saturating_sub(n),
            'G' => self.col = (n - 1).min(self.size.columns - 1),
            'H' | 'f' => {
                let second = params
                    .iter()
                    .nth(1)
                    .and_then(|p| p.first())
                    .copied()
                    .unwrap_or(1);
                self.row = (n - 1).min(self.size.rows - 1);
                self.col = usize::from(second.max(1) - 1).min(self.size.columns - 1);
            }
            'J' | 'K' => {
                let (start, end) = if action == 'J' {
                    (0, self.size.rows * self.size.columns)
                } else {
                    (
                        self.row * self.size.columns,
                        (self.row + 1) * self.size.columns,
                    )
                };
                let range = match first {
                    0 => current..end,
                    1 => start..current + 1,
                    2 => start..end,
                    _ => return,
                };
                for index in range {
                    self.erase(self.index(index / self.size.columns, index % self.size.columns));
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
    selection: Selection,
    pub(super) observation: ViewportObservation,
}

pub(super) type ViewportObservation =
    std::rc::Rc<std::cell::Cell<Option<(gpui_kit::AnyWindowHandle, GridSize)>>>;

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
            selection: Selection::default(),
            observation: Default::default(),
        }
    }

    pub(in crate::pages::connect) fn feed(
        &mut self,
        epoch: u64,
        encoding: TerminalEncoding,
        data: &[u8],
    ) {
        if self.epoch != epoch || self.encoding != encoding {
            self.reset(epoch, encoding);
        }
        self.screen.selection_watch = self.selection.range.or_else(|| {
            self.selection
                .anchor
                .map(|anchor| self.range(anchor, anchor))
        });
        let mut text = String::new();
        for chunk in data.chunks(INGRESS) {
            text.clear();
            text.reserve(self.decoder.max_utf8_buffer_length(chunk.len()).unwrap());
            let _ = self.decoder.decode_to_string(chunk, &mut text, false);
            self.parser.advance(&mut self.screen, text.as_bytes());
        }
        self.screen.selection_watch = None;
        if std::mem::take(&mut self.screen.selection_overwritten) {
            self.selection = Selection::default();
        }
    }

    pub(super) fn resize_grid(&mut self, columns: usize, rows: usize) -> bool {
        if self.screen.resize(GridSize::new(columns, rows)) {
            self.selection = Selection::default();
            true
        } else {
            false
        }
    }

    pub(super) fn grid_size(&self) -> GridSize {
        self.screen.size
    }

    pub(in crate::pages::connect) fn reset(&mut self, epoch: u64, encoding: TerminalEncoding) {
        self.epoch = epoch;
        self.encoding = encoding;
        self.decoder = encoding.codec().new_decoder_without_bom_handling();
        self.parser = vte::Parser::new();
        self.screen = Screen::new(self.screen.size);
        self.selection = Selection::default();
    }

    fn logical_cell(&self, index: usize) -> &Cell {
        let cols = self.screen.size.columns;
        &self.screen.line(index / cols)[index % cols]
    }

    fn lead_cell(&self, index: usize) -> usize {
        index - usize::from(self.logical_cell(index).continuation)
    }

    fn range(&self, a: usize, b: usize) -> (usize, usize) {
        let start = self.lead_cell(a.min(b));
        let end = self.lead_cell(a.max(b));
        (start, end + self.logical_cell(end).width.saturating_sub(1))
    }

    fn copied_cells(&self, start: usize, end: usize) -> String {
        let (start, end) = self.range(start, end);
        let cols = self.screen.size.columns;
        let mut text = String::new();
        for row in start / cols..=end / cols {
            if row != start / cols {
                text.push('\n');
            }
            let begin = start.max(row * cols);
            let finish = end.min((row + 1) * cols - 1);
            // Drop only the implicit unused cells to the right; literal spaces
            // written by the device are selectable contents.
            let Some(last) = (begin..=finish).rev().find(|&index| {
                let cell = self.logical_cell(index);
                cell.width > 0 || cell.continuation
            }) else {
                continue;
            };
            for index in begin..=last {
                let cell = self.logical_cell(index);
                if !cell.continuation {
                    if cell.text.is_empty() {
                        text.push(' ');
                    } else {
                        text.push_str(&cell.text);
                    }
                }
            }
        }
        text
    }

    pub(super) fn copy_selection(&self) -> Option<String> {
        let (start, end) = self.selection.range?;
        let text = self.copied_cells(start, end);
        (!text.trim().is_empty()).then_some(text)
    }

    fn word_range(&self, index: usize) -> Option<(usize, usize)> {
        let index = self.lead_cell(index);
        let ch = self.logical_cell(index).text.chars().next()?;
        if ch.is_whitespace() {
            return None;
        }
        let word = |index| {
            self.logical_cell(index)
                .text
                .chars()
                .next()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
        };
        if !word(index) {
            return Some(self.range(index, index));
        }
        let cols = self.screen.size.columns;
        let row_start = index / cols * cols;
        let mut start = index;
        while start > row_start {
            let previous = self.lead_cell(start - 1);
            if !word(previous) {
                break;
            }
            start = previous;
        }
        let mut end = index;
        loop {
            let next = end + self.logical_cell(end).width.max(1);
            if next >= row_start + cols || !word(next) {
                break;
            }
            end = next;
        }
        Some(self.range(start, end))
    }

    pub(super) fn select(
        &mut self,
        viewport: TerminalViewport,
        point: gpui_kit::Point<Pixels>,
        gesture: SelectGesture,
    ) -> bool {
        let index = viewport.cell(point, self.screen.size);
        let old = self.selection;
        match gesture {
            SelectGesture::Begin(clicks) if clicks >= 2 => {
                self.selection = Selection {
                    range: self.word_range(index),
                    anchor: None,
                };
            }
            SelectGesture::Begin(_) => {
                self.selection = Selection {
                    range: None,
                    anchor: Some(index),
                };
            }
            SelectGesture::Extend | SelectGesture::End => {
                if let Some(anchor) = self.selection.anchor {
                    self.selection.range = (index != anchor || self.selection.range.is_some())
                        .then(|| self.range(anchor, index));
                }
                if matches!(gesture, SelectGesture::End) {
                    self.selection.anchor = None;
                }
            }
        }
        self.selection != old
    }

    pub(super) fn smoke_starts_with(&self, prefix: &str) -> bool {
        self.screen
            .line(0)
            .iter()
            .map(|cell| cell.text.as_str())
            .collect::<String>()
            .starts_with(prefix)
    }

    // Only paint occupied runs; blank cells and unused canvas space are one
    // continuous target. Anchor runs by grid column so Unicode fallback fonts
    // cannot displace following text.
    pub(super) fn render_viewport(
        &self,
        family: gpui_kit::SharedString,
        font: f32,
        column: Pixels,
        line_height: Pixels,
        focus: FocusHandle,
        probe: Option<super::terminal_toolbar::Probe>,
    ) -> Div {
        let screen = &self.screen;
        let focused_cursor = focus.clone();
        let cursor = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let focused = focused_cursor.is_focused(window) && window.is_window_active();
                if focused {
                    window.paint_quad(fill(bounds, rgb(palette::CURSOR)));
                }
                super::terminal_toolbar::probe_terminal_cursor(
                    probe.as_ref(),
                    focused.then_some(bounds),
                );
            },
        )
        .absolute()
        .left(column * screen.col.min(screen.size.columns - 1) as f32)
        .top(line_height * (screen.row + 1) as f32 - px(palette::CURSOR_HEIGHT))
        .w(column)
        .h(px(palette::CURSOR_HEIGHT));

        let content = div()
            .absolute()
            .inset(px(palette::INSET))
            .overflow_hidden()
            .font_family(family)
            .text_size(px(font))
            .line_height(line_height)
            .children((0..screen.size.rows).filter_map(|index| {
                let line = screen.line(index);
                let row_start = index * screen.size.columns;
                let row_end = row_start + screen.size.columns - 1;
                let selected = self
                    .selection
                    .range
                    .filter(|&(start, end)| start <= row_end && end >= row_start)
                    .map(|(start, end)| {
                        (
                            start.max(row_start) - row_start,
                            end.min(row_end) - row_start,
                        )
                    });
                if selected.is_none() && line.iter().all(|cell| cell.width == 0) {
                    return None;
                }
                let mut row = div()
                    .absolute()
                    .top(line_height * index as f32)
                    .left_0()
                    .w_full()
                    .h(line_height)
                    .children(selected.map(|(start, end)| {
                        div()
                            .absolute()
                            .top_0()
                            .left(column * start as f32)
                            .w(column * (end - start + 1) as f32)
                            .h_full()
                            .bg(rgb(palette::SELECTION))
                    }));
                let mut run = String::new();
                let mut ink = None;
                let mut start = 0;
                let flush = |row: Div, run: &mut String, start: usize, ink: Option<u8>| {
                    if run.is_empty() {
                        row
                    } else {
                        row.child(
                            div()
                                .absolute()
                                .left(column * start as f32)
                                .top_0()
                                .whitespace_nowrap()
                                .text_color(rgb(ink.map_or(palette::INK, |color| {
                                    terminal_ansi::indexed(color, true)
                                })))
                                .child(std::mem::take(run)),
                        )
                    }
                };
                for (index, cell) in line.iter().enumerate() {
                    if cell.continuation {
                        continue;
                    }
                    let ascii = cell.width == 1 && cell.text.is_ascii();
                    if !ascii || ink != cell.ink {
                        row = flush(row, &mut run, start, ink);
                    }
                    if cell.width == 0 {
                        continue;
                    }
                    if run.is_empty() {
                        start = index;
                        ink = cell.ink;
                    }
                    run.push_str(&cell.text);
                    if !ascii {
                        row = flush(row, &mut run, start, ink);
                    }
                }
                Some(flush(row, &mut run, start, ink))
            }))
            .child(cursor);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .rounded(corner::LG)
            .bg(rgb(palette::BACKGROUND))
            .border_1()
            .border_color(rgb(palette::EDGE))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screen_selection_copies_wide_cells_once_across_rows() {
        let mut screen = TerminalScreen::new(1, TerminalEncoding::Utf8);
        screen.resize_grid(8, 3);
        screen.feed(1, TerminalEncoding::Utf8, b"A\xe4\xb8\xadB\r\nNEXT");
        assert_eq!(screen.copied_cells(2, 9), "\u{4e2d}B\nNE");
        assert_eq!(screen.copied_cells(9, 2), "\u{4e2d}B\nNE");
    }

    #[test]
    fn selection_drag_and_word_select_invalidate_after_grid_changes() {
        use gpui_kit::{Bounds, point, size};
        let mut screen = TerminalScreen::new(1, TerminalEncoding::Utf8);
        screen.resize_grid(8, 3);
        screen.feed(1, TerminalEncoding::Utf8, b"A\xe4\xb8\xadB\r\nNEXT");
        let view = TerminalViewport {
            bounds: Bounds::new(point(px(100.), px(200.)), size(px(64.), px(48.))),
            column: px(8.),
            row_height: px(16.),
        };
        let a = point(px(119.), px(201.));
        let b = point(px(110.), px(217.));
        assert!(screen.select(view, a, SelectGesture::Begin(1)));
        assert!(screen.copy_selection().is_none());
        assert!(screen.select(view, b, SelectGesture::Extend));
        assert!(screen.select(view, b, SelectGesture::End));
        assert_eq!(screen.copy_selection().as_deref(), Some("\u{4e2d}B\nNE"));
        screen.feed(1, TerminalEncoding::Utf8, b"\x1b[31m");
        assert!(
            screen.copy_selection().is_some(),
            "style-only SGR changes no cells"
        );
        assert!(screen.select(view, a, SelectGesture::Begin(2)));
        assert_eq!(screen.copy_selection().as_deref(), Some("A\u{4e2d}B"));
        screen.feed(1, TerminalEncoding::Utf8, b"X\x1b[6n\x1b]52;c;ignored\x07");
        assert_eq!(screen.copy_selection().as_deref(), Some("A\u{4e2d}B"));
        screen.feed(1, TerminalEncoding::Utf8, b"\x1b[1;2H!");
        assert!(
            screen.copy_selection().is_none(),
            "no copying stale cells after RX"
        );
        assert!(screen.select(view, point(px(101.), px(201.)), SelectGesture::Begin(2)));
        assert!(screen.resize_grid(9, 3));
        assert!(
            screen.copy_selection().is_none(),
            "no copying coordinates from the prior grid"
        );
    }

    #[test]
    fn copy_modifier_is_local_and_does_not_become_terminal_bytes() {
        let key = gpui_kit::Keystroke::parse(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        })
        .unwrap();
        assert!(is_copy(&key));
        assert!(key_bytes(&key, TerminalEncoding::Utf8).is_none());
        assert!(!is_copy(&gpui_kit::Keystroke::parse("c").unwrap()));
        assert!(!is_copy(&gpui_kit::Keystroke::parse("ctrl-v").unwrap()));
    }
    #[test]
    fn resize_keeps_partial_parser_and_decoding_and_uses_new_columns() {
        let mut view = TerminalScreen::new(1, TerminalEncoding::Utf8);
        view.feed(1, TerminalEncoding::Utf8, b"boot\x1b[3");
        view.resize_grid(100, 30);
        assert_eq!(view.screen.line(0).len(), 100);
        view.feed(1, TerminalEncoding::Utf8, b"2m\xe4");
        view.resize_grid(108, 32);
        view.feed(1, TerminalEncoding::Utf8, b"\xb8\xad");
        assert!(view.smoke_starts_with("boot\u{4e2d}"));
        assert_eq!(view.screen.line(0)[4].ink, Some(2));
        assert!(view.screen.line(0)[5].continuation);
        view.feed(1, TerminalEncoding::Utf8, b"\x1b[1;101HX");
        assert_eq!(view.screen.line(0)[100].text, "X");
        assert_eq!(view.screen.row, 0);
    }

    #[test]
    fn viewport_constraints_and_console_contrast() {
        use gpui_kit::size;
        let grid = GridSize::fit(size(px(1820.), px(920.)), px(8.), px(20.)).unwrap();
        for temporary in [
            size(px(0.), px(920.)),
            size(px(1820.), px(10.)),
            size(px(f32::NAN), px(920.)),
        ] {
            assert!(GridSize::fit(temporary, px(8.), px(20.)).is_none());
        }
        assert_eq!((grid.columns, grid.rows), (227, 46));
        assert_eq!((GridSize::new(usize::MAX, usize::MAX)).rows, MAX_ROWS);
        assert_eq!(GridSize::new(usize::MAX, usize::MAX).columns, MAX_COLUMNS);
        assert_eq!(GridSize::new(0, 0).columns, 2);
        assert_eq!(GridSize::new(0, 0).rows, 1);
        let luminance = |rgb: u32| {
            let linear = |i| {
                let channel = ((rgb >> i) & 255u32) as f32 / 255.;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
        };
        let contrast = |a: u32, b: u32| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        assert!(contrast(palette::BACKGROUND, palette::INK) >= 4.5);
        for index in 0..16 {
            assert!(contrast(palette::BACKGROUND, terminal_ansi::indexed(index, true)) >= 4.5);
        }
        assert!(contrast(palette::BACKGROUND, palette::EDGE) >= 3.);
        assert!(contrast(palette::BACKGROUND, palette::CURSOR) >= 3.);
    }

    #[test]
    fn shrink_retains_scrolled_rows_repairs_right_edge_and_clear_keeps_geometry() {
        let mut s = super::super::Session::new(1, "uart", 0);
        let mut view = TerminalScreen::new(s.epoch, s.encoding);
        view.resize_grid(5, 3);
        view.feed(s.epoch, s.encoding, b"1\r\n2\r\n3abc\xe4\xb8\xad\r\n4");
        // The wide glyph has wrapped before "4". The cursor and nearby data
        // are in the bottom two rows, and the physical ring has rotated.
        assert_ne!(view.screen.first_row, 0);
        assert!(view.resize_grid(2, 2));
        assert_eq!(view.screen.first_row, 0);
        assert_eq!(view.screen.line(1)[0].text, "4");
        assert_eq!(view.screen.row, 1);
        assert!(view.screen.line(0)[1].continuation);

        view.feed(s.epoch, s.encoding, b"\x1b[1;2H\xe4\xb8\xad");
        assert!(view.resize_grid(3, 2));
        view.feed(s.epoch, s.encoding, b"\x1b[1;2H\xe4\xb8\xad");
        assert!(view.resize_grid(2, 2));
        assert!(view.screen.line(0)[1].text.is_empty());

        s.screen = Some(Box::new(view));
        s.reset_screen();
        let view = s.screen.as_ref().unwrap();
        assert_eq!((view.screen.size.columns, view.screen.size.rows), (2, 2));
        assert!(view.screen.cells.iter().all(|cell| cell.text.is_empty()));
    }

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
