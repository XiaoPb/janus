//! Protocol-level function masks, not a connected-device capability report.
//! No transport, state changes, permission checks or automatic sends here.
//! Never derive these from Notify IDs, plotting columns or CSV positions.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionChoice {
    /// Protocol-local bit position. IDs are not portable between protocols.
    pub id: u8,
    pub name: &'static str,
    pub label: &'static str,
    pub label_en: &'static str,
}

const fn bit(
    id: u8,
    name: &'static str,
    label: &'static str,
    label_en: &'static str,
) -> FunctionChoice {
    FunctionChoice {
        id,
        name,
        label,
        label_en,
    }
}

// ComBridge src/constants/gh3220Functions.ts (SDK gh_drv.h masks).
// RS0..RS2 (16..18) intentionally cannot be selected. TEST1/TEST2 are
// defined test modes, not permission to perform a factory operation.
const UPROTOCOL: &[FunctionChoice] = &[
    bit(0, "ADT", "佩戴检测", "Wear detection"),
    bit(1, "HR", "心率", "Heart rate"),
    bit(2, "HRV", "心率变异性", "Heart rate variability"),
    bit(3, "HSM", "心脏健康监测", "Heart health monitoring"),
    bit(4, "FPBP", "指尖 PPG 血压", "Finger PPG blood pressure"),
    bit(5, "PWA", "脉搏波分析", "Pulse wave analysis"),
    bit(6, "SPO2", "血氧", "SpO2"),
    bit(7, "ECG", "心电", "Electrocardiogram"),
    bit(8, "PWTT", "脉搏波传导时间", "Pulse wave transit time"),
    bit(
        9,
        "SADT-G",
        "软件佩戴检测（绿光）",
        "Soft wear detection (green)",
    ),
    bit(10, "BT", "血压趋势", "Blood pressure trend"),
    bit(11, "RESP", "呼吸", "Respiration"),
    bit(12, "AF", "房颤检测", "Atrial fibrillation"),
    bit(13, "TEST1", "测试模式 1", "Test mode 1"),
    bit(14, "TEST2", "测试模式 2", "Test mode 2"),
    bit(
        15,
        "SADT-IR",
        "软件佩戴检测（红外）",
        "Soft wear detection (IR)",
    ),
    bit(19, "LEAD_DET", "心电导联检测", "ECG lead detection"),
];

// GH3X_SwFunctionCmd assigns unTargetFuncMode to gh_function_en_union_t.bits
// (gh_protocol_cmd.c; gh_public_api.h:114-123). This wire layout agrees with
// ComBridge gh3036Sampling.ts -> gh3036.profile.ts, NOT every GH_FUNC_OFFSET_*
// configuration. Bits 9..31 are reserved in this union.
const GH_RPC: &[FunctionChoice] = &[
    bit(0, "ADT", "佩戴检测", "Wear detection"),
    bit(1, "HR", "心率", "Heart rate"),
    bit(2, "SPO2", "血氧", "SpO2"),
    bit(3, "HRV", "心率变异性", "Heart rate variability"),
    bit(4, "GNADT", "在体检测", "GNADT"),
    bit(5, "IRNADT", "红外在体检测", "IRNADT"),
    bit(6, "TEST1", "测试模式 1", "Test mode 1"),
    bit(7, "TEST2", "测试模式 2", "Test mode 2"),
    bit(8, "SLOT", "槽位", "Slot"),
];

/// Candidates for this protocol. Firmware support must be checked separately.
pub fn choices(protocol: &str) -> &'static [FunctionChoice] {
    match protocol {
        "gh-uprotocol" => UPROTOCOL,
        "gh-rpc" => GH_RPC,
        _ => &[],
    }
}

/// Encode the requested bits exactly, not the eventual device state. In the
/// reference GH3036 SDK, starting ADT overrides other selected functions.
/// An empty selection encodes to zero; this is not authorization to send.
pub fn encode(protocol: &str, ids: &[u8]) -> Result<u32, String> {
    let catalog = choices(protocol);
    if catalog.is_empty() {
        return Err("Unsupported function-mask protocol".into());
    }
    ids.iter().try_fold(0, |mask, &id| {
        if catalog.iter().any(|c| c.id == id) {
            Ok(mask | (1u32 << id))
        } else {
            Err(format!("Unknown or reserved function bit: {id}"))
        }
    })
}

/// Return present candidates in stable bit order, plus the unrecognized
/// remainder. Never silently discard reserved bits from a device readback.
pub fn selected(protocol: &str, mask: u32) -> (Vec<&'static FunctionChoice>, u32) {
    let mut remainder = mask;
    let mut found = Vec::new();
    for choice in choices(protocol) {
        let bit = 1u32 << choice.id;
        if mask & bit != 0 {
            found.push(choice);
            remainder &= !bit;
        }
    }
    (found, remainder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_masks_are_protocol_specific() {
        for (protocol, expected) in [("gh-uprotocol", 0x42), ("gh-rpc", 0x06)] {
            let ids: Vec<_> = choices(protocol)
                .iter()
                .filter(|c| matches!(c.name, "HR" | "SPO2"))
                .map(|c| c.id)
                .collect();
            assert_eq!(encode(protocol, &ids), Ok(expected));
            assert_eq!(encode(protocol, &[1, 1]), Ok(2));
            assert_eq!(encode(protocol, &[]), Ok(0));
        }
        assert_eq!(encode("gh-uprotocol", &[19, 15]), Ok(0x88000));
        assert_eq!(encode("gh-rpc", &[0, 1, 8]), Ok(0x103));
    }

    #[test]
    fn every_wire_bit_is_selectable_or_preserved_as_unknown() {
        for (protocol, allowed) in [("gh-uprotocol", 0x8ffff), ("gh-rpc", 0x1ff)] {
            for id in 0..32 {
                let mask = 1u32 << id;
                let (items, unknown) = selected(protocol, mask);
                if mask & allowed == 0 {
                    assert!(items.is_empty());
                    assert_eq!(unknown, mask);
                    assert!(encode(protocol, &[1, id]).is_err());
                } else {
                    assert_eq!(items.len(), 1);
                    assert_eq!((items[0].id, unknown), (id, 0));
                    assert_eq!(encode(protocol, &[id]), Ok(mask));
                }
            }
            let (items, unknown) = selected(protocol, u32::MAX);
            assert_eq!(unknown, !allowed);
            assert!(items.windows(2).all(|w| w[0].id < w[1].id));
            for id in [32, 255] {
                assert!(encode(protocol, &[id]).is_err());
            }
        }
        assert_eq!(selected("other", 0xdeadbeef), (vec![], 0xdeadbeef));
        assert!(encode("other", &[]).is_err());
    }
}
