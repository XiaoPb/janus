# Device protocols and CSV recording

## Open and use

Connect a device, then bind a parser in Device Protocols. For BLE, verify TX/RX. Options include plain text, delimiter, regex, JSON Lines, waveform text and regex, JustFloat, and fixed binary records. GH µProtocol and GH RPC have separate command pages. Try a sample before applying rules.

## Things to know

Trying a sample does not send commands or record data. With no delimiter mapping, numeric columns use positional names such as ch0 and ch1. New bindings record parsed CSV by default; enable raw logging separately.

![Device protocols and recording screen](../images/protocols.jpg)
