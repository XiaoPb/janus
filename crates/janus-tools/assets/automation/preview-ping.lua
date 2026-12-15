-- Preview input: PING (no device transmission).
local greeting = janus.read_available()
local matched = greeting == "PING" or greeting == "PING\n" or greeting == "PING\r\n"
janus.result("request", greeting)
if matched then janus.result("reply", "PONG") end
janus.finish(matched, matched and "matched" or "enter PING as preview input")
