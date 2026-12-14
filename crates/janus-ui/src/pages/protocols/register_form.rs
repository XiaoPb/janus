use super::*;
use janus_services::Gh3220Command;

pub(super) fn allowed(r: &CommandRow, p: &Profile, session: bool) -> bool {
    session
        && r.state == RowState::Register
        && p.protocol == "gh-uprotocol"
        && matches!(
            r.capability.as_deref(),
            Some("gh3220.reg_read" | "gh3220.reg_write")
        )
        && p.commands
            .iter()
            .any(|cmd| Some(&cmd.id) == r.capability.as_ref())
}

pub(super) fn word(text: &str) -> Option<u16> {
    let s = text.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if s.len() > 4 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(s, 16).ok()
}
fn parse(read: bool, addr: &str, params: &str) -> Option<Gh3220Command> {
    let addr = word(addr)?;
    if read {
        let count = params.trim().parse::<u8>().ok()?;
        (1..=114)
            .contains(&count)
            .then_some(Gh3220Command::RegRead { addr, count })
    } else {
        let values = params
            .split([',', '，'])
            .take(115)
            .map(word)
            .collect::<Option<Vec<_>>>()?;
        (1..=114)
            .contains(&values.len())
            .then_some(Gh3220Command::RegWrite { addr, values })
    }
}
pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    cx: &Context<JanusApp>,
) -> Result<Gh3220Command, String> {
    let read = r.capability.as_deref() == Some("gh3220.reg_read");
    let get = |name: &str| {
        q.inputs
            .get(&format!("{}.{}", r.id, name))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    };
    parse(
        read,
        &get("addr"),
        &get(if read { "count" } else { "values" }),
    )
    .ok_or_else(|| {
        if read {
            tr(
                en,
                "请输入 16 位十六进制地址和 1–114 的十进制数量。",
                "Enter a 16-bit hex address and a decimal count from 1 to 114.",
            )
        } else {
            tr(
                en,
                "请输入 16 位十六进制地址和 1–114 个十六进制值，以逗号分隔。",
                "Enter a 16-bit hex address and 1–114 comma-separated hex words.",
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn register_values_are_hex_counts_are_decimal() {
        assert_eq!(
            parse(true, "0x12aB", "10"),
            Some(Gh3220Command::RegRead {
                addr: 0x12ab,
                count: 10
            })
        );
        assert_eq!(
            parse(false, "1234", "0x5678， 00 ,FFFF"),
            Some(Gh3220Command::RegWrite {
                addr: 0x1234,
                values: vec![0x5678, 0, 65535]
            })
        );
        for value in ["0", "115", "0xff", "-1", ""] {
            assert!(parse(true, "12", value).is_none());
        }
        for value in ["0x", "12,,45", "-1", "10000", "", "1,"] {
            assert!(parse(false, "12", value).is_none());
        }
        assert!(parse(false, "12", &vec!["1"; 115].join(",")).is_none());
    }
    #[test]
    fn register_rows_require_explicit_service_gate_and_profile() {
        let mut p = janus_services::profile::builtin("gh-uprotocol").unwrap();
        let schema = command_schema::builtin(p.protocol).unwrap();
        let rows: Vec<_> = schema
            .pages
            .iter()
            .flat_map(|page| &page.rows)
            .filter(|r| allowed(r, &p, true))
            .collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| !allowed(r, &p, false)));
        p.commands.clear();
        assert!(rows.iter().all(|r| !allowed(r, &p, true)));
    }
}
