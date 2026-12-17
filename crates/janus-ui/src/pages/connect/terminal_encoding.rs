use encoding_rs::{BIG5, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TerminalEncoding {
    #[default]
    Utf8,
    Gbk,
    Gb18030,
    Big5,
    ShiftJis,
}
impl TerminalEncoding {
    pub(crate) const ALL: [Self; 5] = [
        Self::Utf8,
        Self::Gbk,
        Self::Gb18030,
        Self::Big5,
        Self::ShiftJis,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Gbk => "GBK",
            Self::Gb18030 => "GB18030",
            Self::Big5 => "Big5",
            Self::ShiftJis => "Shift-JIS",
        }
    }

    pub(crate) const fn codec(self) -> &'static Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Gbk => GBK,
            Self::Gb18030 => GB18030,
            Self::Big5 => BIG5,
            Self::ShiftJis => SHIFT_JIS,
        }
    }

    pub(crate) fn encode(self, text: &str) -> Result<Vec<u8>, &'static str> {
        let (bytes, _, unmappable) = self.codec().encode(text);
        if unmappable {
            return Err("当前编码无法发送此文本 / Text is not representable in this encoding");
        }
        Ok(bytes.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_limit_is_checked_on_encoded_bytes_including_eol() {
        let mut s = super::super::Session::new(1, "uart", 0);
        s.encoding = TerminalEncoding::Gbk;
        s.eol = 3;
        let accepted = "中".repeat(2047);
        let oversized = "中".repeat(2048);
        s.send(s.epoch, &accepted, 0).unwrap();
        let payload = &s.lines.back().unwrap().data;
        assert_eq!(payload.len(), 4096);
        assert_eq!(&payload[..2], &[0xd6, 0xd0]);
        assert!(payload.ends_with(b"\r\n"));
        assert!(s.send(s.epoch, &oversized, 0).is_err());
        assert!(s.send(s.epoch, "😀", 0).is_err());
        assert_eq!(s.tx, 4096);
    }

    #[test]
    fn exact_wire_encoding_and_reject_unmappable_text() {
        let samples: [(TerminalEncoding, &str, &[u8]); 5] = [
            (TerminalEncoding::Utf8, "中", b"\xe4\xb8\xad"),
            (TerminalEncoding::Gbk, "中", b"\xd6\xd0"),
            (TerminalEncoding::Gb18030, "😀", b"\x94\x39\xfc\x36"),
            (TerminalEncoding::Big5, "中", b"\xa4\xa4"),
            (TerminalEncoding::ShiftJis, "中", b"\x92\x86"),
        ];
        for (encoding, sample, bytes) in samples {
            assert_eq!(encoding.encode(sample).unwrap(), bytes);
            assert_eq!(
                encoding.codec().decode_without_bom_handling(bytes).0,
                sample
            );
        }
        for encoding in [
            TerminalEncoding::Gbk,
            TerminalEncoding::Big5,
            TerminalEncoding::ShiftJis,
        ] {
            assert!(encoding.encode("😀").is_err(), "{encoding:?}");
        }
    }
}
