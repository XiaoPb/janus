-- One sealed host grant and one receive buffer per device for the entire run.
local j = janus
local connect, aliases, opened = j._connect, j._aliases, {}
local tcp_listener, tcp_aliases = j._listener, j._listen_aliases
j._connect, j._aliases, j._listener, j._listen_aliases = nil,nil,nil,nil
local grants, default_encoding, canonical = j._devices, j._encoding, j._canonical
local send, read, command, call, safe = j._send, j._read, j._command, j._call, j._safe
j._devices, j._encoding, j._canonical = nil, nil, nil
j._send, j._read, j._command, j._call, j._safe = nil, nil, nil, nil, nil
local encode, decode, from_hex, to_hex, now = j.encode, j.decode, j.from_hex, j.to_hex, j.now_ms
local ipairs, pairs, type, error, assert, min = ipairs, pairs, type, error, assert, math.min
local limit = 65536
local devices, states = {}, {}
local function snapshot(d)
    local g = d.grant
    return {id=g.id, name=g.name, transport=g.transport, encoding=d.encoding,
            read=g.read, write=g.write, status=d.closed and "closed" or "attached"}
end
local function consume(d, n)
    local out = d.buffer:sub(1,n)
    d.buffer = d.buffer:sub(n+1)
    d.base = d.base+n
    return out
end
local function fill(d, ms)
    if d.closed then return nil,"closed" end
    if not d.grant.read then return nil,"permission_denied" end
    if #d.buffer >= limit then return nil,"buffer_limit" end
    local b,code = read(d.grant.id,limit-#d.buffer,ms)
    if not b then return nil,code end
    if #b == 0 then return nil,"timeout" end
    d.buffer = d.buffer..b
    return true
end
local function fetch(d, deadline)
    local left = deadline-now()
    if left < 0 then return nil,"timeout" end
    return fill(d,left)
end
local function scan(d, patterns, start, after, maximum)
    for i=start,min(#d.buffer,maximum) do
        for k,p in ipairs(patterns) do
            if i-#p >= after-d.base and i>=#p and d.buffer:sub(i-#p+1,i)==p then
                return i,k
            end
        end
    end
end
local function matching(d, patterns, ms, maximum)
    if d.closed then return nil,"closed" end
    if not d.grant.read then return nil,"permission_denied" end
    assert(#patterns>=1 and maximum>=1 and maximum<=limit)
    for _,p in ipairs(patterns) do assert(type(p)=="string" and #p>0 and #p<=1024) end
    local deadline = now()+(ms or 1000)
    local start = 1
    while true do
        local i,k = scan(d,patterns,start,d.base,maximum)
        if i then return {bytes=consume(d,i),index=k,captures={}} end
        if #d.buffer >= maximum then return nil,"buffer_limit" end
        start = #d.buffer+1
        local ok,code = fetch(d,deadline)
        if not ok then return nil,code end
    end
end
local byte=string.byte
local function uuid(value)
    if type(value)~="string" or (#value~=32 and #value~=36) then return false end
    for i=1,#value do
        local n=byte(value,i)
        if #value==36 and (i==9 or i==14 or i==19 or i==24) then
            if n~=45 then return false end
        elseif not ((n>=48 and n<=57) or (n>=65 and n<=70) or (n>=97 and n<=102)) then
            return false
        end
    end
    return true
end
local function wrap(g,index,alias,owned_peer)
    local dev = {}
    local d = {grant=g, encoding=default_encoding, buffer="", base=0, closed=false}
    states[dev] = d
    function dev:info() return snapshot(d) end
    function dev:status()
        if d.closed then return nil,"closed" end
        local ok,code = call(g.id,"status",{})
        if not ok then return nil,code end
        return "attached"
    end
    function dev:close()
        if d.closed then return nil,"closed" end
        if alias or owned_peer then
            local ok,code=call(g.id,"close_device",{})
            if not ok then return nil,code end
            if alias then opened[alias]=nil end
        end
        d.closed = true
        d.buffer = ""
        return true
    end
    function dev:get_encoding() return d.encoding end
    function dev:set_encoding(enc)
        if d.closed then return nil,"closed" end
        local ok,name = safe(canonical,enc)
        if not ok then return nil,"encoding_error" end
        d.encoding = name
        return true
    end
    -- Typed profiles have no ordinary stream read/write grant. The host checks
    -- their separately frozen purpose on every call, including receive-only UDP.
    local function unsigned(v,max)
        return type(v)=="number" and v>=0 and v<=max and v%1==0
    end
    function dev:modbus_read(unit,fn,address,quantity,timeout_ms)
        if d.closed then return nil,"closed" end
        if g.transport~="modbus_tcp" and g.transport~="modbus_rtu" and g.transport~="modbus_tcp_write" and g.transport~="modbus_rtu_write" then return nil,"permission_denied" end
        if not unsigned(unit,255) or (unit<1 or unit>247 and not (unit==255 and (g.transport=="modbus_tcp" or g.transport=="modbus_tcp_write"))) or
           not unsigned(fn,4) or fn<1 or not unsigned(address,65535) or
           not unsigned(quantity,2000) or quantity<1 or quantity>(fn<=2 and 2000 or 125) or address+quantity>65536 then
            return nil,"invalid_argument"
        end
        if timeout_ms==nil then timeout_ms=1000 end
        if not unsigned(timeout_ms,60000) or timeout_ms<1 then return nil,"invalid_argument" end
        return call(g.id,"modbus_read",{unit=unit,["function"]=fn,address=address,quantity=quantity,timeout_ms=timeout_ms})
    end
    local function can_prepare()
        return not d.closed and (g.transport=="modbus_tcp_write" or g.transport=="modbus_rtu_write")
    end
    function dev:modbus_prepare_write(unit,fn,address,values,timeout_ms)
        if not can_prepare() then return nil,"permission_denied" end
        local limit=({[5]=1,[6]=1,[15]=1968,[16]=123})[fn]
        timeout_ms=timeout_ms or 1000
        if not limit or not unsigned(unit,255) or (unit<1 or unit>247 and not(unit==255 and g.transport=="modbus_tcp_write")) or
           not unsigned(address,65535) or not unsigned(timeout_ms,60000) or timeout_ms==0 or type(values)~="table" or
           #values<1 or #values>limit or address+#values>65536 then return nil,"invalid_argument" end
        for _,v in ipairs(values) do
            if fn==5 or fn==15 then if type(v)~="boolean" then return nil,"invalid_argument" end
            elseif not unsigned(v,65535) then return nil,"invalid_argument" end
        end
        return call(g.id,"modbus_prepare_write",{unit=unit,["function"]=fn,address=address,values=values,timeout_ms=timeout_ms})
    end
    function dev:modbus_write_status(ticket)
        if not can_prepare() then return nil,"permission_denied" end
        if not unsigned(ticket,9007199254740991) or ticket==0 then return nil,"invalid_argument" end
        return call(g.id,"modbus_write_status",{ticket=ticket})
    end
    function dev:modbus_cancel_write(ticket)
        if not can_prepare() then return nil,"permission_denied" end
        if not unsigned(ticket,9007199254740991) or ticket==0 then return nil,"invalid_argument" end
        return call(g.id,"modbus_cancel_write",{ticket=ticket})
    end
    function dev:udp_send(data,format)
        if d.closed then return nil,"closed" end
        if g.transport~="udp" then return nil,"permission_denied" end
        if type(data)~="string" then return nil,"invalid_argument" end
        format=format or "raw"
        if format=="hex" then
            local ok,decoded=safe(from_hex,data)
            if not ok then return nil,"invalid_argument" end
            data=decoded
        elseif format~="raw" then return nil,"invalid_argument" end
        if #data>65507 then return nil,"invalid_argument" end
        return call(g.id,"udp_send",{value_hex=to_hex(data)})
    end
    function dev:udp_read(timeout_ms)
        if d.closed then return nil,"closed" end
        if g.transport~="udp" then return nil,"permission_denied" end
        if timeout_ms==nil then timeout_ms=1000 end
        if not unsigned(timeout_ms,60000) then return nil,"invalid_argument" end
        local result,code=call(g.id,"udp_read",{timeout_ms=timeout_ms})
        if result==nil then return nil,code or "timeout" end
        return {source=result.source,bytes=from_hex(result.value_hex)}
    end
    function dev:send(b)
        if d.closed then return nil,"closed" end
        if not g.write then return nil,"permission_denied" end
        if type(b)~="string" or #b==0 or #b>limit then return nil,"invalid_argument" end
        return send(g.id,b)
    end
    local raw_send = dev.send
    function dev:send_hex(hex) return raw_send(dev,from_hex(hex)) end
    function dev:send_command(id)
        -- Command binding is validated against the launch target, never a sibling.
        if index~=1 then return nil,"permission_denied" end
        return raw_send(dev,command(id))
    end
    function dev:send_text(text,eol,enc)
        local ok,b = safe(encode,text,enc or d.encoding)
        if not ok then return nil,"encoding_error" end
        return raw_send(dev,b..(eol or ""))
    end
    function dev:read(n,ms)
        if d.closed then return nil,"closed" end
        if not g.read then return nil,"permission_denied" end
        assert(n>0 and n<=limit)
        local deadline = now()+(ms or 1000)
        while #d.buffer<n do
            local ok,code = fetch(d,deadline)
            if not ok then return nil,code end
        end
        return consume(d,n)
    end
    function dev:read_available()
        if d.closed then return nil,"closed" end
        if not g.read then return nil,"permission_denied" end
        if #d.buffer==0 then
            local ok,code = fill(d,0)
            if not ok and code~="timeout" then return nil,code end
        end
        return consume(d,#d.buffer)
    end
    function dev:clear_rx() consume(d,#d.buffer) end
    function dev:rx_cursor()
        -- Single nonblocking pull snapshots the pending host window without consuming it.
        local ok,code = fill(d,0)
        if not ok and code~="timeout" then return nil,code end
        return d.base+#d.buffer
    end
    function dev:expect_any(patterns,ms) return matching(d,patterns,ms,limit) end
    function dev:expect(mode,p,ms)
        assert(mode=="text" or mode=="hex")
        return matching(d,{mode=="hex" and from_hex(p) or p},ms,limit)
    end
    function dev:read_until(delimiter,opts)
        opts = opts or {}
        local hit,code = matching(d,{delimiter},opts.timeout_ms,opts.max_bytes or limit)
        if not hit then return nil,code end
        if opts.include_delimiter then return hit.bytes end
        return hit.bytes:sub(1,#hit.bytes-#delimiter)
    end
    local read_until = dev.read_until
    function dev:read_line(ms)
        return read_until(dev,"\n",{timeout_ms=ms,include_delimiter=true})
    end
    function dev:read_text(opts)
        opts = opts or {}
        local b,code = read_until(dev,opts.delimiter or "\n",opts)
        if not b then return nil,code end
        local ok,text = safe(decode,b,opts.encoding or d.encoding)
        if not ok then return nil,"encoding_error" end
        return text
    end
    local function packet(op,opts)
        if d.closed then return nil,"closed" end
        local result,code=call(g.id,op,{opts=opts or {}})
        if not result then return nil,code end
        result.bytes=from_hex(result.value_hex)
        result.value_hex=nil
        return result
    end
    local function publish(topic,body,opts)
        if d.closed then return nil,"closed" end
        if g.transport~="mqtt" then return nil,"unsupported" end
        if not g.write then return nil,"permission_denied" end
        local qos,retain=opts.qos,opts.retain
        if qos==nil then qos=0 end
        if retain==nil then retain=false end
        if type(topic)~="string" or #topic==0 or #topic>65535 or
           type(body)~="string" or #body>limit or
           (qos~=0 and qos~=1 and qos~=2) or type(retain)~="boolean" then
            return nil,"invalid_argument"
        end
        return call(g.id,"mqtt_publish",{body_hex=to_hex(body),opts={topic=topic,qos=qos,retain=retain}})
    end
    function dev:publish(topic,body,opts)
        opts=opts or {}
        for k in pairs(opts) do if k~="qos" and k~="retain" then return nil,"unsupported" end end
        return publish(topic,body,opts)
    end
    function dev:publish_text(topic,text,opts)
        opts=opts or {}
        for k in pairs(opts) do
            if k~="qos" and k~="retain" and k~="encoding" then return nil,"unsupported" end
        end
        local ok,b=safe(encode,text,opts.encoding or d.encoding)
        if not ok then return nil,"encoding_error" end
        return publish(topic,b,opts)
    end
    function dev:services()
        if d.closed then return nil,"closed" end
        if g.transport~="ble" then return nil,"unsupported" end
        if not g.read then return nil,"permission_denied" end
        return call(g.id,"ble_services",{})
    end
    function dev:read_char(path,opts)
        if d.closed then return nil,"closed" end
        if g.transport~="ble" then return nil,"unsupported" end
        if not alias or not g.read then return nil,"permission_denied" end
        if opts==nil then opts={} end
        if type(opts)~="table" or type(path)~="table" or
           not uuid(path.service_uuid) or not uuid(path.characteristic_uuid) then
            return nil,"invalid_argument"
        end
        for k in pairs(opts) do
            if k~="timeout_ms" then return nil,"invalid_argument" end
        end
        for k in pairs(path) do
            if k~="service_uuid" and k~="characteristic_uuid" then return nil,"invalid_argument" end
        end
        local timeout=opts.timeout_ms
        if timeout==nil then timeout=1000 end
        if math.type(timeout)~="integer" or timeout<1 or timeout>600000 then
            return nil,"invalid_argument"
        end
        local value,why=call(g.id,"ble_read",{path=path,opts={timeout_ms=timeout}})
        if not value then return nil,why end
        return from_hex(value.value_hex)
    end
    local function secondary_notify(op,path,opts)
        if d.closed then return nil,"closed" end
        if g.transport~="ble" then return nil,"unsupported" end
        if not alias or not g.read then return nil,"permission_denied" end
        if opts==nil then opts={} end
        if type(opts)~="table" or type(path)~="table" or
           not uuid(path.service_uuid) or not uuid(path.characteristic_uuid) then
            return nil,"invalid_argument"
        end
        for k in pairs(opts) do
            if k~="timeout_ms" then return nil,"invalid_argument" end
        end
        for k in pairs(path) do
            if k~="service_uuid" and k~="characteristic_uuid" then return nil,"invalid_argument" end
        end
        local timeout=opts.timeout_ms
        if timeout==nil then timeout=1000 end
        if math.type(timeout)~="integer" or timeout<1 or timeout>15000 then
            return nil,"invalid_argument"
        end
        local result,why=call(g.id,op,{path=path,opts={timeout_ms=timeout}})
        if result==nil then return nil,why end
        if op=="ble_notify_next" then return from_hex(result.value_hex) end
        return result
    end
    function dev:subscribe_notifications(path,opts) return secondary_notify("ble_notify_start",path,opts) end
    function dev:next_secondary_notification(path,opts) return secondary_notify("ble_notify_next",path,opts) end
    function dev:unsubscribe_notifications(path) return secondary_notify("ble_notify_stop",path) end
    function dev:write_char(path,bytes,opts)
        if d.closed then return nil,"closed" end
        if g.transport~="ble" then return nil,"unsupported" end
        if not g.write then return nil,"permission_denied" end
        if opts==nil then opts={} end
        if type(opts)~="table" or type(path)~="table" or
           not uuid(path.service_uuid) or not uuid(path.characteristic_uuid) or
           type(bytes)~="string" or #bytes==0 or #bytes>limit then
            return nil,"invalid_argument"
        end
        for k in pairs(opts) do if k~="mode" then return nil,"unsupported" end end
        for k in pairs(path) do
            if k~="service_uuid" and k~="characteristic_uuid" then return nil,"invalid_argument" end
        end
        local mode=opts.mode
        if mode~=nil and mode~="auto" and mode~="with_response" and mode~="without_response" then
            return nil,"unsupported" end
        return call(g.id,"ble_write",{path=path,body_hex=to_hex(bytes),mode=mode})
    end
    function dev:configure_serial(params)
        if d.closed then return nil,"closed" end
        if g.transport~="uart" then return nil,"unsupported" end
        if not alias or not g.write then return nil,"permission_denied" end
        if type(params)~="table" or type(params.baud_rate)~="number" or
           type(params.data_bits)~="number" or type(params.parity)~="string" or
           type(params.stop_bits)~="number" then
            return nil,"invalid_argument"
        end
        if params.flow_control~=nil and params.flow_control~="none" and params.flow_control~="xon_xoff" and params.flow_control~="rts_cts" then
            return nil,"invalid_argument"
        end
        for k in pairs(params) do
            if k~="baud_rate" and k~="data_bits" and k~="parity" and k~="stop_bits" and k~="flow_control" then
                return nil,"invalid_argument"
            end
        end
        return call(g.id,"serial_configure",params)
    end
    local function serial_line(op,level,read)
        if d.closed then return nil,"closed" end
        if g.transport~="uart" then return nil,"unsupported" end
        if not alias or not g.write or (read and not g.read) then return nil,"permission_denied" end
        if type(level)~="boolean" then return nil,"invalid_argument" end
        return call(g.id,op,{level=level})
    end
    function dev:set_dtr(level) return serial_line("serial_dtr",level,false) end
    function dev:set_rts(level) return serial_line("serial_rts",level,false) end
    function dev:serial_line_status() return serial_line("serial_line_status",false,true) end
    local function mqtt_subscription(op,topic,opts)
        if d.closed then return nil,"closed" end
        if g.transport~="mqtt" then return nil,"unsupported" end
        if not alias or not g.read then return nil,"permission_denied" end
        if opts==nil then opts={} end
        if type(topic)~="string" or #topic==0 or #topic>65535 or type(opts)~="table" then
            return nil,"invalid_argument"
        end
        local adding=op=="mqtt_subscribe"
        for k in pairs(opts) do
            if k~="timeout_ms" and (not adding or k~="qos") then return nil,"invalid_argument" end
        end
        local timeout=opts.timeout_ms
        if timeout==nil then timeout=1000 end
        if math.type(timeout)~="integer" or timeout<1 or timeout>600000 then
            return nil,"invalid_argument"
        end
        local params={topic=topic,timeout_ms=timeout}
        if adding then
            local qos=opts.qos
            if qos==nil then qos=0 end
            if qos~=0 and qos~=1 and qos~=2 then return nil,"invalid_argument" end
            params.qos=qos
        end
        local result,code=call(g.id,op,params)
        if result and not adding then consume(d,#d.buffer) end
        return result,code
    end
    function dev:subscribe(topic,opts) return mqtt_subscription("mqtt_subscribe",topic,opts) end
    function dev:unsubscribe(topic,opts) return mqtt_subscription("mqtt_unsubscribe",topic,opts) end
    function dev:next_message(opts) return packet("next_message",opts) end
    function dev:next_notification(opts) return packet("next_notification",opts) end
    function dev:next_frame(opts)
        if d.closed then return nil,"closed" end
        return call(g.id,"next_frame",{opts=opts or {}})
    end
    return dev
end
for i,g in ipairs(grants) do devices[i]=wrap(g,i) end
local primary = devices[1]
j.device = {}
function j.device.current() return primary end
function j.device.aliases()
    local copy={}
    for i,alias in ipairs(aliases) do copy[i]=alias end
    return copy
end
local function register_device(grant,alias,owned_peer)
    local index=#grants+1
    grants[index]=grant
    local dev=wrap(grant,index,alias,owned_peer)
    devices[index]=dev
    if alias then opened[alias]=dev end
    return dev
end
local function connect_device(alias,opts,transport)
    opts=opts or {}
    if type(alias)~="string" or #alias>128 or type(opts)~="table" then return nil,"invalid_argument" end
    if transport and alias:sub(1,#transport+1)~=transport..":" then
        return nil,"transport_mismatch"
    end
    for k in pairs(opts) do if k~="timeout_ms" then return nil,"invalid_argument" end end
    local ms=opts.timeout_ms or 5000
    if type(ms)~="number" or ms<1 or ms>600000 or ms%1~=0 then return nil,"invalid_argument" end
    if opened[alias] then
        if transport and states[opened[alias]].grant.transport~=transport then
            return nil,"transport_mismatch"
        end
        local ok,code=opened[alias]:status()
        if not ok then return nil,code end
        return opened[alias]
    end
    local grant,code=connect(alias,ms)
    if not grant then return nil,code end
    if transport and grant.transport~=transport then
        call(grant.id,"close_device",{})
        return nil,"transport_mismatch"
    end
    return register_device(grant,alias)
end
function j.device.connect(alias,opts) return connect_device(alias,opts) end
function j.context() return snapshot(states[primary]) end
function j.device.list(filter)
    local out = {}
    filter = filter or {}
    for _,dev in ipairs(devices) do
        local item,match = snapshot(states[dev]),not states[dev].closed
        for k,v in pairs(filter) do
            if k=="type" then k="transport" end
            if item[k]~=v then match=false end
        end
        if match then out[#out+1]=item end
    end
    return out
end
function j.device.find(selector)
    if type(selector)=="string" and opened[selector] then return opened[selector]:info() end
    if type(selector)=="string" then
        for _,g in ipairs(grants) do
            if g.id==selector then selector={id=selector};break end
        end
        if type(selector)=="string" then selector={name=selector} end
    end
    if type(selector)~="table" then return nil,"invalid_argument" end
    local found = j.device.list(selector)
    if #found==0 then return nil,"not_found" end
    if #found>1 then return nil,"ambiguous" end
    return found[1]
end
function j.device.attach(ref)
    if type(ref)=="table" and ref.id then ref={id=ref.id} end
    local found,code = j.device.find(ref)
    if not found then return nil,code end
    for i,g in ipairs(grants) do
        if g.id==found.id then
            local dev = devices[i]
            local ok,err = dev:status()
            if not ok then return nil,err end
            return dev
        end
    end
    return nil,"not_found"
end

-- Typed names reuse the audited alias open path; none can create a new target.
local function typed_connect(transport)
    return function(alias,opts) return connect_device(alias,opts,transport) end
end
local list_devices = j.device.list
j.serial={list=function() return list_devices({transport="uart"}) end, open=typed_connect("uart")}
j.ble={connect=typed_connect("ble")}
j.tcp={connect=typed_connect("tcp")}
j.modbus={connect=function(alias,opts)
    if type(alias)~="string" then return nil,"invalid_argument" end
    if alias:sub(1,17)=="modbus_tcp_write:" then return connect_device(alias,opts,"modbus_tcp_write") end
    if alias:sub(1,17)=="modbus_rtu_write:" then return connect_device(alias,opts,"modbus_rtu_write") end
    if alias:sub(1,11)=="modbus_tcp:" then return connect_device(alias,opts,"modbus_tcp") end
    if alias:sub(1,11)=="modbus_rtu:" then return connect_device(alias,opts,"modbus_rtu") end
    return nil,"transport_mismatch"
end}
j.modbus.simulator={
    start=function(unit,size) return call("modbus_simulator","simulator_start",{unit=unit or 1,size=size or 256}) end,
    status=function() return call("modbus_simulator","simulator_status",{}) end,
    page=function(table,address,count) return call("modbus_simulator","simulator_page",{table=table,address=address,count=count}) end,
    set_local=function(table,address,value) return call("modbus_simulator","simulator_set_local",{table=table,address=address,value=value}) end,
    stop=function() return call("modbus_simulator","simulator_stop",{}) end
}
j.udp={open=typed_connect("udp")}
-- Listener handles own a distinct scope, and accepted peers are ordinary TCP
-- devices whose authorizations were selected with the listener profile.
local listeners={}
function j.tcp.listen_aliases()
    local copy={}
    for i,alias in ipairs(tcp_aliases) do copy[i]=alias end
    return copy
end
local function listener_timeout(opts,default)
    if opts==nil then return default end
    if type(opts)~="table" then return nil end
    for k in pairs(opts) do if k~="timeout_ms" then return nil end end
    local ms=opts.timeout_ms
    if ms==nil then return default end
    if type(ms)~="number" or ms<1 or ms>600000 or ms%1~=0 then return nil end
    return ms
end
function j.tcp.listen(alias,opts)
    local ms=listener_timeout(opts,5000)
    if type(alias)~="string" or #alias>128 or #alias<8 or alias:sub(1,7)~="listen:" or not ms then
        return nil,"invalid_argument"
    end
    if listeners[alias] then return listeners[alias] end
    local grant,err=tcp_listener("listen",alias,ms)
    if not grant then return nil,err end
    local handle,peers,closed={},{},false
    function handle:local_addr()
        if closed then return nil,"closed" end
        return grant.local_addr
    end
    function handle:accept(opts)
        if closed then return nil,"closed" end
        local wait=listener_timeout(opts,1000)
        if not wait then return nil,"invalid_argument" end
        local device,why=tcp_listener("accept",grant.id,wait)
        if not device then return nil,why end
        local dev=register_device(device,nil,true)
        peers[#peers+1]=dev
        return dev
    end
    function handle:close()
        if closed then return nil,"closed" end
        local ok,why=tcp_listener("close",grant.id,0)
        if not ok then return nil,why end
        for _,dev in ipairs(peers) do
            local d=states[dev]
            d.closed=true
            d.buffer=""
        end
        closed=true
        listeners[alias]=nil
        return true
    end
    listeners[alias]=handle
    return handle
end
j.mqtt={connect=typed_connect("mqtt")}

-- All receive windows persist independently. A non-winning case may have pending bytes
-- in its local window, but only the selected case advances its consumption cursor.
function j.wait_any(cases,ms)
    assert(#cases>0 and #cases<=64)
    local pending, readers, seen = {},{},{}
    for i,c in ipairs(cases) do
        local d = states[c.device]
        if not d then return nil,"not_found" end
        if d.closed then return nil,"closed" end
        if not d.grant.read then return nil,"permission_denied" end
        assert(c.mode==nil or c.mode=="text" or c.mode=="hex")
        local p = c.mode=="hex" and from_hex(c.pattern) or c.pattern
        assert(type(p)=="string" and #p>0 and #p<=1024)
        pending[i] = {d=d, pattern={p}, start=1, after=c.after or d.base}
        if not seen[d] then readers[#readers+1]=d;seen[d]=true end
    end
    local deadline = now()+(ms or 1000)
    local turn = 1
    while true do
        for i,c in ipairs(pending) do
            local n = scan(c.d,c.pattern,c.start,c.after,limit)
            if n then return {index=i,device=cases[i].device,bytes=consume(c.d,n)} end
            c.start = #c.d.buffer+1
        end
        local progress = false
        for _,d in ipairs(readers) do
            local ok,code = fill(d,0)
            if ok then progress=true
            elseif code~="timeout" then return nil,code end
        end
        if progress and now()>deadline then
            -- Scan the last window once even when the caller requested a zero-time poll.
            for i,c in ipairs(pending) do
                local n = scan(c.d,c.pattern,c.start,c.after,limit)
                if n then return {index=i,device=cases[i].device,bytes=consume(c.d,n)} end
            end
            return nil,"timeout"
        elseif not progress then
            local left = deadline-now()
            if left<=0 then return nil,"timeout" end
            local ok,code = fill(readers[turn],min(left,10))
            if not ok and code~="timeout" then return nil,code end
            turn = turn % #readers + 1
        end
    end
end

-- Script-facing protocol references are opaque. Only the host can resolve a handle
-- to a session and a live parser, or serialize a device command.
j.protocol = {}
local function protocol(dev,op,args)
    local d = states[dev or primary]
    if not d then return nil,"not_found" end
    if d.closed then return nil,"closed" end
    return call(d.grant.id,op,args)
end
local function bind(dev,op,args)
    local ref,code = protocol(dev,op,args)
    if not ref then return nil,code end
    local p,closed = {protocol_id=ref.protocol_id},false
    local function run(action,params)
        if closed then return nil,"closed" end
        params.handle = ref.handle
        return protocol(dev,action,params)
    end
    function p:schema() return run("schema",{}) end
    function p:commands(filter) return run("commands",{opts=filter or {}}) end
    function p:configure(opts) return run("configure",{opts=opts}) end
    function p:send(id,fields,opts)
        return run("send",{command_id=id,args=fields or {},opts=opts or {}})
    end
    function p:request(id,fields,opts)
        return run("request",{command_id=id,args=fields or {},opts=opts or {}})
    end
    function p:send_frame(frame,opts) return run("send_frame",{frame=frame,opts=opts or {}}) end
    function p:next_frame(opts) return run("next_frame",{opts=opts or {}}) end
    function p:close()
        local ok,err = run("close",{})
        if ok then closed=true end
        return ok,err
    end
    return p
end
function j.protocol.list(filter) return protocol(primary,"list",{opts=filter or {}}) end
function j.protocol.current(dev) return bind(dev or primary,"current",{}) end
function j.protocol.bind(dev,id,opts) return bind(dev,"bind",{protocol_id=id,opts=opts or {}}) end

-- Legacy functions continue to raise for denied capabilities. Timeouts remain a pair.
local function forward(f)
    return function(...)
        local value,code = f(primary,...)
        if value~=nil then return value end
        if code=="timeout" or code=="buffer_limit" then return nil,"timeout" end
        if code~=nil then error(code) end
    end
end
for _,op in ipairs({"send","send_hex","send_command","send_text","read","read_line",
    "read_available","clear_rx","expect_any","expect"}) do j[op]=forward(primary[op]) end
function j.verify_checksum(kind,b,v) return j.checksum(kind,b)==v end
function j.finish(ok,code)
    j.result("ok",ok)
    if code~=nil then j.result("code",code) end
    j._finish()
end
