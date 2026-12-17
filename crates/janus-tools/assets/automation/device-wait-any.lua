-- Connect two devices in Janus and grant Read on both. No data is sent.
-- Parameters after review: run_live:bool=true, first=<device name or ID>,
-- second=<different device name or ID>, marker=<literal bytes in UTF-8 text>.
local j = janus
if j.context().transport == "preview" or j.param("run_live") ~= true then
    j.finish(true, "not_armed")
end
local first = assert(j.device.attach(assert(j.param("first"), "first")))
local second = assert(j.device.attach(assert(j.param("second"), "second")))
assert(first ~= second, "choose two different devices")
local marker = assert(j.param("marker"), "marker")
assert(type(marker) == "string" and #marker > 0 and #marker <= 1024, "marker length")
local hit, why = j.wait_any({
    {device=first, mode="text", pattern=marker},
    {device=second, mode="text", pattern=marker},
}, 2000)
if not hit then j.finish(false, why) end
j.result("matched_device_index", hit.index)
j.result("received_bytes", #hit.bytes)
j.finish(true, "matching_input")
