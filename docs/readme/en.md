# Janus

[中文](../../README.md) · [Project map](../../PROJECT_STRUCTURE.md) · [Documentation](../README.md) · [Contributing](../../CONTRIBUTING.md)

Janus is a Rust and GPUI Kit desktop tool for UART, BLE GATT, TCP and MQTT debugging. Windows is the reference environment. See the [platform checklist](../upgrade/34-cross-platform-desktop.md) for Linux and macOS.

## Build and run

Install rustup, Visual Studio 2022 Desktop development with C++ and the Windows SDK. From a Developer PowerShell at the repository root:

```powershell
cargo check -p janus-ui --locked
cargo run -p janus-ui --locked
```

Normal startup uses real transports. Pick a port, scan and connect to a BLE device, enter a TCP endpoint or configure an MQTT broker. For MQTT over TLS, provide the PEM CA. A failed TLS handshake does not silently switch to plaintext.

## Workflows

- [Connect and record](../guides/user-guide.md). Raw session logs and parsed CSV files have separate destinations.
- [Choose a decoder](../guides/protocol-usage.md) before plotting [live data](../guides/realtime-waveforms.md). Local CSV import requires no device.
- [Automate commands](../guides/39-automation-user-guide.md) or [preview a Lua script](../guides/38-lua-automation-guide.md) offline before granting session permissions.
- [Firmware upgrades](../screens/ota/README.md) use separate SMP and Goodix workflows. A reboot request alone does not verify the new version.

Detailed guides are in Chinese. See [testing](../guides/testing.md) for local smoke checks and hardware boundaries. [Apache-2.0](../../LICENSE); third-party licenses apply separately.
