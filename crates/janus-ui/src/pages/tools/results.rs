//! Result rows are rebuilt from current input, never from a previously valid calculation.
use super::*;
fn rows(op: Operation, input: &str, en: bool) -> Result<Vec<(&'static str, String)>, &'static str> {
    let w = |z, e| if en { e } else { z };
    let result = if matches!(op, CrcHex | CrcAscii) {
        String::new()
    } else {
        calculate(op, input)?
    };
    let mut rows = Vec::new();
    match op {
        HexToText | TextToHex => {
            let bytes = if op == HexToText {
                result.len()
            } else {
                input.len()
            };
            rows.push((w("转换结果", "Result"), result));
            rows.push((
                w("字节数", "Length"),
                format!("{bytes} {}", w("字节", "bytes")),
            ));
            rows.push((w("反向转换", "Reverse"), input.to_owned()));
        }
        Base64 | FromBase64 => {
            let text = if op == Base64 { input } else { &result };
            let binary = text
                .bytes()
                .map(|b| format!("{b:08b}"))
                .collect::<Vec<_>>()
                .join("  ");
            rows.push((w("文本", "Text"), text.to_owned()));
            rows.push(("HEX", calculate(TextToHex, text)?));
            rows.push(("Base64", calculate(Base64, text)?));
            rows.push((w("二进制", "Binary"), binary));
        }
        CrcHex | CrcAscii => {
            let crc = local::checksum(op, input)?;
            let [lo, hi] = crc.to_le_bytes();
            rows.push((w("校验值", "CRC-16/MODBUS"), format!("0x{crc:04X}")));
            rows.push((
                w("低字节先发", "Low byte first"),
                format!("{lo:02X} {hi:02X}"),
            ));
            rows.push((
                w("高字节先发", "High byte first"),
                format!("{hi:02X} {lo:02X}"),
            ));
        }
    }
    Ok(rows)
}
#[inline(never)]
pub(super) fn view(op: Operation, input: &str, t: Tokens, en: bool) -> Div {
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .rounded(crate::ui::design::corner::MD)
        .bg(crate::theme::glass::fill(
            t,
            t.background,
            crate::theme::glass::Layer::Preview,
        ))
        .p(px(space::MD));
    match rows(op, input, en) {
        Err(msg) => list.child(
            div()
                .text_color(rgb(t.danger))
                .child(labels::label(en, msg)),
        ),
        Ok(values) => {
            for (name, value) in values {
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(space::XS))
                        .child(note(&t, name))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(RESULT_TEXT))
                                .text_color(rgb(t.ink))
                                .child(value),
                        ),
                );
            }
            list
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Operation::*, rows};
    #[test]
    fn hex_result_length_follows_current_language() {
        assert_eq!(rows(TextToHex, "Hi", false).unwrap()[1].1, "2 字节");
        assert_eq!(rows(TextToHex, "Hi", true).unwrap()[1].1, "2 bytes");
        assert_eq!(rows(HexToText, "48 69", false).unwrap()[1].1, "2 字节");
    }
    #[test]
    fn rows_follow_edited_input() {
        let values = rows(FromBase64, "SGk=", false).unwrap();
        assert_eq!(values[0].1, "Hi");
        assert_eq!(values[1].1, "48 69");
        assert_eq!(values[3].1, "01001000  01101001");
        let crc = rows(CrcAscii, "123456789", true).unwrap();
        assert_eq!(crc[1].1, "37 4B");
        assert_eq!(crc[2].1, "4B 37");
        assert!(rows(HexToText, "4G", true).is_err());
        assert!(rows(FromBase64, "SGk", false).is_err());
    }
}
