//! Strict read-only register import. Compact streams are not a source of writes.
use super::{
    Item, MAX_INPUT_BYTES,
    profile::{Chip, Pathway, Profile},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

type Pair = (u16, u16);
#[derive(Debug, Serialize)]
pub struct Table {
    pub item: Item,
    pub file: PathBuf,
    pub sha256: String,
    pub count: usize,
    pub batch_sizes: Vec<usize>,
    #[serde(skip)]
    pairs: Vec<Pair>,
}
impl Table {
    pub fn batches(&self) -> impl Iterator<Item = &[Pair]> {
        self.pairs.chunks(50)
    }
}
fn word(s: &str) -> Result<u16, String> {
    let s = s.trim();
    let digits = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid word {s}"));
    }
    u16::from_str_radix(digits, 16).map_err(|_| format!("word overflow {s}"))
}
fn pair(text: &str) -> Result<Pair, String> {
    let (a, v) = text.split_once(',').ok_or("missing register value")?;
    Ok((word(a)?, word(v)?))
}
fn array(text: &str) -> Result<Vec<Pair>, String> {
    let (decl, body) = text.split_once('=').ok_or("missing table declaration")?;
    let (name, count) = decl
        .trim()
        .strip_suffix(']')
        .and_then(|v| v.split_once('['))
        .ok_or("missing declared length")?;
    if name.is_empty() || name.contains(['{', '}']) {
        return Err("invalid declaration".into());
    }
    let count = count
        .trim()
        .parse::<usize>()
        .map_err(|_| "invalid table length")?;
    let mut body = body
        .trim()
        .trim_end_matches(';')
        .trim()
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
        .ok_or("invalid table braces")?
        .trim();
    let mut pairs = Vec::new();
    while !body.is_empty() {
        let (entry, rest) = body
            .strip_prefix('{')
            .and_then(|v| v.split_once('}'))
            .ok_or("malformed register entry")?;
        pairs.push(pair(entry)?);
        body = rest.trim_start();
        if !body.is_empty() {
            body = body
                .strip_prefix(',')
                .ok_or("missing entry separator")?
                .trim_start()
        }
    }
    if pairs.is_empty() || pairs.len() != count {
        return Err(format!("declared {count}, found {} pairs", pairs.len()));
    }
    Ok(pairs)
}
pub fn parse(chip: Chip, data: &[u8]) -> Result<Vec<Pair>, String> {
    if data.len() > MAX_INPUT_BYTES {
        return Err("register file exceeds 128 KiB".into());
    }
    let text = std::str::from_utf8(data)
        .map_err(|_| "expected UTF-8")?
        .trim_start_matches('\u{feff}');
    let mut section = String::new();
    let mut tables = BTreeMap::<String, BTreeMap<u32, &str>>::new();
    let mut sensor = None;
    let mut regs = Vec::new();
    let mut list = false;
    for (idx, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') {
            section = line.strip_suffix(']').ok_or("unterminated section")?[1..]
                .trim()
                .to_ascii_lowercase();
            if chip == Chip::Gh3036
                && section == "register_list"
                && std::mem::replace(&mut list, true)
            {
                return Err("duplicate Register_List".into());
            }
            if chip == Chip::Gh3220
                && section.ends_with("register-table")
                && tables.insert(section.clone(), BTreeMap::new()).is_some()
            {
                return Err(format!("duplicate {section}"));
            }
            continue;
        }
        if chip == Chip::Gh3036 && section == "register_list" {
            let line = line.split("//").next().unwrap().trim();
            if matches!(
                line.split([',', ' ', '\t']).next(),
                Some("addr" | "address")
            ) {
                continue;
            }
            let raw = line
                .strip_suffix(',')
                .unwrap_or(line)
                .trim()
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .ok_or_else(|| format!("invalid pair on line {}", idx + 1))?;
            let p = pair(raw)?;
            if p.0 >= 0xfffe || regs.len() >= 300 {
                return Err("invalid GH3036 address or more than 300 pairs".into());
            }
            regs.push(p);
        }
        if section == "initinfo" || tables.contains_key(&section) {
            let (key, raw) = line
                .split_once('=')
                .ok_or_else(|| format!("missing = on line {}", idx + 1))?;
            let raw = raw.trim();
            let value = if let Some(v) = raw.strip_prefix('"') {
                v.strip_suffix('"').ok_or("unterminated string")?
            } else {
                raw
            };
            if section == "initinfo" {
                if key.trim().eq_ignore_ascii_case("SensorType") && sensor.replace(value).is_some()
                {
                    return Err("duplicate SensorType".into());
                }
            } else if key.trim() != "size" {
                let id = key
                    .trim()
                    .split('\\')
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .map_err(|_| "invalid table key")?;
                if tables
                    .get_mut(&section)
                    .unwrap()
                    .insert(id, value)
                    .is_some()
                {
                    return Err(format!("duplicate chunk {id}"));
                }
            }
        }
    }
    let expected = match chip {
        Chip::Gh3036 => "GH3036",
        Chip::Gh3220 => "GH3220",
    };
    if sensor.is_some_and(|s| s != expected) || (chip == Chip::Gh3220 && sensor.is_none()) {
        return Err(format!("expected SensorType={expected}"));
    }
    for (name, parts) in tables {
        let body = parts.into_values().collect::<Vec<_>>().join("\n");
        regs.extend(array(&body).map_err(|e| format!("[{name}] {e}"))?);
    }
    if regs.is_empty() {
        return Err("no register table".into());
    }
    Ok(regs)
}
pub fn load(profile: &Profile, dir: &Path) -> Result<Vec<Table>, String> {
    if profile.chip == Chip::Gh3220 && profile.pathway == Pathway::Mcu {
        return Ok(vec![]);
    }
    let mut matches = BTreeMap::<Item, PathBuf>::new();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(ext) = Path::new(&name).extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let compatible = match profile.chip {
            Chip::Gh3036 => ext.ends_with("config"),
            Chip::Gh3220 => ext == "ini",
        };
        if !compatible {
            continue;
        }
        let mut found = None;
        for (item, key) in [
            (Item::BaseNoise, "base_noise"),
            (Item::PpgNoise, "ppg_noise"),
            (Item::Lpctr, "lpctr"),
            (Item::Lplctr, "lplctr"),
        ] {
            if name.contains(key) && found.replace(item).is_some() {
                return Err(format!("ambiguous name {name}"));
            }
        }
        if let Some(item) = found
            && profile.steps.iter().any(|s| s.item == item)
        {
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                return Err(format!("not a regular file {name}"));
            }
            if matches.insert(item, entry.path()).is_some() {
                return Err(format!("duplicate configuration for {item:?}"));
            }
        }
    }
    let mut tables = vec![];
    for item in profile
        .steps
        .iter()
        .map(|s| s.item)
        .filter(|i| !matches!(i, Item::ChipInit | Item::ChipUid))
    {
        let file = matches
            .remove(&item)
            .ok_or_else(|| format!("missing configuration for {item:?}"))?;
        let mut bytes = vec![];
        fs::File::open(&file)
            .and_then(|f| f.take(MAX_INPUT_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        let pairs = parse(profile.chip, &bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        tables.push(Table {
            item,
            file,
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            count: pairs.len(),
            batch_sizes: pairs.chunks(50).map(<[_]>::len).collect(),
            pairs,
        });
    }
    Ok(tables)
}
/// Compare decoded offline evidence with the actual ordered table, including
/// repeated addresses. A matching file name or register count is insufficient.
pub fn evaluate_rpc(
    profile: &Profile,
    dir: &Path,
    bytes: &[u8],
) -> Result<serde_json::Value, String> {
    use serde::Deserialize;
    use serde_json::json;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Evidence {
        source: String,
        branch: String,
        init: [u16; 1],
        uid_halves_valid: [bool; 2],
        rows: Vec<Reading>,
        finished_ms: u64,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reading {
        mode: u8,
        regs: Vec<Pair>,
        words: Vec<u16>,
        sampling_ms: u32,
    }
    if profile.chip != Chip::Gh3036
        || profile.pathway != Pathway::Probe
        || bytes.len() > MAX_INPUT_BYTES
    {
        return Err("expected GH3036 offline MCU replay".into());
    }
    let data: Evidence = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if data.source != "offline"
        || data.branch != "gh3036-mcu"
        || data.init != [1]
        || data.uid_halves_valid != [true, true]
        || data.rows.len() + 2 != profile.steps.len()
    {
        return Err("incomplete or incompatible MCU replay".into());
    }
    let tables = load(profile, dir)?;
    if tables.len() != data.rows.len() {
        return Err("missing tables".into());
    }
    let mut rows = vec![];
    let mut passed = true;
    let mut sample_total = 0u64;
    for (idx, step) in profile.steps.iter().enumerate() {
        let (values, table, sampling) = match step.item {
            Item::ChipInit => (vec![Some(f64::from(data.init[0]))], None, None),
            Item::ChipUid => (
                data.uid_halves_valid
                    .iter()
                    .map(|&v| v.then_some(1.))
                    .collect(),
                None,
                None,
            ),
            _ => {
                let i = idx.checked_sub(2).ok_or("invalid step order")?;
                let r = data.rows.get(i).ok_or("missing measurement")?;
                let t = tables.get(i).ok_or("missing table")?;
                if r.mode != step.mode
                    || t.item != step.item
                    || r.regs != t.pairs
                    || r.words.len() != step.thresholds.len()
                    || r.words.len() > 20
                    || r.sampling_ms == 0
                {
                    return Err(format!(
                        "incompatible measurement or register sequence for {:?}",
                        step.item
                    ));
                }
                sample_total += u64::from(r.sampling_ms);
                (
                    r.words.iter().map(|&v| Some(f64::from(v))).collect(),
                    Some(&t.sha256),
                    Some(r.sampling_ms),
                )
            }
        };
        let channels = step.evaluate(&values)?;
        passed &= channels.iter().all(|c| c.passed);
        rows.push(json!({"item":step.item,"unit":step.unit,"channels":channels,"table_sha256":table,"sampling_ms":sampling}));
    }
    if data.finished_ms < sample_total {
        return Err("inconsistent sampling time".into());
    }
    Ok(
        json!({"source":"offline","branch":data.branch,"config_sha256":profile.sha256,"project":profile.project,"version":profile.version,"thresholds_met":passed,"rows":rows,"finished_ms":data.finished_ms}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const INI: &str = "[InitInfo]\nSensorType=GH3220\n[driver-config]\n1\\values=abcdef\n[drvregister-table]\n002=\"{0x0004, 0X002A}, {0004, 001F}\"\n000=\"Reg arr[2] =\"\n001={\n003=\"};\"\n";
    const CONFIG: &str = "[Register_List]\naddr,value\n{0x0010, 0x0002}, // comment\n{0x0010, 0x0003}\n[Other]\nunused\n";
    fn profile(chip: Chip, mode: &str) -> Profile {
        let model = if chip == Chip::Gh3220 {
            "gh3220"
        } else {
            "gh3036"
        };
        let uid = mode != "app";
        let text = format!(
            "project: bench\nversion: '1'\nchip: {model}\ncompute_mode: {mode}\nglobal: {{default_operator: lt, fail_action: stop}}\ntests:\n  chip_init: {{enabled: true, mode: 1}}\n  chip_uid: {{enabled: {uid}, mode: 2}}\n  base_noise: {{enabled: true, mode: 4, channels: 4, global_threshold: {{value: 30}}}}\n"
        );
        Profile::parse(text.as_bytes(), chip).unwrap()
    }
    #[test]
    fn rpc_replay_checks_order_chip_and_threshold_equality() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("base_noise.ini"), INI).unwrap();
        let p = profile(Chip::Gh3036, "probe");
        let mut data = serde_json::json!({"source":"offline","branch":"gh3036-mcu","init":[1],"uid_halves_valid":[true,true],"rows":[{"mode":4,"words":[1,2,3,30],"regs":[[16,2],[16,3]],"sampling_ms":3000}],"finished_ms":4900});
        let run =
            |d: &serde_json::Value| evaluate_rpc(&p, dir.path(), &serde_json::to_vec(d).unwrap());
        assert!(run(&data).is_err());
        fs::write(dir.path().join("base_noise.config"), CONFIG).unwrap();
        let result = run(&data).unwrap();
        assert_eq!(result["thresholds_met"], false);
        assert_eq!(result["rows"][2]["channels"][3]["passed"], false);
        data["rows"][0]["words"][3] = 29.into();
        assert_eq!(run(&data).unwrap()["thresholds_met"], true);
        data["rows"][0]["regs"].as_array_mut().unwrap().reverse();
        assert!(run(&data).is_err());
        assert!(
            evaluate_rpc(
                &profile(Chip::Gh3220, "mcu"),
                dir.path(),
                &serde_json::to_vec(&data).unwrap()
            )
            .is_err()
        );
    }
    #[test]
    fn mcu_never_reads_a_register_directory() {
        let dir = tempfile::tempdir().unwrap();
        let p = profile(Chip::Gh3220, "mcu");
        assert!(load(&p, &dir.path().join("absent")).unwrap().is_empty());
        fs::write(dir.path().join("base_noise.ini"), "broken").unwrap();
        assert!(load(&p, dir.path()).unwrap().is_empty());
    }
    #[test]
    fn mixed_directory_selects_only_the_matching_chip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let a = profile(Chip::Gh3036, "probe");
        let b = profile(Chip::Gh3220, "app");
        fs::write(path.join("Base_Noise.INI"), INI).unwrap();
        assert!(load(&a, path).is_err());
        fs::write(path.join("Base_Noise.CONFIG"), CONFIG).unwrap();
        let ra = load(&a, path).unwrap();
        let rb = load(&b, path).unwrap();
        assert_eq!(ra[0].pairs, [(16, 2), (16, 3)]);
        assert_eq!(rb[0].pairs, [(4, 42), (4, 31)]);
        fs::write(path.join("base_noise_v2.ini"), INI).unwrap();
        assert!(load(&b, path).is_err());
        assert!(load(&a, path).is_ok());
        fs::write(path.join("base_noise_v2.ExtConfig"), CONFIG).unwrap();
        assert!(load(&a, path).is_err());
    }
    #[test]
    fn malformed_tables_never_produce_partial_batches() {
        for (from, to) in [
            ("GH3220", "GH3036"),
            ("arr[2]", "arr[1]"),
            ("002=", "001="),
            ("0X002A", "0x10000"),
            ("001F", "oops"),
            ("};", ""),
        ] {
            assert!(
                parse(Chip::Gh3220, INI.replace(from, to).as_bytes()).is_err(),
                "{from}"
            );
        }
        assert!(
            parse(
                Chip::Gh3220,
                b"[InitInfo]\nSensorType=GH3220\n[driver-config]\n1\\values=abcdef"
            )
            .is_err()
        );
        for n in [0usize, 1, 50, 51, 300, 301] {
            let config = format!("[Register_List]\n{}", "{0001,0020}\n".repeat(n));
            let result = parse(Chip::Gh3036, config.as_bytes());
            assert_eq!(result.is_ok(), (1..=300).contains(&n));
        }
    }
}
