//! Declarative protocol workspace layout. Data only: wire labels are never
//! executed and eligibility still comes from the typed service ticket.
use crate::{capabilities::catalog, profile::Chip};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::OnceLock};

const MAX_BYTES: usize = 256 * 1024;
const FORMATS: &[&str] = &[
    "text",
    "u8",
    "u16",
    "u32",
    "i8",
    "i32",
    "u64",
    "hex8",
    "hex16",
    "hex32",
    "bytes",
    "path",
    "bool",
    "enum",
    "count",
    "list",
    "json",
    "status",
    "function_mask",
];

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSchema {
    pub version: u16,
    pub protocol: String,
    pub pages: Vec<Page>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub title_en: String,
    pub rows: Vec<CommandRow>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CommandRow {
    pub id: String,
    pub label: String,
    pub label_en: String,
    pub capability: Option<String>,
    pub wire: Option<String>,
    pub state: RowState,
    pub note: Option<String>,
    pub note_en: Option<String>,
    pub controls: Vec<Control>,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Query,
    Preview,
    Register,
    Sampling,
    DeviceAction,
    Factory,
    RpcAction,
    Unavailable,
    Receive,
    Local,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub id: String,
    pub widget: Widget,
    pub label: String,
    pub label_en: String,
    pub bind: Option<String>,
    pub format: Option<String>,
    pub options_from: Option<String>,
    pub source: Option<OutputSource>,
    #[serde(default)]
    pub options: Vec<Choice>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputSource {
    /// Offset in the already matched, typed response value, not its wire frame.
    pub offset: usize,
    pub length: Option<usize>,
    pub encoding: OutputEncoding,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputEncoding {
    U8,
    BeU32,
    Utf8OrHex,
    Hex,
}
impl OutputSource {
    fn valid(&self) -> bool {
        const MAX_END: usize = 4096;
        self.offset < MAX_END
            && self.length.is_none_or(|n| {
                n != 0 && self.offset.checked_add(n).is_some_and(|end| end <= MAX_END)
            })
            && match self.encoding {
                OutputEncoding::U8 => self.length == Some(1),
                OutputEncoding::BeU32 => self.length == Some(4),
                OutputEncoding::Utf8OrHex | OutputEncoding::Hex => true,
            }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Widget {
    DateTime,
    Label,
    Input,
    ReadOnly,
    Button,
    Select,
    Combobox,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: u32,
    pub label: String,
    pub label_en: String,
}

fn chip(protocol: &str) -> Result<Chip, String> {
    match protocol {
        "gh-uprotocol" => Ok(Chip::Gh3220),
        "gh-rpc" => Ok(Chip::Gh3036),
        _ => Err("No command schema adapter registered for this protocol".into()),
    }
}
fn valid_identifier(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

pub fn parse(yaml: &str) -> Result<WorkspaceSchema, String> {
    if yaml.len() > MAX_BYTES
        || yaml.contains(['&', '*', '!', '%', '\0'])
        || yaml.lines().any(|s| {
            let s = s.trim_start();
            s.starts_with("---") || s.starts_with("...")
        })
    {
        return Err("Schema exceeds limits or uses YAML directives, tags, anchors, aliases or multiple documents".into());
    }
    let schema: WorkspaceSchema = serde_yaml::from_str(yaml).map_err(|e| e.to_string())?;
    schema.validate()?;
    Ok(schema)
}

impl WorkspaceSchema {
    fn validate(&self) -> Result<(), String> {
        if self.version != 1 || !(1..=16).contains(&self.pages.len()) {
            return Err("Invalid schema version or page count".into());
        }
        let chip = chip(&self.protocol)?;
        let caps = catalog(chip);
        let mut page_ids = BTreeSet::new();
        let mut row_ids = BTreeSet::new();
        let mut seen_caps = BTreeSet::new();
        for page in &self.pages {
            if !valid_identifier(&page.id)
                || !page_ids.insert(&page.id)
                || !text(&page.title, 128)
                || !text(&page.title_en, 128)
                || page.rows.is_empty()
            {
                return Err(format!("Invalid or duplicate page: {}", page.id));
            }
            for row in &page.rows {
                let fail = |why: &str| format!("{}.{}: {why}", page.id, row.id);
                if !valid_identifier(&row.id)
                    || !row_ids.insert(&row.id)
                    || row_ids.len() > 128
                    || !text(&row.label, 128)
                    || !text(&row.label_en, 128)
                    || row.note.as_ref().is_some_and(|s| !text(s, 700))
                    || row.note_en.as_ref().is_some_and(|s| !text(s, 700))
                    || row.wire.as_ref().is_some_and(|s| !text(s, 256))
                    || !(1..=12).contains(&row.controls.len())
                {
                    return Err(fail("Invalid row, duplicate ID, or row limit exceeded"));
                }
                let cap = if let Some(id) = row.capability.as_ref() {
                    if !seen_caps.insert(id) {
                        return Err(fail("Duplicate capability"));
                    }
                    Some(
                        caps.iter()
                            .find(|c| &c.id == id)
                            .ok_or_else(|| fail("Unknown capability"))?,
                    )
                } else {
                    None
                };
                if let (Some(c), Some(wire)) = (cap, row.wire.as_deref()) {
                    let wire = if chip == Chip::Gh3220 {
                        wire.strip_prefix("0x")
                            .or_else(|| wire.strip_prefix("0X"))
                            .unwrap_or(wire)
                    } else {
                        wire
                    };
                    let same = if chip == Chip::Gh3220 {
                        wire.eq_ignore_ascii_case(c.wire)
                    } else {
                        wire == c.wire
                    };
                    if !same {
                        return Err(fail("Wire label does not match the declared capability"));
                    }
                }
                let mut controls = BTreeSet::new();
                for c in &row.controls {
                    if c.widget == Widget::DateTime
                        && !(chip == Chip::Gh3036
                            && row.state == RowState::Unavailable
                            && matches!(row.id.as_str(), "time" | "timestamp")
                            && c.id == "clock"
                            && c.bind.as_deref() == Some("clock"))
                    {
                        return Err(fail("Local time preview cannot trigger a command"));
                    }
                    if !valid_identifier(&c.id)
                        || !controls.insert(&c.id)
                        || !text(&c.label, 128)
                        || !text(&c.label_en, 128)
                        || c.bind.as_ref().is_some_and(|s| !valid_identifier(s))
                        || c.format.as_deref().is_some_and(|f| !FORMATS.contains(&f))
                        || c.source
                            .as_ref()
                            .is_some_and(|source| c.widget != Widget::ReadOnly || !source.valid())
                        || c.options_from.as_deref().is_some_and(|catalog| {
                            catalog != "protocol_functions"
                                || c.widget != Widget::Combobox
                                || c.format.as_deref() != Some("function_mask")
                                || c.bind.is_none()
                                || !c.options.is_empty()
                                || c.source.is_some()
                        })
                        || (c.format.as_deref() == Some("function_mask")
                            && match c.widget {
                                Widget::Combobox => c.options_from.is_none(),
                                Widget::ReadOnly => c
                                    .source
                                    .as_ref()
                                    .is_some_and(|s| s.encoding != OutputEncoding::BeU32),
                                _ => true,
                            })
                        || c.options.len() > 256
                        || (!c.options.is_empty()
                            && !matches!(c.widget, Widget::Select | Widget::Combobox))
                    {
                        return Err(fail("Invalid, unknown or duplicate control"));
                    }
                    let mut choices = BTreeSet::new();
                    for option in &c.options {
                        if !choices.insert(option.value)
                            || !text(&option.label, 128)
                            || !text(&option.label_en, 128)
                        {
                            return Err(fail("Invalid or duplicate choice"));
                        }
                    }
                }
                let buttons = row
                    .controls
                    .iter()
                    .filter(|c| c.widget == Widget::Button)
                    .count();
                if row.state == RowState::Receive && buttons != 0 {
                    return Err(fail("Receive-only rows cannot declare a button"));
                }
                if row.state == RowState::RpcAction {
                    let input = |c: &Control, name: &str| {
                        c.widget == Widget::Input && c.id == name && c.bind.as_deref() == Some(name)
                    };
                    let select = |c: &Control, name: &str, choices: &[u32]| {
                        c.widget == Widget::Select
                            && c.id == name
                            && c.bind.as_deref() == Some(name)
                            && c.options
                                .iter()
                                .map(|o| o.value)
                                .eq(choices.iter().copied())
                    };
                    let output = |c: &Control| c.widget == Widget::ReadOnly && c.id == "result";
                    let valid = match (row.id.as_str(), row.controls.as_slice()) {
                        ("reg_read", [addr, count, result, _]) => {
                            input(addr, "reg_addr") && input(count, "read_len") && output(result)
                        }
                        ("reg_write", [addr, value, _]) => {
                            input(addr, "reg_addr") && input(value, "reg_val")
                        }
                        ("download", [stage, _]) => {
                            stage.widget == Widget::Label && stage.id == "stage"
                        }
                        ("reg_list", [regs, _]) => input(regs, "regs"),
                        ("work_mode", [mode, _]) => select(mode, "work_mode", &[0, 2]),
                        ("link_status", [kind, result, _]) => {
                            select(kind, "link_type", &[0]) && output(result)
                        }
                        ("factory_get", [mode, result, _]) => {
                            select(mode, "test_mode", &[1, 2, 4, 8, 16, 32]) && output(result)
                        }
                        ("factory_set", [mode, _]) => {
                            select(mode, "test_mode", &[1, 2, 4, 8, 16, 32])
                        }
                        ("chip_ctrl", [ctrl, _]) => {
                            select(ctrl, "ctrl_type", &[195, 196, 194, 192])
                        }
                        ("switch", [func, ctrl, _]) => {
                            func.id == "target_func_mode"
                                && func.options_from.as_deref() == Some("protocol_functions")
                                && select(ctrl, "ctrl_type", &[0, 1])
                        }
                        _ => false,
                    };
                    if chip != Chip::Gh3036
                        || !valid
                        || row
                            .capability
                            .as_deref()
                            .and_then(|v| v.strip_prefix("gh3036."))
                            != Some(row.id.as_str())
                        || buttons != 1
                        || !row
                            .controls
                            .last()
                            .is_some_and(|c| c.widget == Widget::Button)
                    {
                        return Err(fail("Unexpected GH RPC operation or control layout"));
                    }
                }
                if row.state == RowState::Factory {
                    let valid = match (row.id.as_str(), row.controls.as_slice()) {
                        ("mpt_enter" | "mpt_exit" | "mpt_stop", [label, _]) => {
                            label.widget == Widget::Label
                        }
                        ("mpt_start", [item, _]) => {
                            item.widget == Widget::Select
                                && item.id == "item"
                                && item.options.iter().map(|o| o.value).eq(0..6)
                        }
                        ("mpt_result" | "mpt_status", [item, result, _]) => {
                            item.widget == Widget::ReadOnly
                                && item.id == "item"
                                && result.widget == Widget::ReadOnly
                                && result.id
                                    == if row.id == "mpt_result" {
                                        "values"
                                    } else {
                                        "running"
                                    }
                        }
                        _ => false,
                    };
                    if chip != Chip::Gh3220
                        || !valid
                        || row
                            .capability
                            .as_deref()
                            .and_then(|v| v.strip_prefix("gh3220."))
                            != Some(row.id.as_str())
                        || buttons != 1
                        || !row
                            .controls
                            .last()
                            .is_some_and(|c| c.widget == Widget::Button)
                    {
                        return Err(fail("Unexpected MPT operation or control layout"));
                    }
                }
                if row.state == RowState::DeviceAction {
                    let valid = match (row.id.as_str(), row.controls.as_slice()) {
                        ("ecg_cascade", [action, _]) => {
                            action.widget == Widget::Select
                                && action.id == "operation"
                                && action.options.iter().map(|o| o.value).eq(0..4)
                        }
                        ("package_test", [data, reply, _]) => {
                            data.widget == Widget::Input
                                && data.id == "data"
                                && reply.widget == Widget::ReadOnly
                                && reply.id == "reply"
                                && reply.source.is_some()
                        }
                        ("load_reg_list", [table, _]) => {
                            table.widget == Widget::Input && table.id == "regs"
                        }
                        ("conn_status", [code, _]) => {
                            code.widget == Widget::ReadOnly
                                && code.id == "code"
                                && code.source.as_ref().is_some_and(|source| {
                                    source.offset == 0
                                        && source.length == Some(1)
                                        && source.encoding == OutputEncoding::Hex
                                })
                        }
                        ("chip_ctrl", [ctrl, _]) => {
                            ctrl.widget == Widget::Select
                                && ctrl.id == "ctrl"
                                && ctrl.options.iter().map(|o| o.value).eq([195, 196, 194, 90])
                        }
                        ("fifo_thr", [thr, _]) => thr.widget == Widget::Input && thr.id == "thr",
                        ("report_event", [mask, _]) => {
                            mask.widget == Widget::Combobox
                                && mask.id == "mask"
                                && mask
                                    .options
                                    .iter()
                                    .map(|o| o.value)
                                    .eq([0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14])
                        }
                        ("switch_slot_func", [slot, extra, func, on, _]) => {
                            slot.widget == Widget::Input
                                && slot.id == "slot"
                                && extra.widget == Widget::Input
                                && extra.id == "extra"
                                && func.id == "func_mask"
                                && func.options_from.as_deref() == Some("protocol_functions")
                                && on.widget == Widget::Select
                                && on.id == "on"
                                && on.options.iter().map(|o| o.value).eq([1, 0])
                        }
                        _ => false,
                    };
                    if chip != Chip::Gh3220
                        || !valid
                        || row
                            .capability
                            .as_deref()
                            .and_then(|v| v.strip_prefix("gh3220."))
                            != Some(row.id.as_str())
                        || buttons != 1
                        || !row
                            .controls
                            .last()
                            .is_some_and(|c| c.widget == Widget::Button)
                    {
                        return Err(fail("Unexpected device operation or control layout"));
                    }
                }
                if row.state == RowState::Sampling {
                    let fields = &row.controls;
                    let valid = match (
                        chip,
                        row.id.as_str(),
                        row.capability.as_deref(),
                        fields.as_slice(),
                    ) {
                        (
                            Chip::Gh3220,
                            "start",
                            Some("gh3220.start"),
                            [label, slots, func, action],
                        ) => {
                            label.widget == Widget::Label
                                && slots.widget == Widget::Combobox
                                && slots.id == "slot_en"
                                && slots.bind.as_deref() == Some("slot_en")
                                && slots.options.iter().map(|o| o.value).eq(0..8)
                                && func.id == "func_mask"
                                && func.options_from.as_deref() == Some("protocol_functions")
                                && action.widget == Widget::Button
                        }
                        (Chip::Gh3220, "stop", Some("gh3220.stop"), [label, func, action]) => {
                            label.widget == Widget::Label
                                && func.widget == Widget::Combobox
                                && func.options_from.as_deref() == Some("protocol_functions")
                                && func.id == "func_mask"
                                && func.source.is_none()
                                && action.widget == Widget::Button
                        }
                        (
                            Chip::Gh3220,
                            "work_mode",
                            Some("gh3220.work_mode"),
                            [mode, func, action],
                        ) => {
                            mode.widget == Widget::Combobox
                                && mode.id == "mode"
                                && mode.options.iter().map(|o| o.value).eq(0..7)
                                && func.id == "func_mask"
                                && func.options_from.as_deref() == Some("protocol_functions")
                                && action.widget == Widget::Button
                        }
                        _ => false,
                    };
                    if !valid {
                        return Err(fail("Unexpected sampling action or control layout"));
                    }
                }
                if row.state == RowState::Register {
                    let read = match (chip, row.id.as_str(), row.capability.as_deref()) {
                        (Chip::Gh3220, "reg_read", Some("gh3220.reg_read")) => true,
                        (Chip::Gh3220, "reg_write", Some("gh3220.reg_write")) => false,
                        _ => return Err(fail("Unregistered register action")),
                    };
                    let mut fields = row.controls.iter();
                    let input = |c: &Control, name: &str, fmt: &str| {
                        c.widget == Widget::Input
                            && c.id == name
                            && c.bind.as_deref() == Some(name)
                            && c.format.as_deref() == Some(fmt)
                    };
                    if !fields.next().is_some_and(|c| input(c, "addr", "hex16"))
                        || !fields.next().is_some_and(|c| {
                            if read {
                                input(c, "count", "u8")
                            } else {
                                input(c, "values", "list")
                            }
                        })
                        || (read
                            && !fields.next().is_some_and(|c| {
                                c.widget == Widget::ReadOnly
                                    && c.source.as_ref().is_some_and(|s| {
                                        s.offset == 0
                                            && s.length.is_none()
                                            && s.encoding == OutputEncoding::Hex
                                    })
                            }))
                        || !fields.next().is_some_and(|c| c.widget == Widget::Button)
                        || fields.next().is_some()
                    {
                        return Err(fail("Unexpected register control layout"));
                    }
                }
                if matches!(row.state, RowState::Query | RowState::Preview) {
                    let c = cap.ok_or_else(|| fail("Missing typed adapter capability"))?;
                    if c.disabled_reason.is_some()
                        || (row.state == RowState::Query && chip != Chip::Gh3220)
                        || buttons != 1
                        || row
                            .controls
                            .last()
                            .is_none_or(|c| c.widget != Widget::Button)
                    {
                        return Err(fail(
                            "Adapter not executable for this state, or invalid action",
                        ));
                    }
                    let params: Vec<_> = row
                        .controls
                        .iter()
                        .filter(|c| {
                            matches!(c.widget, Widget::Input | Widget::Select | Widget::Combobox)
                        })
                        .collect();
                    if c.options.is_empty() {
                        if !params.is_empty() {
                            return Err(fail("Adapter accepts no parameters"));
                        }
                    } else if !matches!(params.as_slice(), [k] if k.bind.as_deref() == Some("kind")
                        && matches!(k.widget, Widget::Select | Widget::Combobox)
                        && !k.options.is_empty()
                        && k.options.iter().all(|o| u8::try_from(o.value).is_ok_and(|v| c.options.contains(&v))))
                    {
                        return Err(fail("Options do not match the typed kind adapter"));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_complete(&self) -> Result<(), String> {
        let declared = self
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .filter_map(|r| r.capability.as_deref())
            .collect::<BTreeSet<_>>();
        let caps = catalog(chip(&self.protocol)?);
        if let Some(missing) = caps.iter().find(|c| !declared.contains(c.id.as_str())) {
            return Err(format!("Built-in command schema missing {}", missing.id));
        }
        Ok(())
    }
}

pub fn builtin(protocol: &str) -> Result<&'static WorkspaceSchema, String> {
    type Cache = OnceLock<Result<WorkspaceSchema, String>>;
    static U: Cache = OnceLock::new();
    static RPC: Cache = OnceLock::new();
    let (cache, source) = match chip(protocol)? {
        Chip::Gh3220 => (&U, include_str!("gh3220/schema.yaml")),
        Chip::Gh3036 => (&RPC, include_str!("gh_rpc/schema.yaml")),
    };
    cache
        .get_or_init(|| {
            let s = parse(source)?;
            if s.protocol != protocol {
                return Err("Built-in schema's protocol ID does not match the registry".into());
            }
            s.validate_complete()?;
            Ok(s)
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(test)]
mod tests;
