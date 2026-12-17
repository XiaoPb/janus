-- Grant one saved TCP listener in Janus; select an address you control.
-- Parameters after review: run_live:bool=true, listener=<exact listen: alias>.
-- This binds the approved listener, accepts one client, and closes it. No TX.
local j = janus
if j.context().transport == "preview" or j.param("run_live") ~= true then
    j.finish(true, "not_armed")
end
local alias = assert(j.param("listener"), "listener")
local granted = false
for _, name in ipairs(j.tcp.listen_aliases()) do
    if name == alias then granted = true end
end
if not granted then j.finish(false, "listener_not_granted") end
local listener, why = j.tcp.listen(alias)
if not listener then j.finish(false, why) end
local peer, accept_error = listener:accept({timeout_ms=2000})
if not peer then
    listener:close()
    j.finish(false, accept_error)
end
j.result("accepted_transport", peer:info().transport)
assert(listener:close())
j.finish(true, "accepted_one")
