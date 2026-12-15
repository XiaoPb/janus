local j = janus
local read, command, buffer = j._read, j._command, ""
j._read, j._command = nil, nil
function j.send_hex(s) return j.send(j.from_hex(s)) end
function j.send_command(id) return j.send(command(id)) end
function j.send_text(s,eol) return j.send(j.encode(s,j.context().encoding)..(eol or "")) end
function j.verify_checksum(kind,b,v) return j.checksum(kind,b)==v end
function j.clear_rx() buffer="" end
local function consume(n)
 local out=buffer:sub(1,n)
 buffer=buffer:sub(n+1)
 return out
end
local function fill(deadline)
 local left=deadline-j.now_ms()
 if left<0 or #buffer>=65536 then return false end
 local b=read(65536-#buffer,left)
 buffer=buffer..b
 return #b>0
end
function j.read(n,ms)
 assert(n>0 and n<=65536)
 local deadline=j.now_ms()+(ms or 1000)
 while #buffer<n do if not fill(deadline) then return nil,"timeout" end end
 return consume(n)
end
function j.read_available() if #buffer==0 then buffer=read(65536,0) end return consume(#buffer) end
function j.expect_any(patterns,ms)
 local deadline=j.now_ms()+(ms or 1000)
 local start=1
 repeat
  for i=start,#buffer do
   for k,p in ipairs(patterns) do
    assert(#p>0 and #p<=1024)
    if i>=#p and buffer:sub(i-#p+1,i)==p then return {bytes=consume(i),index=k,captures={}} end
   end
  end
  start=#buffer+1
 until not fill(deadline)
 return nil,"timeout"
end
function j.expect(mode,p,ms)
 assert(mode=="text" or mode=="hex")
 return j.expect_any({mode=="hex" and j.from_hex(p) or p},ms)
end
function j.read_line(ms)
 local r=j.expect("text","\n",ms)
 if r then return r.bytes end
 return nil,"timeout"
end
function j.finish(ok,code) j.result("ok",ok); if code~=nil then j.result("code",code) end; j._finish() end
