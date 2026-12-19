# TCP client and server

## Open and use

On **TCP → New connection**, choose a mode on the left, configure it on the right, and manage existing connections and listeners at the bottom. Raw TCP and RFC 2217 are separate modes; neither silently falls back to the other.

1. **Client:** Enter the remote DNS name or IP and port. A successful connection opens a terminal tab. Select a successful history entry to fill a draft, not to connect immediately. Use the bottom list to return to a session.
2. **Server:** Enter a specific IP already assigned to the host and a listening port. `127.0.0.1` allows only this machine. Port `0` lets the OS allocate a port; use the resulting address from the list. A listener opens a server tab.
3. **Accepted client:** Each new peer appears in the server tab without opening a terminal automatically. Select a peer address to open its bidirectional terminal. Sending targets that peer, not a broadcast to all clients.
4. **Open** in the bottom list returns to the existing server tab. Stopping a listener or closing its corresponding tab ends that listener and its accepted clients, without disturbing other listeners or outbound clients.

Successful endpoints can be reused. The list distinguishes the transport and actual address; the same port on another IP is not the same listener. An accepted peer's ephemeral port can change and is not a stable automation identity.

**J-Link RTT bridge:** Start an RTT-enabled debug session in your local IDE or J-Link tool. In **TCP → TCP client**, select **Connect RTT**. Janus opens an RTT tab for default channel 0 at `127.0.0.1:19021`. Text and HEX use the same byte stream; you do not need to send anything to view logs. Closing the RTT tab does not stop the IDE's debug session. Do not run a second RTT reader on the same channel.

## Loopback exercise and byte boundaries

1. Start a raw TCP server on `127.0.0.1:0`. If the actual port displayed is `49152`, connect the client to `127.0.0.1:49152` (substitute the actual number).
2. In the server tab, open the accepted peer terminal. Send `PING` from the outbound client and confirm the received text on the accepted terminal; then reply from the accepted terminal.
3. For binary data, use HEX on both sides. TCP is a byte stream: one send can split across reads, and many sends can coalesce. A raw read block is not a message. Delimit with LF, a length field, or another parser-defined frame that both sides agree on.
4. If the server does not reply, check whether it waits for a line ending. A raw TCP client does not inherit an old UART LF default. Add the framing required by the peer instead of relying on a serial preference.

## Things to know

- **Connection refused:** Verify the server host, actual port, and listener state. A listener on `127.0.0.1` is not accessible to another host.
- **Cannot listen:** Use an explicit unicast local address, not a wildcard, multicast, or broadcast address. Check status and notification for failures such as address or port conflicts. Test loopback with port zero to isolate conflicts.
- **Connection but no data, or a partial message:** Verify direction, transmit activity, framing, and encoding. A new connection starts a new stream; do not rely on any partial frame from the old connection.
- Raw TCP terminal traffic is not itself TLS-protected. Use an appropriate local or controlled test network.

![TCP client and server screen](../images/tcp.jpg)
