-- The public CRC-16/MODBUS check vector. No device access.
local bytes = janus.from_hex("31 32 33 34 35 36 37 38 39")
local crc = janus.checksum("CRC16/MODBUS", bytes)
janus.result("hex", janus.to_hex(bytes))
janus.result("crc", crc)
janus.finish(crc == 0x4B37)
