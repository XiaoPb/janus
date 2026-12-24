use janus_automation_lua::{Device, Options, Report, Request, Response, get, put};
use mlua::{
    ChunkMode, Error, HookTriggers, Lua, LuaOptions, Result, StdLib, Table, Value, VmState,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};
fn main() {
    if janus_automation_lua::accept_handshake(
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
    )
    .is_err()
    {
        return;
    }
    let Ok((source, options)) = get::<(String, Options)>(&mut std::io::stdin().lock()) else {
        return;
    };
    let seq = Rc::new(Cell::new(0u64));
    let result = execute(&source, options, seq.clone())
        .map_err(|e| e.to_string().chars().take(1024).collect::<String>());
    let _ = put(
        &mut std::io::stdout().lock(),
        &(seq.get() + 1, Request::Done(result)),
    );
}
fn fail(msg: impl ToString) -> Error {
    Error::runtime(msg.to_string())
}
fn rpc(seq: &Cell<u64>, req: Request) -> Result<Response> {
    let id = seq.get() + 1;
    if id > 10000 {
        return Err(fail("call limit"));
    }
    seq.set(id);
    put(&mut std::io::stdout().lock(), &(id, req)).map_err(fail)?;
    let (got, value) = get::<(u64, Response)>(&mut std::io::stdin().lock()).map_err(fail)?;
    if got != id {
        return Err(fail("worker sequence"));
    }
    Ok(value)
}
// Keep API labels identical to the device UI; Encoding::name() uses different
// punctuation for Shift_JIS and lower-case spelling for gb18030.
fn codec(name: &str) -> Result<(&'static str, &'static encoding_rs::Encoding)> {
    match name.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => Ok(("UTF-8", encoding_rs::UTF_8)),
        "gbk" => Ok(("GBK", encoding_rs::GBK)),
        "gb18030" => Ok(("GB18030", encoding_rs::GB18030)),
        "big5" => Ok(("Big5", encoding_rs::BIG5)),
        "shift-jis" | "shift_jis" => Ok(("Shift-JIS", encoding_rs::SHIFT_JIS)),
        _ => Err(fail("unknown encoding")),
    }
}
fn scalar(v: Value) -> Result<serde_json::Value> {
    Ok(match v {
        Value::Boolean(b) => b.into(),
        Value::Integer(i) => i.into(),
        Value::Number(n) if n.is_finite() => n.into(),
        Value::String(s) if s.as_bytes().len() <= 65536 => s.to_str()?.to_string().into(),
        _ => return Err(fail("invalid result")),
    })
}
/// Only bounded plain records and dense arrays cross the protocol boundary. Never use
/// script-controlled identifiers as handles or serialize Lua functions/metatables.
fn to_json(
    value: Value,
    depth: u8,
    nodes: &mut usize,
    bytes: &mut usize,
) -> Result<serde_json::Value> {
    if depth > 10 || *nodes == 0 {
        return Err(fail("invalid_argument"));
    }
    *nodes -= 1;
    match value {
        Value::Table(t) => {
            let mut object = serde_json::Map::new();
            let mut array = std::collections::BTreeMap::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair?;
                let item = to_json(v, depth + 1, nodes, bytes)?;
                match k {
                    Value::String(s) if array.is_empty() && s.as_bytes().len() <= 128 => {
                        object.insert(s.to_str()?.to_string(), item);
                    }
                    Value::Integer(n) if object.is_empty() && (1..=4096).contains(&n) => {
                        array.insert(n, item);
                    }
                    _ => return Err(fail("invalid_argument")),
                }
            }
            if array.is_empty() {
                Ok(object.into())
            } else if array.last_key_value().map(|(k, _)| *k) == Some(array.len() as i64) {
                Ok(serde_json::Value::Array(array.into_values().collect()))
            } else {
                Err(fail("invalid_argument"))
            }
        }
        Value::String(ref s) => {
            *bytes = bytes
                .checked_sub(s.as_bytes().len())
                .ok_or_else(|| fail("invalid_argument"))?;
            Ok(s.to_str()?.to_string().into())
        }
        other => scalar(other),
    }
}
fn from_json(lua: &Lua, value: serde_json::Value, depth: u8) -> Result<Value> {
    use serde_json::Value as Json;
    if depth > 16 {
        return Err(fail("response_limit"));
    }
    Ok(match value {
        Json::Null => Value::Nil,
        Json::Bool(v) => Value::Boolean(v),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Integer(i)
            } else if n.is_f64() {
                Value::Number(n.as_f64().ok_or_else(|| fail("invalid response"))?)
            } else {
                return Err(fail("numeric range"));
            }
        }
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Object(obj) => {
            let t = lua.create_table()?;
            for (k, v) in obj {
                t.raw_set(k, from_json(lua, v, depth + 1)?)?;
            }
            Value::Table(t)
        }
        Json::Array(arr) => {
            let t = lua.create_table()?;
            for (i, v) in arr.into_iter().enumerate() {
                t.raw_set(i + 1, from_json(lua, v, depth + 1)?)?;
            }
            Value::Table(t)
        }
    })
}
fn descriptor(lua: &Lua, d: &Device) -> Result<Table> {
    let device = lua.create_table()?;
    device.set("id", d.id.clone())?;
    device.set("name", d.name.clone())?;
    device.set("transport", d.transport.clone())?;
    device.set("read", d.read)?;
    device.set("write", d.write)?;
    Ok(device)
}
fn execute(source: &str, opt: Options, seq: Rc<Cell<u64>>) -> Result<Report> {
    let lua = Lua::new_with(
        StdLib::MATH | StdLib::TABLE | StdLib::STRING | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(16 * 1024 * 1024)?;
    let started = Instant::now();
    let cpu = Rc::new(Cell::new(started));
    let clock = cpu.clone();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(10000),
        move |_, _| {
            if clock.get().elapsed() > Duration::from_millis(100) {
                return Err(fail("compute timeout"));
            }
            Ok(VmState::Continue)
        },
    )?;
    let env = lua.create_table()?;
    let globals = lua.globals();
    for name in [
        "assert", "error", "ipairs", "pairs", "next", "tonumber", "tostring", "type", "select",
        "math", "table", "string", "utf8", "_VERSION",
    ] {
        env.set(name, globals.get::<Value>(name)?)?;
    }
    // String methods share the native string metatable, so strip the real library too.
    let strings = globals.get::<Table>("string")?;
    for name in ["dump", "gmatch", "gsub", "match", "find", "format", "rep"] {
        strings.set(name, Value::Nil)?;
    }
    let api = lua.create_table()?;
    let devices = lua.create_table()?;
    for (i, d) in opt.devices.iter().enumerate() {
        devices.raw_set(i + 1, descriptor(&lua, d)?)?;
    }
    api.set("_aliases", lua.create_sequence_from(opt.connect_aliases)?)?;
    api.set(
        "_listen_aliases",
        lua.create_sequence_from(opt.listen_aliases)?,
    )?;
    let s = seq.clone();
    let clock = cpu.clone();
    api.set(
        "_connect",
        lua.create_function(move |lua, (alias, ms): (String, u64)| {
            let response = rpc(&s, Request::Connect(alias, ms))?;
            clock.set(Instant::now());
            match response {
                Response::Connected(d) => Ok((Some(descriptor(lua, &d)?), None)),
                Response::Error(code) => Ok((None, Some(code))),
                _ => Err(fail("invalid response")),
            }
        })?,
    )?;
    let s = seq.clone();
    let clock = cpu.clone();
    api.set(
        "_listener",
        lua.create_function(move |lua, (op, id, ms): (String, String, u64)| {
            let request = match op.as_str() {
                "listen" => Request::Listen(id, ms),
                "accept" => Request::Accept(id, ms),
                "close" => Request::CloseListener(id),
                _ => return Err(fail("unknown listener operation")),
            };
            let response = rpc(&s, request)?;
            clock.set(Instant::now());
            match response {
                Response::Listening(listener) => {
                    let info = lua.create_table()?;
                    info.raw_set("id", listener.id)?;
                    info.raw_set("local_addr", listener.local_addr)?;
                    Ok((Value::Table(info), None))
                }
                Response::Connected(d) => Ok((Value::Table(descriptor(lua, &d)?), None)),
                Response::Value(value) => Ok((from_json(lua, value, 0)?, None)),
                Response::Error(code) => Ok((Value::Nil, Some(code))),
                _ => Err(fail("invalid response")),
            }
        })?,
    )?;
    api.set("_devices", devices)?;
    api.set("_encoding", codec(&opt.encoding)?.0)?;
    api.set(
        "_canonical",
        lua.create_function(|_, name: String| Ok(codec(&name)?.0))?,
    )?;
    api.set("_safe", globals.get::<mlua::Function>("pcall")?)?;
    api.set("api_version", lua.create_function(|_, ()| Ok("1.3"))?)?;
    api.set(
        "param",
        lua.create_function(move |lua, key: String| {
            Ok(match opt.params.get(&key) {
                Some(serde_json::Value::Bool(v)) => Value::Boolean(*v),
                Some(serde_json::Value::String(v)) => Value::String(lua.create_string(v)?),
                Some(serde_json::Value::Number(v)) => {
                    if let Some(i) = v.as_i64() {
                        Value::Integer(i)
                    } else {
                        Value::Number(v.as_f64().ok_or_else(|| fail("invalid parameter"))?)
                    }
                }
                Some(serde_json::Value::Array(a)) => Value::String(
                    lua.create_string(
                        a.iter()
                            .map(|n| {
                                n.as_u64()
                                    .and_then(|v| u8::try_from(v).ok())
                                    .ok_or_else(|| fail("invalid byte"))
                            })
                            .collect::<Result<Vec<_>>>()?,
                    )?,
                ),
                _ => Value::Nil,
            })
        })?,
    )?;
    api.set(
        "now_ms",
        lua.create_function(move |_, ()| Ok(started.elapsed().as_millis() as u64))?,
    )?;
    let clock = cpu.clone();
    api.set(
        "sleep",
        lua.create_function(move |_, ms: u64| {
            if ms > 600000 {
                return Err(fail("sleep limit"));
            }
            std::thread::sleep(Duration::from_millis(ms));
            clock.set(Instant::now());
            Ok(())
        })?,
    )?;
    let s = seq.clone();
    let clock = cpu.clone();
    api.set(
        "_send",
        lua.create_function(move |_, (id, b): (String, mlua::String)| {
            if b.as_bytes().is_empty() || b.as_bytes().len() > 65536 {
                return Err(fail("write denied"));
            }
            let response = rpc(&s, Request::SendTo(id, b.as_bytes().to_vec()))?;
            clock.set(Instant::now());
            match response {
                Response::Sent(id) => Ok((Some(id), None)),
                Response::Error(code) => Ok((None, Some(code))),
                _ => Err(fail("invalid response")),
            }
        })?,
    )?;
    let s = seq.clone();
    let clock = cpu.clone();
    api.set(
        "_read",
        lua.create_function(move |lua, (id, n, ms): (String, usize, u64)| {
            if !(1..=65536).contains(&n) || ms > 600000 {
                return Err(fail("read denied"));
            }
            let response = rpc(&s, Request::ReadFrom(id, n, ms))?;
            clock.set(Instant::now());
            match response {
                Response::Data(bytes) => Ok((Some(lua.create_string(bytes)?), None)),
                Response::Error(code) => Ok((None, Some(code))),
                _ => Err(fail("invalid response")),
            }
        })?,
    )?;
    api.set(
        "_call",
        lua.create_function(move |lua, (id, op, params): (String, String, Value)| {
            let request = if op == "status" {
                Request::Status(id)
            } else if op == "close_device" {
                Request::CloseDevice(id)
            } else {
                let body = to_json(params, 0, &mut 4096, &mut (256 * 1024))?;
                match op.as_str() {
                    "next_message"
                    | "next_notification"
                    | "mqtt_publish"
                    | "serial_configure"
                    | "serial_dtr"
                    | "serial_rts"
                    | "serial_line_status"
                    | "ble_services"
                    | "ble_write"
                    | "ble_read"
                    | "ble_notify_start"
                    | "ble_notify_next"
                    | "ble_notify_stop"
                    | "mqtt_subscribe"
                    | "mqtt_unsubscribe"
                    | "modbus_read"
                    | "modbus_prepare_write"
                    | "modbus_write_status"
                    | "modbus_cancel_write"
                    | "simulator_start"
                    | "simulator_status"
                    | "simulator_page"
                    | "simulator_set_local"
                    | "simulator_stop"
                    | "udp_send"
                    | "udp_read" => Request::Transport(id, op, body),
                    _ => Request::Protocol(id, op, body),
                }
            };
            let response = rpc(&seq, request)?;
            cpu.set(Instant::now());
            match response {
                Response::Value(v) => Ok((from_json(lua, v, 0)?, None)),
                Response::Error(code) => Ok((Value::Nil, Some(code))),
                _ => Err(fail("invalid response")),
            }
        })?,
    )?;
    api.set(
        "_command",
        lua.create_function(move |lua, name: String| {
            lua.create_string(
                opt.commands
                    .get(&name)
                    .ok_or_else(|| fail("unknown command"))?,
            )
        })?,
    )?;
    api.set(
        "encode",
        lua.create_function(|lua, (text, enc): (String, String)| {
            let (b, _, err) = codec(&enc)?.1.encode(&text);
            if err {
                return Err(fail("invalid text"));
            }
            lua.create_string(b)
        })?,
    )?;
    api.set(
        "decode",
        lua.create_function(|_, (bytes, enc): (mlua::String, String)| {
            codec(&enc)?
                .1
                .decode_without_bom_handling_and_without_replacement(&bytes.as_bytes())
                .map(|s| s.into_owned())
                .ok_or_else(|| fail("invalid bytes"))
        })?,
    )?;
    api.set(
        "to_hex",
        lua.create_function(|_, bytes: mlua::String| {
            if bytes.as_bytes().len() > 65536 {
                return Err(fail("input limit"));
            }
            Ok(bytes
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<String>())
        })?,
    )?;
    api.set(
        "from_hex",
        lua.create_function(|lua, s: String| {
            if s.len() > 256 * 1024 {
                return Err(fail("hex limit"));
            }
            let digits = s
                .bytes()
                .filter(|c| !c.is_ascii_whitespace())
                .map(|c| (c as char).to_digit(16).ok_or_else(|| fail("invalid hex")))
                .collect::<Result<Vec<_>>>()?;
            if digits.len() % 2 != 0 {
                return Err(fail("odd hex"));
            }
            lua.create_string(
                digits
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| ((b[0] << 4) | b[1]) as u8)
                    .collect::<Vec<_>>(),
            )
        })?,
    )?;
    api.set(
        "checksum",
        lua.create_function(|_, (name, b): (String, mlua::String)| {
            let b = b.as_bytes();
            if b.len() > 65536 {
                return Err(fail("input limit"));
            }
            match name.as_str() {
                "SUM8" => Ok(b.iter().fold(0u8, |x, v| x.wrapping_add(*v)) as u16),
                "XOR" => Ok(b.iter().fold(0u8, |x, v| x ^ v) as u16),
                "CRC16/MODBUS" => Ok(b.iter().fold(0xffffu16, |x, &v| {
                    (0..8).fold(x ^ v as u16, |crc, _| {
                        if crc & 1 == 1 {
                            (crc >> 1) ^ 0xa001
                        } else {
                            crc >> 1
                        }
                    })
                })),
                _ => Err(fail("unsupported checksum")),
            }
        })?,
    )?;
    let report = Rc::new(RefCell::new(Report::default()));
    let quota = Rc::new(Cell::new(0usize));
    let sink = report.clone();
    let used = quota.clone();
    api.set(
        "result",
        lua.create_function(move |_, (k, v): (String, Value)| {
            let value = scalar(v)?;
            let size = used.get() + k.len() + value.to_string().len() + 8;
            if size > 256 * 1024 || k.len() > 128 {
                return Err(fail("output limit"));
            }
            used.set(size);
            sink.borrow_mut().results.insert(k, value);
            Ok(())
        })?,
    )?;
    let sink = report.clone();
    api.set(
        "log",
        lua.create_function(move |_, (level, value): (String, String)| {
            let size = quota.get() + level.len() + value.len() + 8;
            if size > 256 * 1024 {
                return Err(fail("output limit"));
            }
            quota.set(size);
            sink.borrow_mut().logs.push(format!("{level}: {value}"));
            Ok(())
        })?,
    )?;
    let finished = Rc::new(Cell::new(false));
    let flag = finished.clone();
    api.set(
        "_finish",
        lua.create_function(move |_, ()| -> Result<()> {
            flag.set(true);
            Err(fail("finished"))
        })?,
    )?;
    env.set("janus", api)?;
    lua.load(include_str!("api.lua"))
        .set_environment(env.clone())
        .exec()?;
    let f = lua
        .load(source)
        .set_name("script")
        .set_mode(ChunkMode::Text)
        .set_environment(env)
        .into_function()?;
    if !opt.check_only
        && let Err(e) = f.call::<()>(())
        && !finished.get()
    {
        return Err(e);
    }
    Ok(report.take())
}
