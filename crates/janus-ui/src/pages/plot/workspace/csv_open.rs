use super::{CsvIssue, Dataset, Import, records};

// Only the initial file-open path may recognize a logger preamble.
pub(super) fn prepare(file: &mut Import) -> Result<Dataset, CsvIssue> {
    let original = match file.parse() {
        Ok(data) => return Ok(data),
        Err(
            e @ (CsvIssue::Width { line: 2, .. }
            | CsvIssue::Header(1, _)
            | CsvIssue::InvalidQuote(1)),
        ) => e,
        Err(e) => return Err(e),
    };
    if !file.header || file.skip.trim() != "0" || !logger_prefix(&file.raw) {
        return Err(original);
    }

    let previous = std::mem::replace(&mut file.skip, "1".into());
    let result = file.parse();
    if result.is_ok() {
        return result;
    }
    if file.auto_time
        && file.time_column.is_none()
        && file.rate.trim().is_empty()
        && matches!(
            &result,
            Err(CsvIssue::InvalidNumber(..) | CsvIssue::TimeOrder(..))
        )
    {
        // Device counters are not necessarily seconds. Retain the column as data.
        file.auto_time = false;
        if let Ok(data) = file.parse() {
            return Ok(data);
        }
        file.auto_time = true;
    }
    file.skip = previous;
    result
}

fn logger_prefix(raw: &str) -> bool {
    let mut lines = raw.trim_start_matches('\u{feff}').lines();
    let Some(info) = lines.next().and_then(metadata) else {
        return false;
    };
    let mut row = || {
        let mut rows = records(lines.next()?, 1).ok()?;
        rows.pop().map(|(_, cells)| cells)
    };
    let Some(header) = row() else {
        return false;
    };
    header.len() >= 2
        && match info {
            Preamble::Json => true,
            Preamble::KeyValue(width) => width >= 2 && width != header.len(),
        }
        && header
            .iter()
            .all(|name| !name.trim().is_empty() && name.trim().parse::<f64>().is_err())
        && (0..2).all(|_| {
            row().is_some_and(|cells| {
                cells.len() == header.len()
                    && cells
                        .iter()
                        .all(|cell| cell.trim().parse::<f64>().is_ok_and(f64::is_finite))
            })
        })
}

enum Preamble {
    Json,
    KeyValue(usize),
}
fn metadata(line: &str) -> Option<Preamble> {
    if line.trim_start().starts_with('{') {
        let object =
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(line).ok()?;
        return (!object.is_empty() && object.keys().all(|k| !k.trim().is_empty()))
            .then_some(Preamble::Json);
    }
    let mut rows = records(line, 1).ok()?;
    let (_, info) = rows.pop()?;
    info.iter()
        .all(|cell| {
            cell.split_once(':').is_some_and(|(key, value)| {
                key.chars().any(char::is_alphabetic) && !value.trim().is_empty()
            })
        })
        .then_some(Preamble::KeyValue(info.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_preamble_can_contain_commas_and_empty_values() {
        let mut file =
            Import::picked("{\"kind\":\"x,y\",\"id\":\"\"}\ntime,a,b\n2,1,2\n1,3,4".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(data.x, [0, 1]);
        assert!(!file.auto_time);
    }

    #[test]
    fn json_preamble_field_count_need_not_differ_from_csv_width() {
        let mut file = Import::picked("{\"id\":1,\"version\":2}\ntime,a\n1,2\n2,3".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(file.skip, "1");
        assert_eq!(data.values[0], [Some(2.0), Some(3.0)]);
    }

    #[test]
    fn logger_retains_counter_without_guessing_units() {
        for times in [["1000000000000", "1000000000001"], ["2", "1"]] {
            let mut file = Import::picked(format!(
                "\u{feff}\"kind:x,y\",\"id:b\"\r\ntime,a,b\r\n{},1,2\r\n{},3,4\r\n",
                times[0], times[1]
            ));
            let data = prepare(&mut file).unwrap();
            assert_eq!(file.skip, "1");
            assert!(!file.auto_time);
            assert_eq!(data.x, [0, 1]);
            assert_eq!(data.names, ["time", "a", "b"]);
            assert_eq!(data.values[0][0], Some(times[0].parse().unwrap()));
        }
    }

    #[test]
    fn ordinary_csv_and_explicit_time_remain_strict() {
        let mut ordinary = Import::picked("a,b\nx,y,z\n1,2,3\n4,5,6".into());
        assert!(matches!(
            prepare(&mut ordinary),
            Err(CsvIssue::Width { line: 2, .. })
        ));
        assert_eq!(ordinary.skip, "0");
        let mut explicit = Import::picked("id:a,type:b\ntime,a,b\n2,1,2\n1,3,4".into());
        explicit.time_column = Some(0);
        assert_eq!(
            prepare(&mut explicit).unwrap_err(),
            CsvIssue::TimeOrder(4, 1)
        );
        assert_eq!(explicit.skip, "0");
        assert!(explicit.auto_time);
    }

    #[test]
    fn valid_seconds_and_all_rows_survive() {
        let mut file = Import::picked("id:a,type:b\ntime,a,b\n1,2,3\n2,3,4".into());
        let data = prepare(&mut file).unwrap();
        assert_eq!(data.x, [1_000_000_000, 2_000_000_000]);
        assert_eq!(data.names, ["a", "b"]);
        assert!(file.auto_time);
    }
}
