//! Display-only SGR. Never dispatch terminal commands or mutate captured bytes.
use super::TextDecoration;
use gpui_kit::{HighlightStyle, rgb};

// Darker ANSI inks on paper, lighter inks on dark surfaces.
const LIGHT: [u32; 16] = [
    0x171717, 0xa21721, 0x166534, 0x845500, 0x1749ad, 0x86198f, 0x0e6070, 0x555555, 0x404040,
    0xc52231, 0x147438, 0x946000, 0x245ed6, 0xab218d, 0x047382, 0x666666,
];
const DARK: [u32; 16] = [
    0x9ca3af, 0xff7777, 0x66d990, 0xeab953, 0x79aaff, 0xe987df, 0x52cedc, 0xd3d5da, 0xb8bfca,
    0xff9c98, 0x8dfca0, 0xffde73, 0xa3caff, 0xffaded, 0x8af5ff, 0xffffff,
];

#[derive(Default)]
pub(super) struct Stream {
    pending: String,
    foreground: Option<u32>,
    background: Option<u32>,
}

pub(in crate::pages::connect::workspace) fn indexed(i: u8, dark: bool) -> u32 {
    match i {
        0..=15 => {
            if dark {
                DARK[i as usize]
            } else {
                LIGHT[i as usize]
            }
        }
        16..=231 => {
            let k = i - 16;
            let level = |v: u8| [0u32, 95, 135, 175, 215, 255][v as usize];
            (level(k / 36) << 16) | (level((k / 6) % 6) << 8) | level(k % 6)
        }
        _ => u32::from(8 + (i - 232) * 10) * 0x010101,
    }
}

impl Stream {
    fn sgr(&mut self, params: &str, dark: bool) {
        let mut args = params.split(';').map(|s| {
            if s.is_empty() {
                Some(0)
            } else {
                s.parse::<u8>().ok()
            }
        });
        while let Some(Some(code)) = args.next() {
            match code {
                0 => {
                    self.foreground = None;
                    self.background = None;
                }
                39 => self.foreground = None,
                49 => self.background = None,
                30..=37 => self.foreground = Some(indexed(code - 30, dark)),
                90..=97 => self.foreground = Some(indexed(code - 90 + 8, dark)),
                40..=47 => self.background = Some(indexed(code - 40, !dark)),
                100..=107 => self.background = Some(indexed(code - 100 + 8, !dark)),
                38 | 48 => {
                    let color = match args.next() {
                        Some(Some(5)) => {
                            let Some(Some(i)) = args.next() else {
                                return;
                            };
                            indexed(i, if code == 38 { dark } else { !dark })
                        }
                        Some(Some(2)) => {
                            let [Some(Some(r)), Some(Some(g)), Some(Some(b))] =
                                [args.next(), args.next(), args.next()]
                            else {
                                return;
                            };
                            u32::from_be_bytes([0, r, g, b])
                        }
                        _ => return,
                    };
                    if code == 38 {
                        self.foreground = Some(color)
                    } else {
                        self.background = Some(color)
                    }
                }
                _ => {}
            }
        }
    }

    fn paint(&self, part: &str, out: &mut String, spans: &mut Vec<TextDecoration>) {
        let start = out.len();
        out.push_str(part);
        if !part.is_empty()
            && (self.foreground.is_some() || self.background.is_some())
            && spans.len() < 32768
        {
            spans.push(TextDecoration::new(
                start..out.len(),
                HighlightStyle {
                    color: self.foreground.map(|v| rgb(v).into()),
                    background_color: self.background.map(|v| rgb(v).into()),
                    ..Default::default()
                },
            ));
        }
    }

    pub(super) fn append(
        &mut self,
        text: &str,
        dark: bool,
        out: &mut String,
        spans: &mut Vec<TextDecoration>,
    ) {
        if self.pending.is_empty() && !text.contains('\x1b') {
            self.paint(text, out, spans);
            return;
        }
        let mut start = 0;
        for (i, ch) in text.char_indices() {
            if ch == '\x1b' {
                self.paint(&text[start..i], out, spans);
                self.pending.clear();
                self.pending.push(ch);
                start = i + 1;
            } else if !self.pending.is_empty() {
                if (self.pending.len() == 1 && ch == '[')
                    || (self.pending.len() > 1
                        && (ch.is_ascii_digit() || ch == ';')
                        && self.pending.len() < 96)
                {
                    self.pending.push(ch);
                    start = i + 1;
                } else {
                    let seq = std::mem::take(&mut self.pending);
                    if ch == 'm' && seq.len() > 1 {
                        self.sgr(&seq[2..], dark);
                        start = i + 1;
                    } else {
                        out.push_str(&seq);
                    }
                }
            }
        }
        self.paint(&text[start..], out, spans);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ansi_chunked_sgr() {
        let mut stream = Stream::default();
        let mut out = String::new();
        let mut spans = vec![];
        for fragment in [
            "\x1b[0m\x1b[1;3",
            "1m红色\x1b[39m.\x1b[38;5;196m红\x1b[m\x1b[38;2;20;45;66m蓝\x1b[0m!",
        ] {
            stream.append(fragment, false, &mut out, &mut spans);
        }
        assert_eq!(out, "红色.红蓝!");
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].range, 0..6);
        let indexed_red = 0xff0000;
        let fixture_rgb = 0x142d42;
        assert_eq!(spans[1].style.color, Some(rgb(indexed_red).into()));
        assert_eq!(spans[2].style.color, Some(rgb(fixture_rgb).into()));
    }
}
