//! Pure, bounded YAML threshold editing; no files or device operations.
use super::{Item, Threshold, profile::Chip};

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    SetGlobal {
        item: Item,
        threshold: Threshold,
    },
    ReplaceChannelRule {
        item: Item,
        index: usize,
        threshold: Threshold,
    },
    AddChannelRule {
        item: Item,
        channels: Vec<usize>,
        threshold: Threshold,
    },
    RemoveChannelRule {
        item: Item,
        index: usize,
    },
}

/// Maximum number of logical edit operations per batch: one global rule and
/// one independent override per supported channel per measurement.
const MAX_EDITS: usize = super::ITEMS.len() * (super::MAX_CHANNELS + 1);

/// Returns a validated NEW YAML document. Never edits the caller's bytes or
/// touches files. Accepted YAML fields outside the explicit edits remain
/// unchanged as values, but serialization normalizes formatting and may
/// discard comments/anchors. Callers must treat the result as a new draft
/// with a new source hash, not as an automatically approved factory profile.
///
/// Rule indices are zero-based in the current draft, evaluated in the given
/// operation order. Existing valid first-match overlaps remain untouched;
/// editing/removing an overlapping rule is rejected rather than silently
/// changing precedence. To replace an ambiguous set, resolve it explicitly in
/// the source editor and revalidate the profile.
pub fn apply_threshold_edits(
    source: &[u8],
    expected: Chip,
    edits: &[Edit],
) -> Result<Vec<u8>, String> {
    use super::profile::Profile;
    if edits.len() > MAX_EDITS {
        return Err("too many threshold edits".into());
    }
    let profile = Profile::parse(source, expected)?;
    if edits.is_empty() {
        return Ok(source.to_vec());
    }
    let mut yaml: Value = serde_yaml::from_slice(source).map_err(|e| e.to_string())?;
    for edit in edits {
        let item = match edit {
            Edit::SetGlobal { item, .. }
            | Edit::ReplaceChannelRule { item, .. }
            | Edit::AddChannelRule { item, .. }
            | Edit::RemoveChannelRule { item, .. } => *item,
        };
        let count = profile
            .steps
            .iter()
            .find(|s| s.item == item)
            .ok_or("threshold edits require an enabled measurement")?
            .thresholds
            .len();
        let test = yaml
            .get_mut("tests")
            .and_then(|v| v.get_mut(item_key(item)))
            .and_then(Value::as_mapping_mut)
            .ok_or("missing editable measurement")?;
        match edit {
            Edit::SetGlobal { threshold, .. } => {
                let value = test
                    .entry(Value::from("global_threshold"))
                    .or_insert(Value::Null);
                if value.is_null() {
                    *value = Value::Mapping(Mapping::new());
                }
                set_rule(value, *threshold)?;
            }
            Edit::AddChannelRule {
                channels,
                threshold,
                ..
            } => {
                let rules = test
                    .entry(Value::from("channel_rules"))
                    .or_insert_with(|| Value::Sequence(Vec::new()))
                    .as_sequence_mut()
                    .ok_or("invalid channel rule sequence")?;
                let selected = checked_channels(channels.iter().copied(), count)?;
                ensure_disjoint(rules, None, &selected, count)?;
                let mut rule = Mapping::new();
                rule.insert(
                    Value::from("channels"),
                    serde_yaml::to_value(channels).map_err(|e| e.to_string())?,
                );
                let mut rule = Value::Mapping(rule);
                set_rule(&mut rule, *threshold)?;
                rules.push(rule);
            }
            Edit::ReplaceChannelRule { index, .. } | Edit::RemoveChannelRule { index, .. } => {
                let rules = test
                    .get_mut("channel_rules")
                    .and_then(Value::as_sequence_mut)
                    .ok_or("missing channel rules")?;
                let selected = rule_channels(
                    rules.get(*index).ok_or("unknown channel rule index")?,
                    count,
                    true,
                )?;
                ensure_disjoint(rules, Some(*index), &selected, count)?;
                match edit {
                    Edit::ReplaceChannelRule { threshold, .. } => {
                        set_rule(&mut rules[*index], *threshold)?
                    }
                    Edit::RemoveChannelRule { .. } => {
                        rules.remove(*index);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
    let result = serde_yaml::to_string(&yaml)
        .map_err(|e| e.to_string())?
        .into_bytes();
    // Revalidate the entire draft with the same authoritative parser. This
    // rejects missing coverage, invalid bounds/compute or oversize output,
    // regardless of how many intermediate edits were applied.
    Profile::parse(&result, expected)?;
    Ok(result)
}

use serde_yaml::{Mapping, Value};
use std::collections::BTreeSet;

fn item_key(item: Item) -> &'static str {
    match item {
        Item::ChipInit => "chip_init",
        Item::ChipUid => "chip_uid",
        Item::BaseNoise => "base_noise",
        Item::PpgNoise => "ppg_noise",
        Item::Lpctr => "lpctr",
        Item::Lplctr => "lplctr",
    }
}

fn set_rule(value: &mut Value, threshold: Threshold) -> Result<(), String> {
    if !threshold.valid() {
        return Err("invalid threshold bounds".into());
    }
    let rule = value.as_mapping_mut().ok_or("invalid threshold rule")?;
    let (operator, operand) = match threshold {
        Threshold::Lt(v) => ("lt", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Le(v) => ("le", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Gt(v) => ("gt", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Ge(v) => ("ge", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Eq(v) => ("eq", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Ne(v) => ("ne", Some(("value", serde_yaml::to_value(v)))),
        Threshold::Range(range) => ("range", Some(("range", serde_yaml::to_value(range)))),
        Threshold::Present => ("present", None),
    };
    rule.insert(Value::from("operator"), Value::from(operator));
    rule.remove("value");
    rule.remove("range");
    if let Some((key, value)) = operand {
        rule.insert(Value::from(key), value.map_err(|e| e.to_string())?);
    }
    Ok(())
}

fn checked_channels(
    channels: impl IntoIterator<Item = usize>,
    count: usize,
) -> Result<BTreeSet<usize>, String> {
    let mut selected = BTreeSet::new();
    for channel in channels {
        if channel >= count || !selected.insert(channel) {
            return Err("invalid or duplicate channel index".into());
        }
    }
    if selected.is_empty() {
        return Err("empty channel selector".into());
    }
    Ok(selected)
}

fn rule_channels(rule: &Value, count: usize, strict: bool) -> Result<BTreeSet<usize>, String> {
    let channels = rule
        .get("channels")
        .and_then(Value::as_sequence)
        .ok_or("missing channel selector")?;
    let values = channels
        .iter()
        .map(|v| {
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid channel index")
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Legacy semantics use first-match and permit duplicates. Preserve
    // unrelated rules; editing a duplicated selector is ambiguous.
    if strict {
        checked_channels(values, count)
    } else if values.is_empty() || values.iter().any(|&channel| channel >= count) {
        Err("invalid channel selector".into())
    } else {
        Ok(values.into_iter().collect())
    }
}

fn ensure_disjoint(
    rules: &[Value],
    except: Option<usize>,
    selected: &BTreeSet<usize>,
    count: usize,
) -> Result<(), String> {
    for (index, rule) in rules.iter().enumerate() {
        if Some(index) == except {
            continue;
        }
        if !selected.is_disjoint(&rule_channels(rule, count, false)?) {
            return Err("channel rule overlaps another rule; resolve precedence explicitly".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::{MAX_INPUT_BYTES, profile::Profile};
    use serde_yaml::Value;

    const YAML: &str = r#"
project: "bench:2026"
version: "1.1"
chip: gh3220
compute_mode: mcu
description: "Project calibration is external"
global: {default_operator: lt, fail_action: continue}
tests:
  chip_init: {enabled: true, mode: 1}
  chip_uid: {enabled: true, mode: 2}
  base_noise:
    enabled: true
    mode: 4
    channels: 4
    unit: uV
    description: "Measurement description"
    compute: {sample_rate_hz: 100, min_number: 100, gain_k: 2.5}
    global_threshold: {operator: range, range: [0, 10], description: "Global description"}
    channel_rules:
      - {channels: [0], value: 5, description: "Inherited rule"}
      - {channels: [1], operator: present, description: "Explicit rule"}
  ppg_noise:
    enabled: false
    mode: 8
    compute: {skip_number: 100}
    description: "Disabled item"
    global_threshold: {operator: le, value: 3}
"#;

    fn config(chip: Chip) -> Vec<u8> {
        match chip {
            Chip::Gh3220 => YAML.as_bytes().to_vec(),
            Chip::Gh3036 => YAML
                .replace("gh3220", "gh3036")
                .replace("compute_mode: mcu", "compute_mode: probe")
                .into_bytes(),
        }
    }
    fn yaml(bytes: &[u8]) -> Value {
        serde_yaml::from_slice(bytes).unwrap()
    }
    fn base_thresholds(bytes: &[u8], chip: Chip) -> Vec<Threshold> {
        Profile::parse(bytes, chip)
            .unwrap()
            .steps
            .into_iter()
            .find(|s| s.item == Item::BaseNoise)
            .unwrap()
            .thresholds
    }

    #[test]
    fn round_trip_preserves_untouched_yaml_and_changes_only_explicit_rules() {
        for chip in [Chip::Gh3036, Chip::Gh3220] {
            let source = config(chip);
            let original = source.clone();
            let result = apply_threshold_edits(
                &source,
                chip,
                &[
                    Edit::SetGlobal {
                        item: Item::BaseNoise,
                        threshold: Threshold::Ge(1.25),
                    },
                    Edit::ReplaceChannelRule {
                        item: Item::BaseNoise,
                        index: 1,
                        threshold: Threshold::Range([-2., 4.]),
                    },
                    Edit::AddChannelRule {
                        item: Item::BaseNoise,
                        channels: vec![3],
                        threshold: Threshold::Ne(100.),
                    },
                ],
            )
            .unwrap();
            assert_eq!(source, original);
            let mut expected = yaml(&original);
            let mut target = expected["tests"]["base_noise"].clone();
            target["global_threshold"] = serde_yaml::from_str(
                "{operator: ge, value: 1.25, description: 'Global description'}",
            )
            .unwrap();
            target["channel_rules"][1] = serde_yaml::from_str("{channels: [1], operator: range, range: [-2.0, 4.0], description: 'Explicit rule'}").unwrap();
            target["channel_rules"]
                .as_sequence_mut()
                .unwrap()
                .push(serde_yaml::from_str("{channels: [3], operator: ne, value: 100.0}").unwrap());
            expected["tests"]["base_noise"] = target;
            assert_eq!(yaml(&result), expected);
            assert_eq!(
                base_thresholds(&result, chip),
                [
                    Threshold::Lt(5.),
                    Threshold::Range([-2., 4.]),
                    Threshold::Ge(1.25),
                    Threshold::Ne(100.)
                ]
            );
        }
    }

    #[test]
    fn all_operators_are_explicit_and_drop_inapplicable_operands() {
        let chip = Chip::Gh3036;
        let source = config(chip);
        for threshold in [
            Threshold::Lt(2.),
            Threshold::Le(3.),
            Threshold::Gt(-1.5),
            Threshold::Ge(10.),
            Threshold::Eq(0.),
            Threshold::Ne(11.),
            Threshold::Range([-2., 3.]),
            Threshold::Present,
        ] {
            let result = apply_threshold_edits(
                &source,
                chip,
                &[Edit::SetGlobal {
                    item: Item::BaseNoise,
                    threshold,
                }],
            )
            .unwrap();
            let output = yaml(&result);
            let rule = &output["tests"]["base_noise"]["global_threshold"];
            let expected_operands = match threshold {
                Threshold::Range(_) => (false, true),
                Threshold::Present => (false, false),
                _ => (true, false),
            };
            assert_eq!(
                (rule.get("value").is_some(), rule.get("range").is_some()),
                expected_operands
            );
            assert_eq!(base_thresholds(&result, chip)[2], threshold);
            assert_eq!(output["tests"]["base_noise"]["unit"], "uV");
        }
        // A valid no-op preserves original comments, whitespace and hash.
        assert_eq!(apply_threshold_edits(&source, chip, &[]).unwrap(), source);
        // An absent global rule for a fixed item is editable; the parser default
        // remains unchanged for every other item.
        let result = apply_threshold_edits(
            &source,
            chip,
            &[Edit::SetGlobal {
                item: Item::ChipInit,
                threshold: Threshold::Eq(0.),
            }],
        )
        .unwrap();
        assert_eq!(
            Profile::parse(&result, chip).unwrap().steps[0].thresholds,
            [Threshold::Eq(0.)]
        );
    }

    #[test]
    fn overlapping_legacy_rules_remain_in_source_order_but_edits_are_unambiguous() {
        let chip = Chip::Gh3220;
        let source = String::from_utf8(config(chip))
            .unwrap()
            .replace("channels: [1]", "channels: [0, 1]")
            .replace("channels: [0], value", "channels: [0, 0], value")
            .into_bytes();
        let before = yaml(&source)["tests"]["base_noise"]["channel_rules"].clone();
        let result = apply_threshold_edits(
            &source,
            chip,
            &[
                Edit::SetGlobal {
                    item: Item::BaseNoise,
                    threshold: Threshold::Present,
                },
                Edit::AddChannelRule {
                    item: Item::BaseNoise,
                    channels: vec![2],
                    threshold: Threshold::Ne(29.),
                },
            ],
        )
        .unwrap();
        let after = yaml(&result)["tests"]["base_noise"]["channel_rules"].clone();
        assert_eq!(
            &after.as_sequence().unwrap()[..2],
            before.as_sequence().unwrap()
        );
        assert_eq!(
            base_thresholds(&result, chip),
            [
                Threshold::Lt(5.),
                Threshold::Present,
                Threshold::Ne(29.),
                Threshold::Present
            ]
        );
        for index in [0, 1] {
            assert!(
                apply_threshold_edits(
                    &source,
                    chip,
                    &[Edit::ReplaceChannelRule {
                        item: Item::BaseNoise,
                        index,
                        threshold: Threshold::Le(1.),
                    }]
                )
                .is_err()
            );
            assert!(
                apply_threshold_edits(
                    &source,
                    chip,
                    &[Edit::RemoveChannelRule {
                        item: Item::BaseNoise,
                        index,
                    }]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn invalid_batch_never_produces_partially_edited_yaml() {
        let chip = Chip::Gh3220;
        let source = config(chip);
        let item = Item::BaseNoise;
        for bad in [
            Edit::SetGlobal {
                item,
                threshold: Threshold::Lt(f64::NAN),
            },
            Edit::SetGlobal {
                item,
                threshold: Threshold::Le(f64::INFINITY),
            },
            Edit::SetGlobal {
                item,
                threshold: Threshold::Range([5., 1.]),
            },
            Edit::SetGlobal {
                item: Item::PpgNoise,
                threshold: Threshold::Present,
            },
            Edit::SetGlobal {
                item: Item::Lplctr,
                threshold: Threshold::Present,
            },
            Edit::ReplaceChannelRule {
                item,
                index: 2,
                threshold: Threshold::Present,
            },
            Edit::AddChannelRule {
                item,
                channels: vec![4],
                threshold: Threshold::Present,
            },
            Edit::AddChannelRule {
                item,
                channels: vec![2, 2],
                threshold: Threshold::Present,
            },
            Edit::AddChannelRule {
                item,
                channels: vec![1, 2],
                threshold: Threshold::Present,
            },
            Edit::AddChannelRule {
                item,
                channels: vec![],
                threshold: Threshold::Present,
            },
            Edit::RemoveChannelRule {
                item,
                index: usize::MAX,
            },
        ] {
            let original = source.clone();
            assert!(
                apply_threshold_edits(
                    &source,
                    chip,
                    &[
                        Edit::SetGlobal {
                            item,
                            threshold: Threshold::Present,
                        },
                        bad
                    ]
                )
                .is_err()
            );
            assert_eq!(source, original);
        }
        assert!(apply_threshold_edits(&source, Chip::Gh3036, &[]).is_err());
        assert!(apply_threshold_edits(&vec![0; MAX_INPUT_BYTES + 1], chip, &[]).is_err());
        let too_many = vec![
            Edit::SetGlobal {
                item,
                threshold: Threshold::Present
            };
            MAX_EDITS + 1
        ];
        assert!(apply_threshold_edits(&source, chip, &too_many).is_err());
        for invalid in [
            YAML.replace("project: \"bench:2026\"", "project: a\nproject: b"),
            YAML.replace(
                "compute: {sample_rate_hz: 100",
                "compute: {sample_rate_hz: 0",
            ),
            YAML.replace(
                "description: \"Project calibration is external\"",
                "unknown: preserved?",
            ),
        ] {
            assert!(apply_threshold_edits(invalid.as_bytes(), chip, &[]).is_err());
        }
    }

    #[test]
    fn removing_rules_preserves_coverage_and_validates_final_draft() {
        let chip = Chip::Gh3220;
        let item = Item::BaseNoise;
        let source = config(chip);
        let result =
            apply_threshold_edits(&source, chip, &[Edit::RemoveChannelRule { item, index: 0 }])
                .unwrap();
        assert_eq!(
            base_thresholds(&result, chip),
            [
                Threshold::Range([0., 10.]),
                Threshold::Present,
                Threshold::Range([0., 10.]),
                Threshold::Range([0., 10.])
            ]
        );
        let mut no_global = yaml(&source);
        no_global["tests"]["base_noise"]
            .as_mapping_mut()
            .unwrap()
            .remove("global_threshold");
        no_global["tests"]["base_noise"]["channel_rules"][1]["channels"] =
            serde_yaml::to_value([1, 2, 3]).unwrap();
        let no_global = serde_yaml::to_string(&no_global).unwrap().into_bytes();
        assert!(Profile::parse(&no_global, chip).is_ok());
        assert!(
            apply_threshold_edits(
                &no_global,
                chip,
                &[Edit::RemoveChannelRule { item, index: 0 }]
            )
            .is_err()
        );
        // Coverage may be absent mid-batch, but its final validation is atomic.
        let result = apply_threshold_edits(
            &no_global,
            chip,
            &[
                Edit::RemoveChannelRule { item, index: 0 },
                Edit::SetGlobal {
                    item,
                    threshold: Threshold::Eq(123.),
                },
            ],
        )
        .unwrap();
        assert_eq!(
            base_thresholds(&result, chip),
            [
                Threshold::Eq(123.),
                Threshold::Present,
                Threshold::Present,
                Threshold::Present
            ]
        );
    }

    #[test]
    fn output_limit_and_gh3220_app_disabled_uid_are_enforced() {
        let item = Item::BaseNoise;
        let chip = Chip::Gh3220;
        let text = YAML
            .replace("compute_mode: mcu", "compute_mode: app")
            .replace("chip_uid: {enabled: true", "chip_uid: {enabled: false");
        let source = text.as_bytes();
        let edited = apply_threshold_edits(
            source,
            chip,
            &[Edit::SetGlobal {
                item,
                threshold: Threshold::Ge(12.),
            }],
        )
        .unwrap();
        assert_eq!(
            yaml(&edited)["tests"]["chip_uid"],
            yaml(source)["tests"]["chip_uid"]
        );
        assert!(
            apply_threshold_edits(
                source,
                chip,
                &[Edit::SetGlobal {
                    item: Item::ChipUid,
                    threshold: Threshold::Present,
                }]
            )
            .is_err()
        );

        // A legal, almost-full input can become too large after reformatting
        // or adding a rule. The caller receives no output in that case.
        let description = "Project calibration is external";
        let length = MAX_INPUT_BYTES - YAML.len() + description.len() - 1;
        let almost_full = YAML.replace(description, &"x".repeat(length));
        assert_eq!(almost_full.len(), MAX_INPUT_BYTES - 1);
        assert!(Profile::parse(almost_full.as_bytes(), chip).is_ok());
        assert!(
            apply_threshold_edits(
                almost_full.as_bytes(),
                chip,
                &[Edit::AddChannelRule {
                    item,
                    channels: vec![3],
                    threshold: Threshold::Le(3.),
                }]
            )
            .is_err()
        );
    }
}
