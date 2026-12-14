use super::*;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: String,
    chip: Chip,
    protocol: Protocol,
    unknown_function: String,
    csv_profiles: BTreeMap<String, Table>,
    functions: Vec<Function>,
    commands: Vec<Command>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Protocol {
    id: String,
    version: u16,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Function {
    id: u8,
    name: String,
    label: Option<String>,
    csv: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    capability: String,
    group: Option<String>,
    label: Option<String>,
    #[serde(default)]
    fields: Vec<Field>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    id: String,
    widget: String,
    options: Option<Vec<Value>>,
    min: Option<u16>,
    max: Option<u16>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Table {
    Legacy(Legacy),
    Custom(Custom),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    template: String,
    timestamp: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Custom {
    info_row: usize,
    header_row: usize,
    data_start_row: usize,
    delimiter: String,
    encoding: String,
    info: String,
    columns: Vec<Col>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Col {
    name: String,
    source: String,
}
fn display(s: String) -> Result<String, String> {
    if s.trim().is_empty()
        || s.len() > 100
        || s.contains(['/', ':'])
        || s.trim_start().starts_with(['=', '+', '-', '@'])
    {
        Err("unsafe display string".into())
    } else {
        Ok(s)
    }
}
fn compile_table(table: Table, chip: Chip, legacy: &ColumnPlan) -> Result<ColumnPlan, String> {
    let t = match table {
        Table::Legacy(l)
            if l.template == format!("{}_v1", chip.name()) && l.timestamp == "device_or_empty" =>
        {
            return Ok(legacy.clone());
        }
        Table::Legacy(_) => return Err("unknown template or timestamp mode".into()),
        Table::Custom(t) => t,
    };
    let mut plan = Rows {
        info: t.info,
        info_row: t.info_row,
        header_row: t.header_row,
        data_start_row: t.data_start_row,
        encoding: t.encoding,
        delimiter: t.delimiter,
    }
    .plan(chip)?;
    for c in t.columns {
        for (name, i) in csv::expand(&c.name)? {
            if plan.columns.len() >= 512 {
                return Err("too many columns".into());
            }
            let key = if let Some(i) = i {
                c.source.replace("{i}", &i.to_string())
            } else {
                c.source.clone()
            };
            if key != "host_rx_ms" && !legacy.sources.contains(&key) {
                return Err(format!("columns.{name}: unknown source"));
            }
            plan.columns.push(name);
            plan.sources.push(key);
        }
    }
    csv::validate(&plan)?;
    Ok(plan)
}
fn restrict(spec: &mut CommandSpec, fields: Vec<Field>, chip: Chip) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for f in fields {
        if !seen.insert(f.id.clone()) {
            return Err("duplicate field".into());
        }
        match f.id.as_str() {
            "kind"
                if f.widget == "select"
                    && !spec.options.is_empty()
                    && f.min.is_none()
                    && f.max.is_none() =>
            {
                let mut values = vec![];
                for o in f.options.ok_or("missing options")? {
                    let n = match o.as_str() {
                        Some("fw") => 1,
                        Some("protocol") => {
                            if chip == Chip::Gh3220 {
                                14
                            } else {
                                5
                            }
                        }
                        Some("chip") => {
                            if chip == Chip::Gh3220 {
                                17
                            } else {
                                8
                            }
                        }
                        Some("drv") => {
                            if chip == Chip::Gh3220 {
                                16
                            } else {
                                7
                            }
                        }
                        _ => decode::<u8>(o)?,
                    };
                    if !spec.options.contains(&n) || values.contains(&n) {
                        return Err("invalid or duplicate option".into());
                    }
                    values.push(n);
                }
                if values.is_empty() {
                    return Err("empty option list".into());
                }
                spec.options = values;
            }
            "addr"
                if spec.id.ends_with(".reg_read")
                    && f.widget == "hex16"
                    && f.options.is_none()
                    && f.min.unwrap_or(0) <= f.max.unwrap_or(u16::MAX) => {}
            "count"
                if spec.id.ends_with(".reg_read")
                    && f.widget == "integer"
                    && f.options.is_none()
                    && 1 <= f.min.unwrap_or(1)
                    && f.min.unwrap_or(1) <= f.max.unwrap_or(16)
                    && f.max.unwrap_or(16) <= 16 => {}
            _ => return Err(format!("unsupported field {}", f.id)),
        }
    }
    Ok(())
}
pub(super) fn compile(
    chip: Chip,
    doc: Value,
    legacy: ColumnPlan,
) -> Result<(Vec<FunctionSpec>, Vec<CommandSpec>), String> {
    let c: Config = decode(doc)?;
    if c.version != "2.0"
        || c.chip != chip
        || c.protocol.id != chip.protocol()
        || c.protocol.version != 1
        || c.unknown_function != "observe_only"
    {
        return Err("incompatible protocol or policy".into());
    }
    if c.functions.is_empty()
        || c.functions.len() > 256
        || c.commands.len() > 128
        || c.csv_profiles.len() > 32
    {
        return Err("declaration size".into());
    }
    let mut tables = BTreeMap::new();
    for (name, t) in c.csv_profiles {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err("invalid profile name".into());
        }
        tables.insert(name, compile_table(t, chip, &legacy)?);
    }
    let mut ids = BTreeSet::new();
    let mut functions = vec![];
    for f in c.functions {
        if !ids.insert(f.id) || chip.function(f.id) != Some(f.name.as_str()) {
            return Err(format!("functions.{}: duplicate or unknown identity", f.id));
        }
        let csv = tables.get(&f.csv).ok_or("missing table")?.clone();
        functions.push(FunctionSpec {
            id: f.id,
            label: display(f.label.unwrap_or_else(|| f.name.clone()))?,
            name: f.name,
            csv,
        });
    }
    let mut available = catalog(chip);
    let mut commands = vec![];
    for cmd in c.commands {
        let idx = available
            .iter()
            .position(|s| s.id == cmd.capability)
            .ok_or("duplicate or unknown capability")?;
        let mut spec = available.remove(idx);
        if let Some(g) = cmd.group {
            spec.group = display(g)?
        }
        if let Some(l) = cmd.label {
            spec.label = display(l)?
        }
        restrict(&mut spec, cmd.fields, chip)?;
        commands.push(spec);
    }
    Ok((functions, commands))
}
