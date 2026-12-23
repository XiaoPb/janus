# UDP 单播通信 / Unicast UDP

## 契约 / Contract

- Existing TCP / UDP navigation, separate typed UDP device tabs. Numeric IPv4/IPv6 bind; port zero is assigned by the OS. Multi-source listener (optional explicitly fixed send peer) or fixed remote source filter. No implicit peer selection, broadcast, multicast, or DNS targets. IPv6 wildcard dual-stack behavior follows the OS; bind a concrete address when source restriction is required.
- UDP is connectionless. UI reports the local bind and actual source/target, packet and payload byte totals. Send completion means a local socket operation, never remote acknowledgment. Zero-byte datagrams are valid; UI offers explicit empty send. TX cap 65,507 bytes; the receive buffer covers complete ordinary UDP datagrams. The limit is a protocol/application ceiling, not a path MTU or a guarantee of OS socket-buffer admission. A native message-too-long error produces one failed send (no successful TX count, application-level splitting, or automatic retry).
- Same bounded per-session FIFO, command admission, and wakeup path as other transports; no UDP-layer retry or reliability assumption. RX may be lost in the network or OS, including if a stalled dispatcher causes kernel queue overflow; these unknown losses are not fabricated from app counters.
- Passive protocols finalize at every datagram end; listener fields are qualified by source; binary does not receive artificial newline. Raw JCAP capture is the provenance-preserving path (transport tag 7, boundary 3, route 4, numeric address + port, IPv6 flowinfo/scope_id). Old tags stay unchanged; old readers reject unknown UDP tags instead of silently interpreting as TCP. No live transmit from replay.
- UDP histories and protocol drafts use independent versioned files; old TCP/MQTT history has its existing strict format. Corrupt legacy history fails closed for history loading/saving (preserving the file), not connection establishment. Current scope explicitly excludes UDP automatic repeat, sequence, reply, Lua and MCP. Old TCP, MQTT, RFC2217, RTT and UART permissions cannot be reused for UDP.

官方参考 / Primary reference: [RFC 8085 UDP Usage Guidelines](https://www.rfc-editor.org/rfc/rfc8085.html).

## 验证 / Verification

- Independent real loopback: IPv4 multi-source with zero and binary data; fixed peer source filter; listener with explicit fixed TX; wrong route/retain/oversize rejected; close and rebind; available IPv6 loopback and 65,507-byte message; 1,000 sequential numbered datagrams in a controlled request/response fixture.
- Actual AppService loopback: per-datagram passive wave rows, distinct peer fields, no legacy agent identity, fixed TX unaffected by a new peer, JCAP exact once empty/binary capture and route identity.
- JCAP round-trip and export: exact old tags, IPv4/IPv6 scope/flowinfo, empty payload, invalid family/metadata/truncated record rejection and source identity. No real external network or hardware qualification.

- Windows Release workspace: 1,714 passed, 0 failed, 63 ignored across 64 targets. The production GPUI renderer opened a real UDP session from the existing TCP / UDP page, rendered actual binary/empty packets from two local peers in English and Chinese, and sent an empty datagram to the configured peer. This was an isolated programmatic GPUI window, not a manual native desktop acceptance or external network/hardware trial.

- v0.6.0 original macOS tag build: an independent standard-library IPv6 loopback peer failed before Janus RX with Darwin errno 40 (EMSGSIZE). The v0.6.1 fixture keeps the 65,507-byte test on Windows/Linux and whenever the macOS socket accepts it. Only a real macOS EMSGSIZE requires an explicit Janus SendFailed with zero successful TX accounting and a complete 8,192-byte round trip; every other error remains a failure. [Apple native error definition](https://developer.apple.com/documentation/system/errno/messagetoolong) and [XNU UDP socket reservation defaults](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/netinet/udp_usrreq.c) explain possible limits, not a fixed runtime threshold. No system-wide changes are made.
