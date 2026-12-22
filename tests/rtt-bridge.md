# RTT P0 bridge smoke check

Opt-in diagnostic for the default RTT channel 0 on an **already running** SEGGER J-Link session. It uses a numeric local TCP endpoint only (IPv4 loopback by default, port 19021), does not enumerate probes, and does not start the debugger or change drivers. It does not send a Telnet negotiation or a channel configuration string. Do not run it concurrently with another RTT reader for the same channel.

```sh
# Only after explicitly starting the intended local J-Link session:
python tests/rtt_bridge.py --bytes 32 --timeout 8
# Only for firmware whose RTT Down channel is expecting these exact bytes:
python tests/rtt_bridge.py --bytes 16 --send-hex "00 ff 0d"
# No hardware needed; tests allocate their own ephemeral loopback listener:
python -m unittest discover -s tests -p test_rtt_bridge.py
```

Output is hexadecimal to preserve binary bytes; output lines reflect TCP read chunks, not RTT messages. Exit 0 means the requested count was read, 1 is an I/O or timeout error, and 2 with an early EOF message means the peer closed before the requested count. Each invocation opens a fresh socket; no automatic retry or payload replay. Successful socket writes are not firmware acknowledgements.

Verified by a controlled loopback fixture, not a J-Link or target verification. Native USB, channel enumeration, nonzero channels, and Janus device-tab integration are outside this increment.

Reference: [SEGGER RTT](https://kb.segger.com/RTT).
