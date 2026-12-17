-- Run in Preview; no input samples, parameters, or devices required.
-- The GBK result is checked against the same raw bytes used in worker tests.
local j = janus
local utf8 = j.encode("一", "UTF-8")
local gbk = j.encode("一", "GBK")
assert(j.to_hex(utf8) == "E4B880")
assert(j.to_hex(gbk) == "D2BB")
assert(j.decode(gbk, "GBK") == "一")
j.result("utf8_hex", j.to_hex(utf8))
j.result("gbk_hex", j.to_hex(gbk))
j.finish(true, "encoding_roundtrip")
