-- Optional Preview parameters (one per line): count:int=4, name=Janus.
local name = janus.param("name") or "Janus"
local count = janus.param("count") or 3
assert(type(name) == "string" and math.type(count) == "integer" and count >= 0)
janus.result("name", name)
janus.result("double_count", count * 2)
