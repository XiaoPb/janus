//! Script-local protocol bindings. The application service alone owns the transport
//! and is the sole arbiter of typed replies; byte echoes never become acknowledgements.

use crate::{
    AppService, Gh3220Command as Gh, GhRpcCommand as Rpc, Route, StreamBinding, TypedPhase,
    TypedPreview, automation::ExternalHost, command_schema, simple_schema,
};
use janus_protocols::{
    DecodeEvent,
    session::{
        Command, NumericMapping, Session, SessionRegistry, StructuredEvent, preview_command,
    },
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fmt::Write as _,
    time::{Duration, Instant},
};

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02X}");
    }
    s
}
fn gh(id: &str) -> bool {
    matches!(id, "gh-uprotocol" | "gh-rpc")
}
fn line_tx(id: &str) -> bool {
    matches!(id, "plain-text" | "line-delimited" | "line-regex")
}

/// The compiled-in catalog. A parser supporting a command does not imply an
/// authorized live route: that distinction is checked again for every request.
pub fn list() -> Value {
    Value::Array(
        SessionRegistry::DESCRIPTORS
            .iter()
            .map(|d| {
                json!({
                    "id":d.id,"name":d.name,"version":d.version,"max_frame_bytes":d.max_frame_bytes,
                    "commands":gh(d.id),"send_frame":line_tx(d.id)
                })
            })
            .collect(),
    )
}
fn keys(value: &Value, allowed: &[&str]) -> Result<(), String> {
    if value
        .as_object()
        .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
    {
        Ok(())
    } else {
        Err("invalid_arguments".into())
    }
}

struct Local {
    options: Value,
    session: Session,
    queue: VecDeque<Value>,
    overflow: bool,
}
fn local(id: &str, opts: &Value) -> Result<Local, String> {
    let rule = if let Some(form) = simple_schema::builtin(id) {
        let names: Vec<_> = form.fields.iter().map(|f| f.id.as_str()).collect();
        keys(opts, &names)?;
        let get = |i: usize| -> Result<&str, String> {
            let Some(f) = form.fields.get(i) else {
                return Ok("");
            };
            match opts.get(&f.id) {
                Some(v) => v
                    .as_str()
                    .filter(|s| s.len() <= f.max_bytes)
                    .ok_or_else(|| "invalid_field".into()),
                None => Ok(&f.default),
            }
        };
        simple_schema::parse(id, get(0)?, get(1)?).map_err(|e| e.to_string())?
    } else {
        keys(opts, &[])?;
        simple_schema::Rule::Plain
    };
    let session = match rule {
        simple_schema::Rule::Json { pointer, channel } => SessionRegistry::open(
            id,
            1,
            Some(NumericMapping {
                pointer: &pointer,
                channel: &channel,
            }),
        ),
        simple_schema::Rule::Line(line) => SessionRegistry::open_config(id, 1, Some(line)),
        simple_schema::Rule::Plain => SessionRegistry::open(id, 1, None),
    }
    .map_err(|e| e.to_string())?;
    Ok(Local {
        options: opts.clone(),
        session,
        queue: VecDeque::new(),
        overflow: false,
    })
}
impl Local {
    // Bounded chunks are consumed only when the previous decoded queue is empty.
    fn feed(&mut self, bytes: &[u8]) {
        let mut emit = |v: Value| {
            if self.queue.len() >= 256 {
                self.overflow = true;
            } else {
                self.queue.push_back(v)
            }
        };
        match &mut self.session{
            Session::Structured(d)=>d.feed_into(bytes,|event|match event{
                StructuredEvent::Line{fields,text}=>emit(json!({"fields":fields,"text":text})),
                StructuredEvent::Record(fields)=>emit(json!({"fields":fields})),
                StructuredEvent::GhSample(s)=>emit(json!({"function":s.function_id,"frame_id":s.frame_id,"fields":s.fields})),
                StructuredEvent::RpcSample(s)=>emit(json!({"function":s.id,"frame_id":s.frame_cnt,"timestamp":s.timestamp,"fields":s.fields()})),
                // Never surface unsolicited/unknown control traffic as a matched reply.
                _=>{}
            }),
            Session::Lines(c)=>for event in c.feed(bytes){
                match event {
                    DecodeEvent::Text(text)=>emit(json!({"text":text})),
                    DecodeEvent::Sample{channel,value}=>emit(json!({"fields":[[channel,value]]})),
                    DecodeEvent::Diagnostic(_)=>{}
                }
            },
            Session::Rpc(d)=>for f in d.feed(bytes).into_iter().flatten(){
                emit(json!({"type_key":f.type_key,"key_hex":hex(&f.key),"invoke":f.invoke,"index":f.index,"params_hex":hex(&f.params)}))
            }
        }
    }
    fn next(&mut self, function: Option<u8>) -> Result<Option<Value>, String> {
        if std::mem::take(&mut self.overflow) {
            self.queue.clear();
            return Err("protocol_overflow".into());
        }

        while let Some(v) = self.queue.pop_front() {
            if function.is_none_or(|f| v["function"] == f) {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }
}

fn schema(id: &str) -> Value {
    let fields:Vec<_>=simple_schema::builtin(id).into_iter().flat_map(|f|&f.fields).map(|f|json!({
        "id":f.id,"name":f.label,"name_en":f.label_en,"default":f.default,"max_bytes":f.max_bytes
    })).collect();
    json!({"protocol_id":id,"version":1,"fields":fields,"send_frame":line_tx(id),"commands":gh(id)})
}
fn commands(id: &str, opts: &Value) -> Result<Value, String> {
    use command_schema::RowState::*;
    keys(opts, &["page", "command_id"])?;
    let mut commands = vec![];
    if gh(id) {
        for page in &command_schema::builtin(id)?.pages {
            if opts.get("page").is_some_and(|p| p != &page.id) {
                continue;
            }
            for row in &page.rows {
                let Some(cap) = row.capability.as_deref() else {
                    continue;
                };
                if matches!(row.state, Unavailable | Receive | Local)
                    || (row.state == Preview && cap != "gh3036.version")
                    // Manual device actions do not automatically grant Lua access.
                    || matches!(cap, "gh3036.work_mode" | "gh3220.conn_status")
                    || opts.get("command_id").is_some_and(|v| v != cap)
                {
                    continue;
                }
                let outputs: Vec<_> = row
                    .controls
                    .iter()
                    .filter(|c| c.source.is_some())
                    .map(|c| &c.id)
                    .collect();
                let (args, op) = signature(cap)?;
                commands.push(json!({"id":cap,"name":row.label,"name_en":row.label_en,
                    "page":page.id,"args":args,"outputs":outputs,"op":op}));
            }
        }
    }
    Ok(Value::Array(commands))
}

fn outputs(protocol: &str, command: &str, value: &[u8]) -> Value {
    use command_schema::OutputEncoding::*;
    let mut result = json!({});
    if let Ok(schema) = command_schema::builtin(protocol) {
        for row in schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .filter(|r| r.capability.as_deref() == Some(command))
        {
            for c in &row.controls {
                let Some(source) = &c.source else { continue };
                let end = source.length.map_or(value.len(), |len| source.offset + len);
                let Some(slice) = value.get(source.offset..end) else {
                    continue;
                };
                result[&c.id] = match source.encoding {
                    U8 if slice.len() == 1 => json!(slice[0]),
                    BeU32 if slice.len() == 4 => {
                        json!(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
                    }
                    Utf8OrHex => json!(
                        std::str::from_utf8(slice)
                            .map(str::to_owned)
                            .unwrap_or_else(|_| hex(slice))
                    ),
                    _ => json!(hex(slice)),
                }
            }
        }
    }
    result
}

fn field<T: serde::de::DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(args[name].clone()).map_err(|_| format!("invalid_argument:{name}"))
}

// Define the script argument list once, for both introspection and conversion.
// Every variant still goes through its original L1 and L2 checks.
macro_rules! commands {
    ($($id:literal => $family:ident::$variant:ident $( { $($name:ident),+ } )? ),+ $(,)?)=>{
        fn signature(id:&str)->Result<(&'static [&'static str], &'static str),String>{
            let names:&'static [&'static str]=match id {
                "gh3220.version"|"gh3220.debug_status"=>&["kind"],
                "gh3220.max_len"|"gh3220.opened_func"=>&[],
                "gh3036.download"=>&["begin"],
                $($id=>&[$($(stringify!($name)),+)?],)+
                _=>return Err("unsupported_command".into())
            };
            let op=match id {
                "gh3220.reg_write"|"gh3220.ecg_cascade"=>"send",
                _=>"request"
            };
            Ok((names,op))
        }
        fn prepare(service:&mut AppService,b:StreamBinding,id:&str,args:&Value)->Result<TypedPreview,String>{
            let (names,_)=signature(id)?;
            keys(args,names)?;
            match id {
                "gh3220.version"|"gh3220.debug_status"=>service.prepare_typed(b,id,Some(field(args,"kind")?)),
                "gh3220.max_len"|"gh3220.opened_func"=>service.prepare_typed(b,id,None),
                "gh3036.download"=>service.prepare_gh_rpc(b,&if field(args,"begin")?{Rpc::DownloadBegin}else{Rpc::DownloadEnd}),
                $($id=>commands!(@prepare service,b,$family,$variant $( { $($name),+ } )?,args),)+
                _=>return Err("unsupported_command".into())
            }.map_err(|e|e.to_string())
        }
    };
    (@prepare $svc:ident,$binding:ident,Gh,$v:ident $( { $($k:ident),+ } )?,$a:ident) => {
        $svc.prepare_gh3220($binding,&Gh::$v $({$($k:field($a,stringify!($k))?),+})?)
    };
    (@prepare $svc:ident,$binding:ident,Rpc,$v:ident $( { $($k:ident),+ } )?,$a:ident) => {
        $svc.prepare_gh_rpc($binding,&Rpc::$v $({$($k:field($a,stringify!($k))?),+})?)
    };
}
commands! {
    "gh3220.reg_read"=>Gh::RegRead{addr,count},
    "gh3220.reg_write"=>Gh::RegWrite{addr,values},
    "gh3220.load_reg_list"=>Gh::LoadRegList{regs},
    "gh3220.work_mode"=>Gh::WorkMode{mode,mask},
    "gh3220.start"=>Gh::Start{slot_en,mask},
    "gh3220.stop"=>Gh::Stop{mask},
    "gh3220.switch_slot_func"=>Gh::SwitchSlotFunc{slot,extra,mask,on},
    "gh3220.fifo_thr"=>Gh::FifoThr{thr},
    "gh3220.report_event"=>Gh::ReportEvent{mask},
    "gh3220.chip_ctrl"=>Gh::ChipCtrl{ctrl},
    "gh3220.ecg_cascade"=>Gh::EcgCascade{op,value},
    "gh3220.package_test"=>Gh::PackageTest{data},
    "gh3220.mpt_enter"=>Gh::MptEnter,
    "gh3220.mpt_exit"=>Gh::MptExit,
    "gh3220.mpt_start"=>Gh::MptStart{item},
    "gh3220.mpt_result"=>Gh::MptResult,
    "gh3220.mpt_stop"=>Gh::MptStop,
    "gh3220.mpt_status"=>Gh::MptStatus,
    "gh3036.reg_list"=>Rpc::RegList{regs},
    "gh3036.version"=>Rpc::Version{kind},
    "gh3036.reg_read"=>Rpc::RegRead{addr,count},
    "gh3036.link_status"=>Rpc::LinkStatus{kind},
    "gh3036.factory_get"=>Rpc::FactoryGet{mode},
    "gh3036.reg_write"=>Rpc::RegWrite{regs},
    "gh3036.chip_ctrl"=>Rpc::ChipCtrl{ctrl},
    "gh3036.switch"=>Rpc::Switch{mask,on},
    "gh3036.factory_set"=>Rpc::FactorySet{mode},
}

// The worker can name capabilities but never supply wire bytes, route, session,
// profile revision or correlation IDs. This object stays inside the service process.
pub(crate) enum Operation {
    #[cfg(feature = "ble-native")]
    BindGh3220,
    Current,
    Frame {
        after: u64,
        until: Instant,
    },
    Typed {
        protocol: &'static str,
        id: String,
        args: Value,
        request: bool,
        timeout_ms: Option<u64>,
    },
    Wait {
        binding: StreamBinding,
        id: String,
        request_id: u64,
        timeout_ms: u64,
    },
}
pub(crate) struct Invocation {
    pub op: Operation,
    pub tx: flume::Sender<Result<Value, String>>,
}
impl Invocation {
    pub(crate) fn owns(&self, service: &AppService, b: Option<StreamBinding>) -> bool {
        matches!(&self.op,Operation::Wait{binding,id,request_id,..}
            if Some(*binding)==b && service.typed_status(*binding).is_some_and(|s|s.id==*id && s.request_id==*request_id))
    }
    pub(crate) fn cancel(&self, service: &mut AppService) {
        if let Operation::Wait { binding, .. } = self.op
            && self.owns(service, Some(binding))
        {
            let _ = service.cancel_typed(binding);
        }
    }
    pub(crate) fn poll(
        &mut self,
        service: &mut AppService,
        binding: Option<StreamBinding>,
        tx: &Route,
        rx: Option<&Route>,
    ) -> Result<Option<Value>, String> {
        let b = binding.ok_or("not_bound")?;
        if b.protocol.id == "raw" || service.stream_binding(b.device_id).ok() != Some(b) {
            return Err("not_bound".into());
        }
        #[allow(unused_mut)]
        let mut exact = tx == &Route::Default && rx == Some(&Route::Default);
        #[cfg(feature = "ble-native")]
        if let Some([receive, send]) = service.protocol_ble_paths(b) {
            exact = tx == &Route::from(send) && rx == Some(&Route::from(receive));
        }
        if !exact {
            return Err("route_mismatch".into());
        }
        match &self.op {
            // Only Bridge can resolve this operation using its live lease
            // and the run's mutable generation.
            #[cfg(feature = "ble-native")]
            Operation::BindGh3220 => Err("permission_denied".into()),
            Operation::Current => {
                let cursor = service
                    .protocol_summary(b)
                    .map_err(|e| e.to_string())?
                    .records;
                Ok(Some(json!({"id":b.protocol.id,"cursor":cursor})))
            }
            Operation::Frame { after, until } => {
                if let Some(row) = service
                    .protocol_next_record(b, *after)
                    .map_err(|e| e.to_string())?
                {
                    Ok(Some(
                        json!({"seq":row.seq,"time_ms":row.time_ms,"fields":row.fields,"text":row.text}),
                    ))
                } else if Instant::now() >= *until {
                    Err("timeout".into())
                } else {
                    Ok(None)
                }
            }
            Operation::Typed {
                protocol,
                id,
                args,
                request,
                timeout_ms,
            } => {
                if *protocol != b.protocol.id || !gh(protocol) {
                    return Err("not_bound".into());
                }
                let ticket = prepare(service, b, id, args)?;
                if ticket.expects_reply() != *request {
                    return Err(if *request {
                        "no_reply"
                    } else {
                        "request_required"
                    }
                    .into());
                }
                let timeout_ms = timeout_ms.unwrap_or(u64::MAX).min(ticket.timeout_ms());
                let request_id = service.submit_typed(ticket).map_err(|e| e.to_string())?;
                self.op = Operation::Wait {
                    binding: b,
                    id: id.clone(),
                    request_id,
                    timeout_ms,
                };
                Ok(None)
            }
            Operation::Wait {
                id,
                request_id,
                timeout_ms,
                ..
            } => {
                let s = service.typed_status(b).ok_or("stale_request")?;
                if !self.owns(service, Some(b)) {
                    return Err("stale_request".into());
                }
                // A caller can shorten the L2 timeout, never extend it. Live
                // requests are cancelled and quarantined by Bridge on timeout.
                if s.elapsed_ms >= *timeout_ms {
                    return Err("timeout".into());
                }
                // No second matcher and no retry on ambiguous failures. Some
                // devices (e.g. µProtocol) have no wire transaction ID. A late
                // duplicated valid reply after a SUCCESS is not distinguishable;
                // after timeout or cancellation L2 blocks unsafe reuse.
                let phase = match s.phase {
                    TypedPhase::Queued | TypedPhase::Transmitted => return Ok(None),
                    TypedPhase::Matched => "matched",
                    TypedPhase::SentWithoutReply => "sent",
                    TypedPhase::TimedOut => return Err("timeout".into()),
                    TypedPhase::Cancelled => return Err("cancelled".into()),
                    TypedPhase::Failed => return Err("failed".into()),
                    TypedPhase::Rejected => return Err("rejected".into()),
                };
                let value = s.value.as_deref().unwrap_or_default();
                Ok(Some(
                    json!({"request_id":request_id,"command_id":id,"phase":phase,"elapsed_ms":s.elapsed_ms,
                     "value_hex":hex(value),"fields":outputs(b.protocol.id,id,value)}),
                ))
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct State {
    serial: u64,
    pub(crate) current_cursor: Option<u64>,
    current: Option<(&'static str, Local)>,
    active: Option<Handle>,
}

enum Handle {
    Current,
    Private((&'static str, Local)),
}

impl State {
    fn activate(&mut self, serial: u64, handle: Handle, live_rotation: Option<bool>) {
        self.serial = serial;
        if live_rotation == Some(true) {
            self.current = None;
            self.current_cursor = None;
        }
        if live_rotation != Some(false)
            || !matches!((&self.active, &handle),
                (Some(Handle::Private((prior, _))), Handle::Private((new, _))) if prior == new)
        {
            self.active = Some(handle);
        }
    }

    pub(crate) fn clear_mqtt_rx(&mut self) {
        // A private decoder can contain a partial frame and completed frames
        // not yet delivered to Lua. Retain its validated configuration and
        // handle, but never stitch data across subscription periods.
        self.current_cursor = None;
        self.current = None;
        if let Some(Handle::Private((id, decoder))) = self.active.take()
            && let Ok(fresh) = local(id, &decoder.options)
        {
            self.active = Some(Handle::Private((id, fresh)));
        }
    }

    fn stream(&mut self, device: bool) -> Result<&mut (&'static str, Local), String> {
        if !device && let Some(Handle::Private(ref mut pair)) = self.active {
            return Ok(pair);
        }
        if !device && self.active.is_none() {
            return Err("closed".into());
        }
        self.current.as_mut().ok_or_else(|| "not_bound".into())
    }
}

impl ExternalHost {
    fn ensure_current(&mut self) -> Result<&'static str, String> {
        if let Some((id, _)) = self.protocol_state.current.as_ref() {
            return Ok(*id);
        }
        let current = self.invoke_protocol(Operation::Current)?;
        let id = SessionRegistry::descriptor(current["id"].as_str().ok_or("not_bound")?, 1)
            .map_err(|e| e.to_string())?
            .id;
        if simple_schema::builtin(id).is_some_and(|form| !form.fields.is_empty()) {
            self.protocol_state.current_cursor = self
                .protocol_state
                .current_cursor
                .or_else(|| current["cursor"].as_u64());
        } else {
            self.protocol_state.current_cursor = None;
        }
        self.protocol_state.current = Some((id, local(id, &json!({}))?));
        Ok(id)
    }

    /// One private, replaceable L1 decoder per run and device. Its RX source is
    /// the same bounded FIFO as read(), not a second transport consumer.
    pub fn protocol(&mut self, op: &str, params: Value) -> Result<Value, String> {
        let empty = json!({});
        let opts = params.get("opts").unwrap_or(&empty);
        match op {
            "list" => {
                keys(opts, &["protocol_id"])?;
                let mut v = list();
                if let Some(filter) = opts.get("protocol_id")
                    && let Some(entries) = v.as_array_mut()
                {
                    entries.retain(|d| d["id"] == *filter)
                }
                return Ok(v);
            }
            "current" | "bind" => {
                let (id, handle) = if op == "current" {
                    (self.ensure_current()?, Handle::Current)
                } else {
                    let id = SessionRegistry::descriptor(
                        params["protocol_id"].as_str().ok_or("invalid_protocol")?,
                        1,
                    )
                    .map_err(|e| e.to_string())?
                    .id;
                    (id, Handle::Private((id, local(id, opts)?)))
                };
                let serial = self
                    .protocol_state
                    .serial
                    .checked_add(1)
                    .ok_or("handle_exhausted")?;
                #[cfg(feature = "ble-native")]
                let live_rotation =
                    if op == "bind" && id == "gh-uprotocol" && self.may_bind_live_ble_protocol() {
                        Some(
                            self.invoke_protocol(Operation::BindGh3220)?
                                .as_bool()
                                .ok_or("invalid_host_response")?,
                        )
                    } else {
                        None
                    };
                #[cfg(not(feature = "ble-native"))]
                let live_rotation = None;
                self.protocol_state.activate(serial, handle, live_rotation);
                return Ok(json!({"handle":self.protocol_state.serial,"protocol_id":id}));
            }
            _ => {}
        }
        let device = op == "next_frame" && params.get("handle").is_none();
        if device {
            self.ensure_current()?;
        } else if params
            .get("handle")
            .is_none_or(|h| *h != self.protocol_state.serial)
        {
            return Err("stale_handle".into());
        }
        let id = self.protocol_state.stream(device)?.0;
        match op {
            "commands" => commands(id, opts),
            "schema" => Ok(schema(id)),
            "configure" => {
                self.protocol_state.active = Some(Handle::Private((id, local(id, opts)?)));
                Ok(json!(true))
            }
            "close" => {
                self.protocol_state.active = None;
                Ok(json!(true))
            }
            "send" | "request" => {
                keys(
                    opts,
                    if op == "request" {
                        &["timeout_ms"]
                    } else {
                        &[]
                    },
                )?;
                let timeout_ms = opts
                    .get("timeout_ms")
                    .map(|_| field::<u64>(opts, "timeout_ms"))
                    .transpose()?;
                if timeout_ms.is_some_and(|n| !(1..=600_000).contains(&n)) {
                    return Err("invalid_timeout".into());
                }
                let command = field(&params, "command_id")?;
                self.invoke_protocol(Operation::Typed {
                    protocol: id,
                    id: command,
                    args: params.get("args").cloned().unwrap_or(empty),
                    request: op == "request",
                    timeout_ms,
                })
            }
            "send_frame" => {
                keys(opts, &[])?;
                keys(&params["frame"], &["text"])?;
                let text = params["frame"]["text"].as_str().ok_or("invalid_frame")?;
                let bytes =
                    preview_command(id, 1, Command::Line(text)).map_err(|e| e.to_string())?;
                Ok(json!({"request_id":self.send(&bytes)?,"phase":"sent"}))
            }
            "next_frame" => {
                keys(opts, &["function", "timeout_ms"])?;
                let timeout = opts
                    .get("timeout_ms")
                    .map(|_| field::<u64>(opts, "timeout_ms"))
                    .transpose()?
                    .unwrap_or(1000);
                if timeout > 600_000 {
                    return Err("invalid_timeout".into());
                }
                let function = opts
                    .get("function")
                    .map(|_| field::<u8>(opts, "function"))
                    .transpose()?;
                let until = Instant::now() + Duration::from_millis(timeout);
                if function.is_some() && !gh(id) {
                    return Err("invalid_function_filter".into());
                }
                if (device || matches!(self.protocol_state.active, Some(Handle::Current)))
                    && let Some(after) = self.protocol_state.current_cursor
                {
                    let frame = self.invoke_protocol(Operation::Frame { after, until })?;
                    self.protocol_state.current_cursor = Some(field(&frame, "seq")?);
                    return Ok(frame);
                }
                let mut attempted = false;
                loop {
                    let (_, decoder) = self.protocol_state.stream(device)?;
                    if let Some(frame) = decoder.next(function)? {
                        return Ok(frame);
                    }
                    let left = until.saturating_duration_since(Instant::now());
                    if attempted && left.is_zero() {
                        return Err("timeout".into());
                    }
                    attempted = true;
                    let bytes = self.read(1024, left.as_millis() as u64)?;
                    if bytes.is_empty() {
                        return Err("timeout".into());
                    }
                    self.protocol_state.stream(device)?.1.feed(&bytes);
                }
            }
            _ => Err("unsupported".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn native_frame_private_decoder_keeps_partial_bytes_and_has_no_commands() {
        let id = "native-frame";
        let catalog = list();
        let entry = catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .unwrap();
        for advertised in [entry, &schema(id)] {
            assert_eq!(advertised["commands"], false);
            assert_eq!(advertised["send_frame"], false);
        }
        assert_eq!(commands(id, &json!({})).unwrap(), json!([]));
        assert!(preview_command(id, 1, Command::Line("x")).is_err());
        assert!(local(id, &json!({"route":"serial"})).is_err());
        assert!(local(id, &json!({"pattern":"slip","mapping":""})).is_err());
        let mut decoder = local(id, &json!({})).unwrap();
        decoder.feed(&[0x0a, 0x82, 0xa2, b'a', b'x', 1]);
        assert_eq!(decoder.next(None).unwrap(), None);
        decoder.feed(&[0xa2, b'a', b'y', 2, 0]);
        assert_eq!(
            decoder.next(None).unwrap().unwrap()["fields"],
            json!([["x", 1.0], ["y", 2.0]])
        );
        assert_eq!(decoder.next(None).unwrap(), None);
        let mut tlv = local(
            id,
            &json!({"pattern":"slip","mapping":"tlv-be;1/i16:temperature"}),
        )
        .unwrap();
        tlv.feed(&[1, 2, 0xff, 0xdb]);
        assert_eq!(tlv.next(None).unwrap(), None);
        tlv.feed(&[0xdc, 0xc0]);
        assert_eq!(
            tlv.next(None).unwrap().unwrap()["fields"],
            json!([["temperature", -64.0]])
        );
    }

    #[test]
    fn native_frame_does_not_enable_live_lua_writes_or_gh_binding() {
        let mut app = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let binding = app
            .bind_protocol_config(
                app.stream_binding(id).unwrap(),
                crate::ProtocolConfig {
                    id: "native-frame".into(),
                    version: 1,
                    line: Some(crate::line_rules::LineRule::NativeFrame {
                        framing: "cobs".into(),
                        mapping: "msgpack;ax:x;ay:y".into(),
                    }),
                },
            )
            .unwrap();
        for protocol in ["native-frame", "gh-uprotocol"] {
            let mut invocation = Invocation {
                op: Operation::Typed {
                    protocol,
                    id: "gh3220.reg_write".into(),
                    args: json!({"addr":1,"values":[2]}),
                    request: false,
                    timeout_ms: None,
                },
                tx: flume::bounded(1).0,
            };
            assert_eq!(
                invocation.poll(
                    &mut app,
                    Some(binding),
                    &Route::Default,
                    Some(&Route::Default)
                ),
                Err("not_bound".into())
            );
        }
        let key = app.session_key(id).unwrap();
        let (_, mut host) = app
            .automation_external(
                key,
                crate::SendRequest::bytes(vec![]),
                Route::Default,
                Instant::now(),
            )
            .unwrap();
        host.set_deadline(Instant::now() + Duration::from_secs(3));
        let h = host
            .protocol("bind", json!({"protocol_id":"native-frame"}))
            .unwrap()["handle"]
            .clone();
        assert!(
            host.protocol("send_frame", json!({"handle":h,"frame":{"text":"x"}}))
                .is_err()
        );
        host.finish(Ok(()));
        app.pump();
        app.automation_tick(Instant::now());
        assert_eq!(app.stream_binding(id).unwrap(), binding);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        app.disconnect(id).unwrap();
    }

    #[test]
    fn repeated_live_bind_keeps_pending_frames_but_rotating_binding_does_not() {
        let new = || Handle::Private(("gh-uprotocol", local("gh-uprotocol", &json!({})).unwrap()));
        let mut state = State::default();
        state.activate(1, new(), Some(true));
        state
            .stream(false)
            .unwrap()
            .1
            .queue
            .push_back(json!({"frame_id": 4}));
        state.current_cursor = Some(11);
        state.activate(2, new(), Some(false));
        assert_eq!(state.serial, 2);
        assert_eq!(state.current_cursor, Some(11));
        assert_eq!(
            state.stream(false).unwrap().1.next(None).unwrap(),
            Some(json!({"frame_id": 4}))
        );
        state
            .stream(false)
            .unwrap()
            .1
            .queue
            .push_back(json!({"frame_id": 5}));
        state.activate(3, new(), Some(true));
        assert_eq!(state.current_cursor, None);
        assert!(state.stream(false).unwrap().1.next(None).unwrap().is_none());
    }

    #[test]
    fn declared_commands_reference_real_executable_capabilities() {
        for id in ["gh3220.mpt_start", "gh3220.mpt_stop"] {
            assert_eq!(signature(id).unwrap().1, "request");
        }
        for (id, count) in [("gh-uprotocol", 22), ("gh-rpc", 10)] {
            let all = commands(id, &json!({})).unwrap();
            for denied in [
                "gh3036.work_mode",
                "gh3036.low_power",
                "gh3036.bit_write",
                "gh3036.firmware",
                "gh3220.conn_status",
                "gh3220.ecg_classification",
                "gh3220.bp_transfer",
                "gh3220.function_info",
            ] {
                assert!(signature(denied).is_err());
                assert_eq!(
                    commands(id, &json!({"command_id": denied})).unwrap(),
                    json!([])
                );
            }
            let entries = all.as_array().unwrap();
            let ids: std::collections::BTreeSet<_> =
                entries.iter().map(|r| r["id"].as_str().unwrap()).collect();
            assert_eq!(ids.len(), count, "{ids:?}");
            assert_eq!(entries.len(), ids.len(), "duplicates: {all}");
        }
    }

    #[test]
    fn current_uses_bound_mapping_then_configure_uses_a_private_decoder() {
        let mut service = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let mut peer = listener.accept().unwrap().0;
        let key = service.session_key(id).unwrap();
        let first = service.stream_binding(id).unwrap();
        let b = service
            .bind_protocol(
                first,
                "json-lines",
                1,
                Some(NumericMapping {
                    pointer: "/volts",
                    channel: "voltage",
                }),
            )
            .unwrap();
        let mut host = service
            .automation_external(
                key,
                crate::SendRequest::bytes(vec![]),
                Route::Default,
                Instant::now(),
            )
            .unwrap()
            .1;
        let worker = thread::spawn(move || {
            host.set_deadline(Instant::now() + Duration::from_secs(5));
            let h = host.protocol("current", json!({})).unwrap()["handle"].clone();
            peer.write_all(b"{\"volts\":3.3}\n{\"volts\":4.2}\n{\"volts\":5.4}\n")
                .unwrap();
            let frame = host
                .protocol("next_frame", json!({"handle":h,"opts":{"timeout_ms":350}}))
                .unwrap();
            assert_eq!(frame["fields"], json!([["voltage", 3.3]]));
            for expected in [4.2, 5.4] {
                let frame = host
                    .protocol("next_frame", json!({"opts":{"timeout_ms":350}}))
                    .unwrap();
                assert_eq!(frame["fields"], json!([["voltage", expected]]));
            }
            host.protocol(
                "configure",
                json!({"handle":h,"opts":{"pattern":"/temp","mapping":"temperature"}}),
            )
            .unwrap();
            peer.write_all(b"{\"temp\":25}\n").unwrap();
            let frame = host
                .protocol("next_frame", json!({"handle":h,"opts":{"timeout_ms":350}}))
                .unwrap();
            assert_eq!(frame["fields"], json!([["temperature", 25.0]]));
            host.finish(Ok(()));
            peer
        });
        while !worker.is_finished() {
            service.pump();
            service.automation_tick(Instant::now());
            thread::sleep(Duration::from_millis(2))
        }
        let _peer = worker.join().unwrap();
        assert_eq!(service.stream_binding(id).unwrap(), b);
        assert_eq!(service.protocol_summary(b).unwrap().records, 3);
    }

    #[test]
    fn cancelling_an_outstanding_query_rejects_a_late_same_kind_response() {
        let mut service = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let mut peer = listener.accept().unwrap().0;
        let key = service.session_key(id).unwrap();
        let first = service.stream_binding(id).unwrap();
        let b = service
            .bind_protocol(first, "gh-uprotocol", 1, None)
            .unwrap();
        let (run, mut host) = service
            .automation_external(
                key,
                crate::SendRequest::bytes(vec![]),
                Route::Default,
                Instant::now(),
            )
            .unwrap();
        let worker = thread::spawn(move || {
            host.set_deadline(Instant::now() + Duration::from_secs(4));
            let h = host.protocol("current", json!({})).unwrap()["handle"].clone();
            host.protocol("request", json!({"handle":h,"command_id":"gh3220.max_len"}))
        });
        let end = Instant::now() + Duration::from_secs(3);
        while !service
            .typed_status(b)
            .is_some_and(|s| s.phase == TypedPhase::Transmitted)
        {
            assert!(Instant::now() < end);
            service.pump();
            service.automation_tick(Instant::now());
            thread::sleep(Duration::from_millis(2))
        }
        assert!(service.automation_stop(key, run, Instant::now()));
        assert!(worker.join().unwrap().is_err());
        peer.write_all(&janus_protocols::gh3220::encode_command(0xa0, &[77]).unwrap())
            .unwrap();
        while service.protocol_summary(b).unwrap().replies == 0 {
            assert!(Instant::now() < end);
            service.pump();
            thread::sleep(Duration::from_millis(2))
        }
        assert_eq!(
            service.typed_status(b).unwrap().phase,
            TypedPhase::Cancelled
        );
        assert!(service.prepare_typed(b, "gh3220.max_len", None).is_err());
    }

    #[test]
    fn caller_timeout_quarantines_a_late_wire_reply() {
        let mut service = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let mut peer = listener.accept().unwrap().0;
        let key = service.session_key(id).unwrap();
        let first = service.stream_binding(id).unwrap();
        let b = service
            .bind_protocol(first, "gh-uprotocol", 1, None)
            .unwrap();
        let (_, mut host) = service
            .automation_external(
                key,
                crate::SendRequest::bytes(vec![]),
                Route::Default,
                Instant::now(),
            )
            .unwrap();
        let worker = thread::spawn(move || {
            host.set_deadline(Instant::now() + Duration::from_secs(4));
            let h = host.protocol("current", json!({})).unwrap()["handle"].clone();
            let res = host.protocol(
                "request",
                json!({"handle":h,"command_id":"gh3220.max_len","opts":{"timeout_ms":35}}),
            );
            assert_eq!(res, Err("timeout".into()));
            host.finish(Ok(()));
        });
        while !worker.is_finished() {
            service.pump();
            service.automation_tick(Instant::now());
            thread::sleep(Duration::from_millis(2))
        }
        worker.join().unwrap();
        assert_eq!(
            service.typed_status(b).unwrap().phase,
            TypedPhase::Cancelled
        );
        peer.write_all(&janus_protocols::gh3220::encode_command(0xa0, &[77]).unwrap())
            .unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        while service.protocol_summary(b).unwrap().replies == 0 {
            assert!(Instant::now() < end);
            service.pump();
            thread::sleep(Duration::from_millis(2))
        }
        assert!(service.prepare_typed(b, "gh3220.max_len", None).is_err());
    }

    #[test]
    fn every_descriptor_opens_and_line_rules_remain_local() {
        assert_eq!(
            list().as_array().unwrap().len(),
            SessionRegistry::DESCRIPTORS.len()
        );
        for d in SessionRegistry::DESCRIPTORS {
            let _ = local(d.id, &json!({})).unwrap_or_else(|e| panic!("{} {e}", d.id));
        }
        let mut decoder = local("line-delimited", &json!({"pattern":",","mapping":""})).unwrap();
        decoder.feed(b"12,");
        assert!(decoder.next(None).unwrap().is_none());
        decoder.feed(b"34\n");
        let v = decoder.next(None).unwrap().unwrap();
        assert_eq!(v["fields"][0][1], 12.0);
        assert_eq!(v["fields"][1][1], 34.0);
        assert!(local("line-regex", &json!({"pattern":"("})).is_err());
        assert!(local("plain-text", &json!({"mapping":"unexpected"})).is_err());
    }

    #[test]
    fn external_script_handles_are_session_local_and_gh_queries_require_a_match() {
        let mut service = AppService::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let mut peer = listener.accept().unwrap().0;
        peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let key = service.session_key(id).unwrap();
        let first = service.stream_binding(id).unwrap();
        let b = service
            .bind_protocol(first, "gh-uprotocol", 1, None)
            .unwrap();
        let mut host = service
            .automation_external_batch(
                vec![(key, crate::SendRequest::bytes(vec![]), Route::Default)],
                Instant::now(),
            )
            .unwrap()
            .pop()
            .unwrap();
        let expected = service
            .prepare_typed(b, "gh3220.max_len", None)
            .unwrap()
            .bytes()
            .to_vec();
        let worker = thread::spawn(move || {
            host.set_deadline(Instant::now() + Duration::from_secs(6));
            let h = host
                .protocol("bind", json!({"protocol_id":"plain-text"}))
                .unwrap()["handle"]
                .clone();
            assert!(
                host.protocol("request", json!({"handle":h,"command_id":"gh3220.max_len"}))
                    .is_err()
            );
            let current = host.protocol("current", json!({})).unwrap()["handle"].clone();
            assert!(host.protocol("schema", json!({"handle":h})).is_err());
            let query = json!({"handle":current,"command_id":"gh3220.max_len","args":{}});
            assert!(host.protocol("send", query.clone()).is_err());
            assert!(
                host.protocol(
                    "request",
                    json!({"handle":current,"command_id":"gh3220.max_len","args":{"kind":1}})
                )
                .is_err()
            );
            let reply = host.protocol("request", query).unwrap();
            assert_eq!(reply["value_hex"], "EE");
            assert_eq!(reply["fields"]["max_len"], 238);
            host.finish(Ok(()));
        });
        let server = thread::spawn(move || {
            let mut received = vec![0; expected.len()];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, expected);
            peer.write_all(
                &janus_protocols::gh3220::encode_command(0x25, &[0, 0, 0, 0, 1]).unwrap(),
            )
            .unwrap();
            thread::sleep(Duration::from_millis(15));
            peer.write_all(&janus_protocols::gh3220::encode_command(0xa0, &[238]).unwrap())
                .unwrap();
            peer
        });
        while !worker.is_finished() {
            service.pump();
            service.automation_tick(Instant::now());
            thread::sleep(Duration::from_millis(2));
        }
        worker.join().unwrap();
        server.join().unwrap();
        assert_eq!(service.stream_binding(id).unwrap(), b);
    }
}
