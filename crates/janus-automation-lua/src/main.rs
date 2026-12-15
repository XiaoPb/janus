use janus_automation_lua::{Options, Report, Request, Response, get, put};
use mlua::{
    ChunkMode, Error, HookTriggers, Lua, LuaOptions, Result, StdLib, Table, Value, VmState,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};
fn main() {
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
    match value {
        Response::Error(e) => Err(fail(e)),
        v => Ok(v),
    }
}
fn encoding(name: &str) -> Result<&'static encoding_rs::Encoding> {
    match name.to_ascii_lowercase().as_str() {
        "utf-8" => Ok(encoding_rs::UTF_8),
        "gbk" => Ok(encoding_rs::GBK),
        "gb18030" => Ok(encoding_rs::GB18030),
        "big5" => Ok(encoding_rs::BIG5),
        "shift-jis" => Ok(encoding_rs::SHIFT_JIS),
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
    let ctx = lua.create_table()?;
    ctx.set("read", opt.read)?;
    ctx.set("write", opt.write)?;
    ctx.set("encoding", opt.encoding)?;
    ctx.set("transport", opt.transport)?;
    api.set(
        "context",
        lua.create_function(move |_, ()| Ok(ctx.clone()))?,
    )?;
    api.set("api_version", lua.create_function(|_, ()| Ok("1.0"))?)?;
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
        "send",
        lua.create_function(move |_, b: mlua::String| {
            if !opt.write || b.as_bytes().is_empty() || b.as_bytes().len() > 65536 {
                return Err(fail("write denied"));
            }
            let Response::Sent(id) = rpc(&s, Request::Send(b.as_bytes().to_vec()))? else {
                return Err(fail("invalid response"));
            };
            clock.set(Instant::now());
            Ok(id)
        })?,
    )?;
    api.set(
        "_read",
        lua.create_function(move |lua, (n, ms): (usize, u64)| {
            if !opt.read || !(1..=65536).contains(&n) || ms > 600000 {
                return Err(fail("read denied"));
            }
            let Response::Data(bytes) = rpc(&seq, Request::Read(n, ms))? else {
                return Err(fail("invalid response"));
            };
            cpu.set(Instant::now());
            lua.create_string(bytes)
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
            let (b, _, err) = encoding(&enc)?.encode(&text);
            if err {
                return Err(fail("invalid text"));
            }
            lua.create_string(b)
        })?,
    )?;
    api.set(
        "decode",
        lua.create_function(|_, (bytes, enc): (mlua::String, String)| {
            encoding(&enc)?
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
