//! Line oriented text protocol.
//!
//! A serial device that writes plain text frames is by far the most common case
//! for a COM bridge, so this protocol only does two things: split received bytes
//! into lines and hand them to the service layer. Bytes are accumulated across
//! packets so a line split over two USB reads is still delivered once, and the
//! internal buffer is bounded so a device streaming garbage without newlines
//! cannot exhaust memory.

pub(crate) mod codec;

/// Stable protocol identifier used by the UI and by device bindings.
pub const PROTOCOL_ID: &str = "plain-text";

/// Upper bound for a single pending line, in bytes.
pub const MAX_PENDING_BYTES: usize = 64 * 1024;

/// One complete line produced by [`PlainTextProtocol`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLine {
    pub text: String,
    /// `true` when the line ended with `\n`; `false` when the buffer overflowed
    /// or a flush forced the pending text out.
    pub terminated: bool,
}

/// Splits a byte stream into text lines.
#[derive(Debug, Default)]
pub struct PlainTextProtocol {
    pending: Vec<u8>,
    dropped_bytes: u64,
    lines: u64,
}

impl PlainTextProtocol {
    pub fn id(&self) -> &'static str {
        PROTOCOL_ID
    }

    /// Number of lines produced so far.
    pub fn line_count(&self) -> u64 {
        self.lines
    }

    /// Bytes discarded because a line exceeded [`MAX_PENDING_BYTES`].
    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    /// Feeds received bytes and returns every line completed by them.
    ///
    /// `\r\n` and a lone `\n` both terminate a line; a trailing `\r` is removed
    /// so Windows line endings do not leak into the terminal view.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TextLine> {
        let mut lines = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.pending);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.lines += 1;
                lines.push(TextLine {
                    text: String::from_utf8_lossy(&line).into_owned(),
                    terminated: true,
                });
                continue;
            }
            if self.pending.len() >= MAX_PENDING_BYTES {
                let line = std::mem::take(&mut self.pending);
                self.dropped_bytes += 1;
                self.lines += 1;
                lines.push(TextLine {
                    text: String::from_utf8_lossy(&line).into_owned(),
                    terminated: false,
                });
            }
            self.pending.push(byte);
        }
        lines
    }

    /// Returns pending text without a terminating newline, if any.
    ///
    /// Used when a connection closes so the last partial line is not lost.
    pub fn flush(&mut self) -> Option<TextLine> {
        if self.pending.is_empty() {
            return None;
        }
        let mut line = std::mem::take(&mut self.pending);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        self.lines += 1;
        Some(TextLine {
            text: String::from_utf8_lossy(&line).into_owned(),
            terminated: false,
        })
    }

    /// Encodes text for transmission, appending `\n` when missing.
    pub fn encode(&self, text: &str) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        if !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[TextLine]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }

    #[test]
    fn complete_lines_are_split_on_lf() {
        let mut protocol = PlainTextProtocol::default();

        let lines = protocol.feed(b"alpha\nbeta\n");

        assert_eq!(texts(&lines), ["alpha", "beta"]);
        assert_eq!(protocol.line_count(), 2);
        assert!(lines.iter().all(|line| line.terminated));
    }

    #[test]
    fn crlf_is_normalised_to_a_single_break() {
        let mut protocol = PlainTextProtocol::default();

        let lines = protocol.feed(b"alpha\r\nbeta\r\n");

        assert_eq!(texts(&lines), ["alpha", "beta"]);
    }

    #[test]
    fn a_line_split_across_packets_is_delivered_once() {
        let mut protocol = PlainTextProtocol::default();

        assert!(protocol.feed(b"tempe").is_empty());
        assert!(protocol.feed(b"rature=36").is_empty());
        let lines = protocol.feed(b".6\n");

        assert_eq!(texts(&lines), ["temperature=36.6"]);
    }

    #[test]
    fn flush_returns_the_trailing_partial_line() {
        let mut protocol = PlainTextProtocol::default();

        let lines = protocol.feed(b"partial");

        assert!(lines.is_empty());
        assert_eq!(
            protocol.flush(),
            Some(TextLine {
                text: "partial".to_owned(),
                terminated: false,
            })
        );
        assert_eq!(protocol.flush(), None);
    }

    #[test]
    fn non_utf8_bytes_are_replaced_instead_of_panicking() {
        let mut protocol = PlainTextProtocol::default();

        let lines = protocol.feed(&[0xff, 0xfe, b'o', b'k', b'\n']);

        assert_eq!(texts(&lines), ["\u{fffd}\u{fffd}ok"]);
    }

    #[test]
    fn oversized_lines_are_emitted_and_counted_as_dropped() {
        let mut protocol = PlainTextProtocol::default();
        let chunk = vec![b'a'; MAX_PENDING_BYTES];

        let mut lines = protocol.feed(&chunk);
        lines.extend(protocol.feed(b"tail\n"));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text.len(), MAX_PENDING_BYTES);
        assert!(!lines[0].terminated);
        assert_eq!(lines[1].text, "tail");
        assert_eq!(protocol.dropped_bytes(), 1);
        assert!(protocol.pending.is_empty());
    }

    #[test]
    fn encode_appends_a_newline_only_when_missing() {
        let protocol = PlainTextProtocol::default();

        assert_eq!(protocol.encode("ping"), b"ping\n".to_vec());
        assert_eq!(protocol.encode("ping\n"), b"ping\n".to_vec());
    }
}
