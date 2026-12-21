# MQTT connections and sessions

## Open and use

1. In **MQTT → Connect broker**, create or select a connection draft. Choose MQTT 3.1.1 (default) or MQTT 5, then enter broker host, port, a unique client ID, and authentication if required. Do not share a client ID between simultaneously active clients on the same broker.
2. Choose the transport. TCP and WS are plaintext; TLS and WSS require a trusted PEM CA and certificate hostname validation. For WS/WSS enter only the broker's path, such as `/mqtt`, not a complete URL, query, or credentials. A failed WebSocket `mqtt` subprotocol or TLS check does not downgrade.
3. Save a named profile explicitly or reuse a successful connection from history. Choosing a saved entry fills a draft without dialing. Passwords, actual Will data, broker subscription state, and in-flight exchanges are not persisted across restarts as a connection profile.
4. After connecting, create a subscription in the session sidebar and wait for broker acknowledgement. Publish using a target topic, QoS, retain setting, and payload. TX is local publication; RX is a broker delivery and is displayed separately.

**EMQX test configuration** fills an unsaved plaintext draft without changing the selected MQTT version; it does not connect, overwrite a profile, or publish by itself. Do not use a public broker for private data.

![MQTT connection settings](../images/mqtt-connect.jpg)

*Configure the MQTT version, transport, and broker endpoint before connecting.*

## Subscriptions, publishing, and previews

| Item | How it works |
| --- | --- |
| Topic and filter | Publish to a concrete topic such as `janus-demo/a/status`, not with the wildcards `+` or `#`. Subscribe by level with `janus-demo/+/status` or `janus-demo/#` on your own test broker. |
| QoS and acknowledgement | SUBACK and UNSUBACK determine the subscription outcome. QoS 0 has no delivery acknowledgement; a QoS 1/2 sender handshake does not prove an intended subscriber processed the payload. Leave Retain off unless a later subscriber should receive the retained value. |
| Colors and aliases | A confirmed subscription can have a session-local color and alias, editable without re-subscribing. Select it to filter shown messages; the toolbar × clears that filter. Display attributes are not broker settings. |
| Receive preview | Plaintext, JSON, Base64, Hex, CBOR, and MsgPack are views of the original message. Base64 displays the received bytes encoded to Base64, not automatic decoding of Base64 text inside a payload. Invalid or oversized structured previews fall back to Hex. Original payload, export, and copy behavior are not rewritten. |

With a controlled development broker, subscribe to `janus-demo/a/status` and confirm it was accepted. Publish UTF-8 `{"ok":true}` to the same topic (QoS 0, Retain off). Review RX in JSON view. If No Local or broker policy suppresses the delivery to the sender, publish with a separate client. TX alone does not establish delivery.

![MQTT connections and messages screen](../images/mqtt.jpg)

*The local MQTT test broker delivers subscribed temperature JSON and echoes a published sample command.*

![Topic subscription settings](../images/mqtt-subscribe.jpg)

*Set the topic filter, QoS, local alias, and receive-message color before subscribing.*

## MQTT 5 and session recovery

- MQTT 3.1.1 uses Clean Session. MQTT 5 uses Clean Start and Session Expiry, initially Clean Start on and expiry zero. Set a positive expiry to turn Clean Start off. Janus neither silently changes versions nor takes over a pre-existing session for which it has no matching state in the process.
- Once connected with MQTT 5, subscription options include Subscription Identifier (blank or 1–268435455), No Local (exclude matching self-published messages), Retain as Published (preserve the delivered Retain flag), retain handling, and user properties. Properties retain input order and may repeat keys; broker acknowledgement determines acceptance.
- An example shared filter is `$share/demo-workers/janus-demo/+/status`. Use the whole string as the subscription and unsubscribe key; the message view matches actual topics using the inner filter. A display color does not prove which share group delivered the message; an ordinary match wins over a same-specificity shared match.
- In-process recovery is explicit. Where eligible, Janus attempts it once in the same process and only continues if the broker still has the same session and in-flight exchanges can be resumed. MQTT 5 also needs a nonzero, unexpired broker session window. While recovering, new sends, subscribes, and unsubscribes are unavailable; missed repeat sends are not replayed. Restarting Janus does not automatically reconnect, resume, or replay anything.

## Things to know

- **Handshake failure:** Check the port against TCP/TLS/WS/WSS, certificate and hostname, the WebSocket path, MQTT version, and broker authentication. Do not switch to plaintext merely to bypass a TLS failure.
- **No reply or wrong subscription behavior:** Check broker acknowledgements, ACLs, granted QoS, wildcard/shared support, No Local, and Retain. If messages arrived but are not visible, clear the filter or try Hex.
- **No prior state after reconnect:** Check whether the disconnect was intentional, whether the broker session expired, and whether the client ID changed. A saved profile is not broker session or message storage.
