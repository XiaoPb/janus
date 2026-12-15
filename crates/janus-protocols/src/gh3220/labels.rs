//! Presentation aliases only. Identity, ordering and group boundaries come
//! from the decoded record; no label is ever parsed to recover an ID.

/// ComBridge src/pages/Gh3220/monitorChartData.ts (RAW, AGC, ACC);
/// src-tauri/src/gh3220/csv_writer.rs (cap/temp); protocol 搂5.2 (gyro/amb).
pub fn field_label(function_id: u8, key: &str) -> Option<String> {
    let suffix = key.strip_prefix(&format!("f{function_id}."))?;
    let (kind, value) = suffix.strip_suffix(']')?.split_once('[')?;
    if matches!(kind, "gs" | "gyro") && matches!(value, "x" | "y" | "z") {
        let group = if kind == "gs" { "ACC" } else { "GYRO" };
        return Some(format!("{group}_{}", value.to_ascii_uppercase()));
    }
    let index = value.parse::<u8>().ok()?;
    if value != index.to_string() {
        return None;
    }
    match kind {
        "raw" | "agc" | "amb" if index < 32 => {
            Some(format!("{}{index}", kind.to_ascii_uppercase()))
        }
        "cap" | "temp" if index < 4 => Some(format!("{}{index}", kind.to_ascii_uppercase())),
        "fifo_id" if index == 0 => Some("FIFO ID".into()),
        "algo" if index < 128 => Some(algorithm_label(function_id, index).map_or_else(
            || format!("ALGO{index}"),
            |name| format!("ALGO{index} · {name}"),
        )),
        _ => None,
    }
}

/// Labels checked against app_output_data_format_20241105.xlsx, result_format,
/// ALGO_RESULT0..15, and ComBridge gh3220.metrics.ts. Slot
/// identity is local to the function. No conversion, scale or unit is implied.
fn algorithm_label(function: u8, index: u8) -> Option<&'static str> {
    let labels: &[&str] = match function {
        1 => &[
            "HBA HR",
            "Confidence",
            "HBA SNR",
            "",
            "Motion state",
            "Motion scene",
        ],
        2 => &[
            "RRI0",
            "RRI1",
            "RRI2",
            "RRI3",
            "HRV confidence",
            "RRI count",
        ],
        4 => &[
            "Pressure",
            "Center force",
            "Stable force",
            "Upper limit",
            "Lower limit",
            "Stop info",
            "Feedback",
            "Position hint",
        ],
        6 => &[
            "SpO2",
            "SpO2 R",
            "SpO2 confidence",
            "Valid level",
            "HR",
            "Invalid flags",
        ],
        7 => &["ECG result", "HR", "ECG result 2"],
        9 | 15 => &[
            "Wear state",
            "Liveness",
            "Wear quality",
            "Off CAP1",
            "Worn CAP1",
            "Off CAP2",
            "Worn CAP2",
        ],
        10 => &["Skin temp", "Ambient temp"],
        11 => &["Resp rate", "Resp confidence"],
        12 => &["AF state", "AF confidence", "AF count"],
        _ => return None,
    };
    labels
        .get(usize::from(index))
        .copied()
        .filter(|label| !label.is_empty())
}

#[test]
fn labels_require_exact_function_and_index_and_never_imply_units() {
    for (id, key, label) in [
        (1, "f1.raw[0]", "RAW0"),
        (6, "f6.agc[1]", "AGC1"),
        (1, "f1.gs[z]", "ACC_Z"),
        (1, "f1.gyro[x]", "GYRO_X"),
        (1, "f1.amb[0]", "AMB0"),
        (1, "f1.cap[3]", "CAP3"),
        (1, "f1.temp[2]", "TEMP2"),
        (1, "f1.algo[0]", "ALGO0 · HBA HR"),
        (6, "f6.algo[0]", "ALGO0 · SpO2"),
        (2, "f2.algo[0]", "ALGO0 · RRI0"),
        (1, "f1.algo[3]", "ALGO3"),
        (250, "f250.algo[98]", "ALGO98"),
    ] {
        assert_eq!(field_label(id, key).as_deref(), Some(label));
    }
    for bad in [
        "f6.raw[0]",
        "raw[1]",
        "f1.boost.raw[0]",
        "f1.raw[00]",
        "f1.raw[32]",
        "f1.gs[r]",
        "f1.temp[4]",
    ] {
        assert_eq!(field_label(1, bad), None);
    }
}
