//! Bounded local declaration compiler. No includes, environment expansion,
//! dynamic code, transport calls or file system operations.
//! serde_yaml 0.9 is unmaintained: keep this parser behind the lexical gate
//! and replace with a maintained parser once verified against both fixtures.
use crate::{
    capabilities::{CommandSpec, catalog},
    csv_projection::{self as csv, ColumnPlan},
};
use serde::Deserialize;
use serde_yaml::Value;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
mod tests;
mod v2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Chip {
    Gh3220,
    Gh3036,
}
impl Chip {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gh3220 => "gh3220",
            Self::Gh3036 => "gh3036",
        }
    }
    pub fn protocol(self) -> &'static str {
        match self {
            Self::Gh3220 => "gh-uprotocol",
            Self::Gh3036 => "gh-rpc",
        }
    }
    fn template(self) -> &'static str {
        match self {
            Self::Gh3220 => include_str!("../gh3220/gh3220.yaml"),
            Self::Gh3036 => include_str!("../gh_rpc/gh3036.yaml"),
        }
    }
    fn function(self, id: u8) -> Option<&'static str> {
        match self {
            Self::Gh3220 => crate::gh3220::function_name(id),
            Self::Gh3036 => [
                "ADT", "HR", "SPO2", "HRV", "GNADT", "IRNADT", "TEST1", "TEST2", "PPG_CFG0",
                "PPG_CFG1", "PPG_CFG2", "PPG_CFG3", "PPG_CFG4", "PPG_CFG5", "PPG_CFG6", "PPG_CFG7",
                "CAP_CFG",
            ]
            .get(id as usize)
            .copied(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub chip: Chip,
    pub protocol: &'static str,
    pub revision: u64,
    pub functions: Vec<FunctionSpec>,
    pub commands: Vec<CommandSpec>,
    pub warnings: Vec<String>,
    /// Preserved declaration, including optional/bits/null and factory metadata.
    pub declaration: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionSpec {
    pub id: u8,
    pub name: String,
    pub label: String,
    pub csv: ColumnPlan,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rows {
    info: String,
    info_row: usize,
    header_row: usize,
    data_start_row: usize,
    encoding: String,
    delimiter: String,
}
impl Rows {
    fn plan(self, chip: Chip) -> Result<ColumnPlan, String> {
        if self.delimiter != "," || self.encoding != "utf-8" {
            return Err("csv: UTF-8 and comma required".into());
        }
        Ok(ColumnPlan {
            chip,
            info: self.info,
            info_row: self.info_row,
            header_row: self.header_row,
            data_start_row: self.data_start_row,
            columns: vec![],
            sources: vec![],
        })
    }
}

pub fn builtin(protocol: &str) -> Result<Profile, String> {
    let chip = match protocol {
        "gh-uprotocol" => Chip::Gh3220,
        "gh-rpc" => Chip::Gh3036,
        _ => return Err("unsupported protocol".into()),
    };
    parse(chip.template())
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_yaml::from_value(v).map_err(|e| e.to_string())
}
fn check_tree(node: &Value, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("YAML nesting >16".into());
    }
    match node {
        Value::Tagged(_) => return Err("tags forbidden".into()),
        Value::Sequence(items) => {
            for item in items {
                check_tree(item, depth + 1)?
            }
        }
        Value::Mapping(items) => {
            for (k, v) in items {
                check_tree(k, depth + 1)?;
                check_tree(v, depth + 1)?
            }
        }
        Value::String(s)
            if s.len() > 512
                || s.chars().any(char::is_control)
                || s.contains(['\\', '$'])
                || s.contains("://")
                || s.contains("..") =>
        {
            return Err("unsafe scalar".into());
        }
        _ => {}
    }
    Ok(())
}
pub fn parse(yaml: &str) -> Result<Profile, String> {
    if yaml.len() > 256 * 1024 {
        return Err("YAML exceeds 256 KiB".into());
    }
    for (line, s) in yaml.lines().enumerate() {
        if s.contains(['&', '*', '!', '%', '\0'])
            || s.trim_start().starts_with("---")
            || s.trim_start().starts_with("...")
        {
            return Err(format!(
                "line {}: YAML directives, multiple documents, tags and aliases are forbidden",
                line + 1
            ));
        }
    }
    let doc: Value = serde_yaml::from_str(yaml).map_err(|e| e.to_string())?;
    check_tree(&doc, 0)?;
    let chip: Chip = decode(doc["chip"].clone())?;
    let template: Value = serde_yaml::from_str(chip.template()).map_err(|e| e.to_string())?;
    let mut warnings = match chip {
        Chip::Gh3220 => vec!["AGC bit 23 overlaps DRV1 and DC; original word retained".into()],
        Chip::Gh3036 => vec![
            "Timestamp units unverified; AGC/LED projected using first-channel full scale".into(),
        ],
    };
    let version = doc["version"]
        .as_str()
        .ok_or("version: expected quoted version")?;
    let (functions, commands) = match version {
        "1.0" => {
            let mut normalized = doc.clone();
            let csv = normalized
                .as_mapping_mut()
                .ok_or("expected mapping")?
                .remove("csv")
                .ok_or("csv required")?;
            let mut expected = template.clone();
            expected.as_mapping_mut().ok_or("template")?.remove("csv");
            if chip == Chip::Gh3220 {
                let info = normalized["chip_info"]
                    .as_mapping_mut()
                    .ok_or("chip_info")?;
                if info.contains_key("led_cur rent_sum") {
                    if info.contains_key("led_current_sum") {
                        return Err("chip_info: duplicate led_current_sum".into());
                    }
                    warnings.push("led_cur rent_sum: manually migrate to led_current_sum".into());
                } else if let Some(value) = info.remove("led_current_sum") {
                    info.insert(Value::String("led_cur rent_sum".into()), value);
                }
            }
            let plan = legacy(chip, &doc, decode(csv)?)?;
            if normalized != expected {
                return Err(
                    "v1: column, factory or chip_info differs from verified template".into(),
                );
            }
            let functions = (0..=u8::MAX)
                .filter_map(|id| {
                    chip.function(id).map(|name| FunctionSpec {
                        id,
                        name: name.into(),
                        label: name.into(),
                        csv: plan.clone(),
                    })
                })
                .collect();
            (functions, catalog(chip))
        }
        "2.0" => {
            let plan = legacy(chip, &template, decode(template["csv"].clone())?)?;
            v2::compile(chip, doc, plan)?
        }
        _ => return Err("unsupported declaration version".into()),
    };
    // Deterministic change token, not an authentication tag.
    let revision = yaml.bytes().fold(14695981039346656037u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(1099511628211)
    });
    Ok(Profile {
        chip,
        protocol: chip.protocol(),
        functions,
        commands,
        revision,
        warnings,
        declaration: yaml.into(),
    })
}

fn legacy(chip: Chip, doc: &Value, rows: Rows) -> Result<ColumnPlan, String> {
    let mut plan = rows.plan(chip)?;
    for pattern in decode::<Vec<String>>(doc["columns"].clone())? {
        for (name, _) in csv::expand(&pattern)? {
            if plan.columns.len() >= 512 {
                return Err("columns: too many".into());
            }
            plan.sources
                .push(csv::source(chip, &name).ok_or("columns: unknown source")?);
            plan.columns.push(name);
        }
    }
    csv::validate(&plan)?;
    for (section, key) in [
        ("hr_ref_column", "REF_RESULT0"),
        ("spo_ref_column", "REF_RESULT5"),
    ] {
        let index = plan
            .columns
            .iter()
            .position(|x| x == key)
            .ok_or("missing reference column")?
            + 1;
        if doc[section][key].as_u64() != Some(index as u64) {
            return Err(format!("{section}.{key}: wrong index"));
        }
    }
    Ok(plan)
}
