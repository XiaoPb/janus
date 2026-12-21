# Bluetooth LE

## Open and use

1. Open **BLE → Scan and connect**. Choose a duration (initially 10 seconds, configurable under Connection defaults) and select Scan devices. The list updates during scanning; you do not have to wait for it to finish to see arrivals.
2. Compare the advertised name and any address available from the OS, then select the device and connect. Devices may advertise identical names. When the OS does not expose a usable MAC, do not treat a name or a different OS identifier as proof of hardware identity.
3. In the connected session, inspect the GATT services and characteristics. Set **TX** to a writable characteristic. Set **RX** to one or more characteristics that support notifications. Match both service UUID and characteristic UUID from the device documentation.
4. Filter the session log by characteristic as needed. In Device protocols, choose the binding's actual TX/RX routes independently, especially when command responses and sample notifications use different characteristics. The log's display filter is not a protocol binding.

![Bluetooth LE screen](../images/ble.jpg)

*Live scan results: check the target's advertised name before connecting. Other device names and addresses are obscured; no device is connected in the illustration.*

## Characteristics, payloads, and protocols

| Item | Meaning |
| --- | --- |
| TX | Janus writes to the selected GATT characteristic. The characteristic dictates whether response and/or no-response writes are supported. A successful GATT write does not prove the firmware processed the application command or replied. |
| RX | Janus subscribes to the selected notifying characteristics. Multi-select lets you observe several sources. A notification is not a manual read; the peripheral must emit it. |
| Text / HEX | GATT characteristics carry bytes with no inherent character set. Choose the device's encoding for text or HEX for binary fields, framing, and checksums. |
| Service and characteristic path | Pair a characteristic with its service. Similar-looking UUIDs in other services are not interchangeable routes. |

Example with test firmware: Service A provides a writable command characteristic and a notifying response characteristic; Service B provides a notifying sample characteristic. Choose the command characteristic as TX, and use both notifications as session RX while identifying each source. Then bind the parser to the actual route required by the protocol. If a protocol frame spans notifications, let the parser assemble it within that source instead of treating each notification as a whole message.

## Things to know

- **No scan results:** Check that the adapter is enabled, the OS permits scanning, and the device is advertising. Scan filtering or a device already used by another client can also explain a missing entry.
- **Connected but cannot write:** Check the write property, service, and characteristic. Connected does not mean the chosen GATT operation is available.
- **Notifications but no plots:** Clear any display filter, verify the parser's actual RX route and frame format, and make sure the peripheral started streaming.
- **No notifications after reconnect:** Recheck the current session's TX/RX selections and peripheral state. BLE GATT is not classic Bluetooth Serial Port Profile and does not create a system COM port.
