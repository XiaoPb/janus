# TCP / UDP network connections

## Open and use

On **TCP → New connection**, choose a mode on the left, configure it on the right, and manage existing connections and listeners at the bottom. Raw TCP and RFC 2217 are separate modes; neither silently falls back to the other.

1. **Client:** Enter the remote DNS name or IP and port. A successful connection opens a terminal tab. Select a successful history entry to fill a draft, not to connect immediately. Use the bottom list to return to a session.
2. **Server:** Enter a specific IP already assigned to the host and a listening port. `127.0.0.1` allows only this machine. Port `0` lets the OS allocate a port; use the resulting address from the list. A listener opens a server tab.
3. **Accepted client:** Each new peer appears in the server tab without opening a terminal automatically. Select a peer address to open its bidirectional terminal. Sending targets that peer, not a broadcast to all clients.
4. **Open** in the bottom list returns to the existing server tab. Stopping a listener or closing its corresponding tab ends that listener and its accepted clients, without disturbing other listeners or outbound clients.

Successful endpoints can be reused. The list distinguishes the transport and actual address; the same port on another IP is not the same listener. An accepted peer's ephemeral port can change and is not a stable automation identity.

![TCP connection manager](../images/tcp-connect.jpg)

*Choose client or server, enter the endpoint, then connect or listen.*

## Loopback exercise and byte boundaries

1. Start a raw TCP server on `127.0.0.1:0`. If the actual port displayed is `49152`, connect the client to `127.0.0.1:49152` (substitute the actual number).
2. In the server tab, open the accepted peer terminal. Send `PING` from the outbound client and confirm the received text on the accepted terminal; then reply from the accepted terminal.
3. For binary data, use HEX on both sides. TCP is a byte stream: one send can split across reads, and many sends can coalesce. A raw read block is not a message. Delimit with LF, a length field, or another parser-defined frame that both sides agree on.
4. If the server does not reply, check whether it waits for a line ending. A raw TCP client does not inherit an old UART LF default. Add the framing required by the peer instead of relying on a serial preference.

![TCP client and server screen](../images/tcp.jpg)

*TCP local loopback session: the server returns PONG, echoed text, and periodic messages; check the endpoint and counters below.*


## UDP datagrams

Choose **UDP** in the existing **TCP / UDP → New connection** page. There is no separate device manager. A successful bind means that the local socket is open, not that a peer is online or has acknowledged any data.

1. Enter a numeric IP and port for the local bind, such as `127.0.0.1:0`. Port zero asks the OS to allocate an address; the device tab shows the actual endpoint. For IPv6 use brackets, for example `[::1]:0`. The default is loopback. Bind a LAN or wildcard address only when needed; consider the resulting network exposure and firewall. An IPv6 wildcard can receive IPv4-mapped sources depending on OS dual-stack behavior; use a concrete address to restrict the bind.
2. **Fixed peer** requires an explicit numeric unicast endpoint in the same address family and accepts only its datagrams. **Multi-source listener** accepts datagrams to this local port from multiple sources. Its send target can be blank (receive-only) or one explicit fixed unicast peer. A newly observed sender never changes the configured transmit destination.
3. Bind to open a device tab in the existing network module. The traffic log shows the actual source/destination, and counters distinguish packets and bytes in each direction. Ordinary text/HEX sending adds no terminator by default; an explicitly selected terminator is included. Use **Send empty datagram** for a genuine zero-length packet; normal blank input does not send one.
4. Each UDP message keeps its own datagram boundary. UDP does not guarantee delivery, ordering, or uniqueness. A successful send means local socket acceptance, not peer acknowledgment. The conservative send cap is 65,507 bytes after encoding and an optional terminator; this is neither the path MTU nor a guarantee that the OS or route accepts that size. A native message-too-long error is reported as a failed send, never counted as successful TX, and Janus does not split or retry it; reduce the application datagram explicitly. Prefer smaller datagrams to avoid IP fragmentation. Counters describe application-observed data, not unknown network/kernel losses.
5. Record to JCAP to retain peer address, datagram boundary, and zero-length payloads; legacy DAT/LOG stream recording is not offered for UDP. Offline replay and CSV/JSON exports never transmit to devices.
6. UDP initially supports local interaction and passive text, JSON, delimiter, regex, Wave Text/Regex, JustFloat and Wave Binary parsing. A parser completes each datagram independently; listener fields are qualified by source to keep peer curves separate. Broadcast, multicast, DNS destinations, repeat/auto-reply/command sequences and GH/RPC request transactions are unavailable for UDP. Explicit, default-off MCP/Lua grants can create dedicated datagram sessions without taking over existing connections; see [MCP tools](mcp-tools.en.md) and [Lua APIs](../../guides/lua/en/api.md). Existing TCP/RFC, MQTT and agent permissions are unchanged.

Successful UDP bind drafts are stored separately from TCP/MQTT history. Choosing a history entry fills a draft, not an automatic reconnection; an originally requested port zero remains zero. If the legacy connection history is damaged, the app preserves the original file and suspends history saves without preventing new connections. The earlier illustrations show the existing TCP workflows.

## Things to know

- **Connection refused:** Verify the server host, actual port, and listener state. A listener on `127.0.0.1` is not accessible to another host.
- **Cannot listen (TCP):** Use an explicit unicast local address, not a wildcard, multicast, or broadcast address. Check status and notification for failures such as address or port conflicts. Test loopback with port zero to isolate conflicts.
- **Connection but no data, or a partial message:** Verify direction, transmit activity, framing, and encoding. A new connection starts a new stream; do not rely on any partial frame from the old connection.
- Raw TCP terminal traffic is not itself TLS-protected. Use an appropriate local or controlled test network.
