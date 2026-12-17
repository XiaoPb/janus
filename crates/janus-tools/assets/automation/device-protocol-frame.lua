-- Connect and grant Read on a device emitting UTF-8 rows such as 12,34<LF>.
-- Parameters after review: run_live:bool=true, device=<device name or ID>.
-- The parser is private to the script; the visible UI binding is unchanged. No TX.
local j = janus
if j.context().transport == "preview" or j.param("run_live") ~= true then
    j.finish(true, "not_armed")
end
local dev = assert(j.device.attach(assert(j.param("device"), "device")))
local parser = assert(j.protocol.bind(dev, "line-delimited", {
    pattern=",", mapping="1:x,2:y",
}))
local frame, why = parser:next_frame({timeout_ms=2000})
if not frame then j.finish(false, why) end
assert(frame.fields[1][1] == "x" and frame.fields[2][1] == "y", "missing CSV columns")
j.result("x", frame.fields[1][2])
j.result("y", frame.fields[2][2])
assert(parser:close())
j.finish(true, "parsed_frame")
