//! Local allow-list only: user declarations cannot provide a wire key or bytes.
#[cfg(test)]
use crate::rpc::RpcFrame;
use crate::{
    gh_rpc::{self, Values},
    gh3220,
    profile::{Chip, Profile},
    session::BinaryMessage,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub id: String,
    pub label: String,
    pub group: String,
    pub disabled_reason: Option<String>,
    pub options: Vec<u8>,
    pub wire: &'static str,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedRequest {
    pub bytes: Vec<u8>,
    pub matcher: ReplyMatcher,
    pub timeout_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyMatcher {
    rpc: Option<rpc_operations::RpcResponse>,
    operation: Option<operations::Response>,
    op: u8,
    kind: Option<u8>,
    invoke: Option<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedReply {
    pub value: Vec<u8>,
}

pub(crate) fn catalog(chip: Chip) -> Vec<CommandSpec> {
    let mut out = vec![];
    let mut add =
        |id: &str, wire: &'static str, group: &str, reason: Option<&str>, options: &[u8]| {
            out.push(CommandSpec {
                id: format!("{}.{id}", chip.name()),
                label: id.replace('_', " "),
                wire,
                group: group.into(),
                disabled_reason: reason.map(str::to_owned),
                options: options.to_vec(),
            });
        };
    let idle = Some("Requires verified idle state and register allow-list");
    let write = Some("State-changing operation: not enabled");
    let rx = Some("Receive only");
    let unsupported = Some("Unverified request or reply contract");
    let factory = Some("Requires exclusive factory session");
    match chip {
        Chip::Gh3220 => {
            add(
                "version",
                "19",
                "Query",
                None,
                &[1, 10, 11, 12, 14, 15, 16, 17, 18],
            );
            add("max_len", "A0", "Query", None, &[]);
            add("opened_func", "25", "Query", None, &[]);
            add(
                "conn_status",
                "1A",
                "Query",
                Some("Requires typed idle check"),
                &[],
            );
            add(
                "debug_status",
                "A2",
                "Diagnostics",
                None,
                &[0, 1, 2, 3, 4, 16],
            );
            add("reg_read", "03", "Register", idle, &[]);
            for (id, op, group) in [
                ("reg_write", "03", "Register"),
                ("load_reg_list", "A1", "Register"),
                ("work_mode", "10", "Control"),
                ("start", "0C", "Sampling"),
                ("stop", "0C", "Sampling"),
                ("switch_slot_func", "1C", "Sampling"),
                ("chip_ctrl", "17", "Control"),
                ("fifo_thr", "12", "Sampling"),
                ("report_event", "13", "Control"),
            ] {
                add(id, op, group, write, &[]);
            }
            for (id, op) in [
                ("package_test", "05"),
                ("ecg_classification", "14"),
                ("ecg_cascade", "26"),
                ("bp_transfer", "2B"),
                ("function_info", "2C"),
            ] {
                add(id, op, "Diagnostics", unsupported, &[]);
            }
            add("data", "0B", "Sampling", rx, &[]);
            add("event", "16", "Diagnostics", rx, &[]);
            for (id, op) in [
                ("mpt_enter", "10"),
                ("mpt_exit", "10"),
                ("mpt_start", "80"),
                ("mpt_result", "81"),
                ("mpt_stop", "82"),
                ("mpt_status", "83"),
            ] {
                add(id, op, "Factory", factory, &[]);
            }
        }
        Chip::Gh3036 => {
            add(
                "version",
                "GH3X_GetVersion",
                "Query",
                None,
                &[1, 3, 4, 5, 6, 7, 8, 9, 10, 32, 33, 34, 35, 36],
            );
            add("reg_read", "GH3X_RegsReadCmd", "Register", idle, &[]);
            for (id, key, group) in [
                ("reg_write", "GH3X_RegsWriteCmd", "Register"),
                ("bit_write", "GH3X_RegBitFieldWriteCmd", "Register"),
                ("chip_ctrl", "GH3X_ChipCtrl", "Control"),
                ("download", "download_config", "Control"),
                ("reg_list", "GH3X_RegsListWriteCmd", "Register"),
                ("switch", "GH3X_SwFunctionCmd", "Sampling"),
                ("low_power", "gh_low_power_cmd", "Control"),
                ("work_mode", "GHSetWorkModeCmd", "Control"),
                ("timestamp", "gh_timestamp_set", "Control"),
                ("time", "gh_time_set", "Control"),
            ] {
                add(id, key, group, write, &[]);
            }
            for (id, key) in [("factory_set", "F_SetMode"), ("factory_get", "F_GetMode")] {
                add(id, key, "Factory", factory, &[]);
            }
            for (id, key) in [
                ("data", "G"),
                ("event", "Event"),
                ("frame", "F"),
                ("firmware", "FW"),
            ] {
                add(id, key, "Diagnostics", rx, &[]);
            }
            add(
                "bit_list",
                "GH3X_RegsBitFieldWriteCmd",
                "Register",
                unsupported,
                &[],
            );
            add(
                "link_status",
                "get_chip_link_status",
                "Query",
                unsupported,
                &[],
            );
        }
    }
    out
}
pub fn preview(
    profile: &Profile,
    id: &str,
    kind: Option<u8>,
    invoke: u8,
) -> Result<TypedRequest, String> {
    let valid = |c: &CommandSpec| {
        c.id == id
            && c.disabled_reason.is_none()
            && kind.map_or_else(|| c.options.is_empty(), |v| c.options.contains(&v))
    };
    if profile.protocol != profile.chip.protocol()
        || !profile.commands.iter().any(valid)
        || !catalog(profile.chip).iter().any(valid)
    {
        return Err("unsupported capability or argument".into());
    }
    let op = match id {
        "gh3220.version" => 0x19,
        "gh3220.max_len" => 0xa0,
        "gh3220.opened_func" => 0x25,
        "gh3220.debug_status" => 0xa2,
        // Use the existing typed SALL secure-request envelope, not the
        // old manager's CALL without an on-wire correlation byte.
        "gh3036.version" if invoke != 0 => {
            let bytes = gh_rpc::version_query(kind.ok_or("missing kind")?, invoke)
                .map_err(|_| "invalid RPC command")?;
            return Ok(TypedRequest {
                bytes,
                matcher: ReplyMatcher {
                    rpc: None,
                    operation: None,
                    op: 0,
                    kind,
                    invoke: Some(invoke),
                },
                timeout_ms: 1000,
            });
        }
        _ => return Err("unsupported capability".into()),
    };
    let bytes = gh3220::encode_query(op, kind).map_err(|_| "invalid request")?;
    Ok(TypedRequest {
        bytes,
        matcher: ReplyMatcher {
            rpc: None,
            operation: None,
            op,
            kind,
            invoke: None,
        },
        timeout_ms: 2000,
    })
}
impl ReplyMatcher {
    pub fn matches(&self, message: &BinaryMessage) -> Option<DecodedReply> {
        if let Some(rpc) = &self.rpc {
            return rpc.decode(message);
        }
        if let Some(response) = &self.operation {
            return response.decode(self.op, message);
        }
        let value = match message {
            BinaryMessage::UProtocol { cmd, payload }
                if self.invoke.is_none() && *cmd == self.op =>
            {
                match (*cmd, payload.as_slice()) {
                    (0x19, [kind, n, v @ ..])
                        if Some(*kind) == self.kind && *n > 0 && *n as usize == v.len() =>
                    {
                        v.to_vec()
                    }
                    (0xa0, [n]) if *n != 0 => vec![*n],
                    // GH3X2X_UprotocolHandleGetOpenedFuncCmd sets byte 0 to zero;
                    // other firmware reports max packet length there.
                    (0x25, [_, _, _, _, _]) => payload.clone(),
                    (0xa2, [kind, n, data @ ..])
                        if Some(*kind) == self.kind && data.len() == 4 && (1..=4).contains(n) =>
                    {
                        data[..*n as usize].to_vec()
                    }
                    _ => return None,
                }
            }
            // ComBridge rpc/core.rs SecureResponse::Return, invoke inside the
            // response parameters. The outer secure command bit denotes a request.
            BinaryMessage::Rpc(f)
                if self.invoke.is_some()
                    && f.invoke.is_none()
                    && f.index.is_none()
                    && f.type_key & 0xc0 == 0x80
                    && f.key == b"GH3X_GetVersion" =>
            {
                let [0x19, 2, 0x19, invoke, rest @ ..] = f.params.as_slice() else {
                    return None;
                };
                if Some(*invoke) != self.invoke {
                    return None;
                }
                let p = gh_rpc::unpack(rest).ok()?;
                let [
                    gh_rpc::Parameter {
                        width_bits: 8,
                        array: true,
                        values: Values::Unsigned(bytes),
                    },
                ] = p.as_slice()
                else {
                    return None;
                };
                // The original GH3036 firmware wrapper uses a 150-byte buffer.
                if !(1..=150).contains(&bytes.len()) {
                    return None;
                }
                bytes.iter().map(|&b| b as u8).collect()
            }
            _ => return None,
        };
        Some(DecodedReply { value })
    }
}

#[cfg(test)]
mod typed_command;

mod operations;
pub use operations::{Gh3220Command, preview_gh3220};

mod rpc_operations;
pub use rpc_operations::{GhRpcCommand, preview_gh_rpc};
