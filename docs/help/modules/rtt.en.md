# RTT

## Open and use

1. Start an RTT-enabled debug session in your local IDE or J-Link tool.
2. Select **RTT** in the Janus sidebar, set **Port** if your bridge uses a different port, then click **Connect RTT**. The session opens in the RTT workspace, not in the TCP tab list.
3. Read output from default channel 0. To send, enter text or HEX that your firmware expects. You do not need to send anything to view logs.

## Channel and byte stream

- This version uses channel 0 of the local J-Link bridge. The host is fixed to `127.0.0.1`. The default port is `19021`; enter a port from 1 to 65535 to match the local bridge. USB-direct connections and other channels are not supported.
- Text and HEX use the same raw byte stream. A received chunk does not necessarily correspond to a frame. Open separate local J-Link sessions on distinct ports. Janus prevents two active RTT connections to the same port; do not run an external reader on the same channel.

## Things to know

- If the connection fails, check that your J-Link debug session is running and the firmware has RTT enabled. Closing the Janus RTT session does not stop the IDE's debug session.
