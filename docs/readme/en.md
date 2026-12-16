<p align="center"><img src="../../assets/icons/app_icon_128.png" width="88" height="88" alt="Janus app icon"></p>

<h1 align="center">Janus</h1>

<p align="center"><strong>Connect devices, exchange data, and view live waveforms.</strong></p>

<p align="center">
  <a href="../../Cargo.toml"><img src="https://img.shields.io/badge/build-v0.1.0--dev-blue" alt="Development build v0.1.0-dev, not released"></a>
  <a href="https://github.com/XiaoPb/janus/stargazers"><img src="https://img.shields.io/github/stars/XiaoPb/janus" alt="GitHub stars"></a>
  <a href="../upgrade/34-cross-platform-desktop.md"><img src="https://img.shields.io/badge/targets-Windows%20%7C%20macOS%20%7C%20Linux-6e7781" alt="Target platforms: Windows, macOS, Linux"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="Apache 2.0 license"></a>
  <a href="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml"><img src="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml/badge.svg" alt="Desktop CI status"></a>
</p>

<p align="center"><a href="../../README.md">简体中文</a> · English</p>

![Janus desktop workspace](images/overview.jpg)

*Janus receives test data sent from COM10 to COM9 through a live serial loopback, not a UI mock.*

## Quick start

There are no public installers yet. You can run Janus from source. Windows is the primary desktop test environment; see the [cross-platform checklist](../upgrade/34-cross-platform-desktop.md) for macOS and Linux coverage.

On Windows, install the [Rust toolchain](../../rust-toolchain.toml) and Visual Studio 2022 with the **Desktop development with C++** workload (including the Windows SDK). Run this from Developer PowerShell at the repository root:

```powershell
cargo run -p janus-ui --locked
```

Open the UART, BLE, TCP, or MQTT page to connect. To view waveforms without a device, open a local CSV file in the Plot workspace.

[Releases](https://github.com/XiaoPb/janus/releases) · [Build and packaging guide](../../packaging/README.md)

## Features

| Workflow | What you can do |
| --- | --- |
| Connect and debug | Send, receive, inspect, and record data over UART, BLE GATT, TCP client or server, RFC 2217, or MQTT 3.1.1 / 5.0. |
| Protocols and waveforms | Bind a decoder to a device, plot parsed data live, and record CSV files. Open local CSV files for comparison. |
| Automation | Save commands and send sequences, schedule sends, set up automatic replies, or use the optional Lua script runner. |
| Device tools | Prepare updates and check the result in the SMP / MCUmgr or Goodix OTA workspace. Verify firmware and device compatibility before upgrading. |

MQTT 5 supports Clean Start and advanced subscriptions. Persistent session recovery and MQTT over WebSocket (WS/WSS) are not yet supported.

![Janus waveform workspace](images/waveform.jpg)

*The same delimited serial stream is decoded and plotted live, with three channels and statistics.*

## Documentation and contributing

- [User guide](../guides/user-guide.md) · [Protocols](../guides/protocol-usage.md) · [Live waveforms](../guides/realtime-waveforms.md)
- [Automation](../guides/39-automation-user-guide.md) · [Lua scripting](../guides/38-lua-automation-guide.md) · [Firmware updates](../screens/ota/README.md)
- [Documentation index](../README.md) · [Project structure](../../PROJECT_STRUCTURE.md) · [Architecture](../architecture/overview.md) · [Development](../guides/development.md) · [Testing](../guides/testing.md)
- [Contributing](../../CONTRIBUTING.md) · [Report an issue](https://github.com/XiaoPb/janus/issues)

Janus is licensed under [Apache-2.0](../../LICENSE). Third-party components use their respective licenses.
