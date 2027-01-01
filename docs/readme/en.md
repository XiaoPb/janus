<p align="center"><img src="../../assets/icons/app_icon_128.png" width="88" height="88" alt="Janus app icon"></p>
<h1 align="center">Janus</h1>
<p align="center"><strong>Connect devices, exchange data, and view live waveforms.</strong></p>
<p align="center">
  <a href="https://github.com/XiaoPb/janus/releases/latest"><img src="https://img.shields.io/github/v/release/XiaoPb/janus?label=version&color=c2410c" alt="Latest release"></a>
  <a href="https://github.com/XiaoPb/janus/stargazers"><img src="https://img.shields.io/github/stars/XiaoPb/janus" alt="GitHub stars"></a>
  <a href="../upgrade/34-cross-platform-desktop.md"><img src="https://img.shields.io/badge/targets-Windows%20%7C%20macOS%20%7C%20Linux-6e7781" alt="Target platforms: Windows, macOS, Linux"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="Apache 2.0 license"></a>
  <a href="https://github.com/XiaoPb/janus/actions/workflows/desktop.yml?query=branch%3Amaster+event%3Apush"><img src="https://img.shields.io/github/actions/workflow/status/XiaoPb/janus/desktop.yml?branch=master&event=push&label=Main%20CI" alt="Main CI status"></a>
  <a href="https://afdian.com/a/xiaopb"><img src="https://img.shields.io/badge/Afdian-Support%20Janus-946CE6" alt="Support Janus on Afdian"></a>
</p>
<p align="center"><sub>Main CI reflects actual master push status; cancellation due to macOS hosted runner capacity may also appear red. Releases are published only after release gates pass; the <a href="https://github.com/XiaoPb/janus/releases/latest">latest release</a> includes signed checksum manifests.</sub></p>

<p align="center"><a href="../../README.md">简体中文</a> · English</p>

<p align="center"><a href="gallery.en.md"><img src="images/carousel-en.gif" alt="Janus device workspace: serial traffic, multi-channel waveforms, MQTT and automation" width="100%"></a></p>

*Connect devices, inspect traffic, plot waveforms, and automate tasks in one workspace.*

[Static overview](images/overview-en.jpg) · [Browse the full feature gallery](gallery.en.md)

## Quick start

The steps below run Janus from source. Windows is the primary desktop test environment; see the [cross-platform checklist](../upgrade/34-cross-platform-desktop.md) for macOS and Linux coverage.

On Windows, install the [Rust toolchain](../../rust-toolchain.toml) and Visual Studio 2022 with the **Desktop development with C++** workload (including the Windows SDK). Run this from Developer PowerShell at the repository root:

```powershell
python scripts/third-party-licenses.py
cargo run -p janus-ui --locked
```

Open the UART, BLE, TCP, RTT, or MQTT page to connect. To view waveforms without a device, open the data source page in the Plot workspace, then open a local CSV file. The native picker defaults to CSV and offers TXT and All files filters.

[Releases](https://github.com/XiaoPb/janus/releases) · [v0.7.4 highlights](../releases/v0.7.4.md) · [Build and packaging guide](../../scripts/packaging/README.md)

Windows x64: ZIP / EXE / MSI. macOS Apple Silicon: ZIP / PKG / DMG. Ubuntu 24.04 x64: tar.gz / DEB / AppImage (starting with v0.2.0).

Windows Setup and MSI let you choose an installation folder on first install; updates through the same installer type preserve that folder. macOS PKG provides an installation location choice, and ZIP, DMG, AppImage and tar.gz can be placed as needed. DEB retains standard system installation paths.

## Features

### Device connectivity and debugging

| Module | Core capabilities | Supported scope |
| --- | --- | --- |
| [Serial UART / VT100](../screens/uart/README.md) | Text and HEX I/O, traffic search, interactive terminal | Custom baud rates, XON/XOFF, RTS/CTS, DTR/RTS, Break and line status |
| [BLE](../help/modules/ble.en.md) | Device scanning, GATT service and characteristic discovery, data exchange | Selected write characteristic, multiple notify characteristics, source filtering; 12 standard GATT services / 34 characteristics and read-only dashboard |
| [TCP](../help/modules/tcp.en.md) | Client connections, server listening, multiple peers | Independent traffic and recording per session |
| [UDP](../help/modules/tcp.en.md) | Fixed-peer unicast, multi-source listener | IPv4 / IPv6, datagram boundaries, source addresses, empty datagrams; listener TX requires an explicit fixed destination |
| [RFC 2217](../help/modules/rfc2217.en.md) | Remote serial client and serial forwarding server | Remote serial parameters, flow-control negotiation and line status |
| [RTT](../help/modules/rtt.en.md) | Direct USB probes, automatic control-block location / ELF / AXF resolution, multiple Up channels | Auto, probe-rs, SEGGER Native, J-Link Bridge; reset and reconnect on capability-confirmed probe-rs sessions |
| [MQTT](../help/modules/mqtt.en.md) | Broker connections, topic subscriptions and publication, message previews | MQTT 3.1.1 / 5.0; TCP, TLS, WS, WSS; QoS, Retain, in-process session recovery; MQTT 5 Clean Start, session expiry and advanced subscriptions |

On first opening, RTT enumerates USB probes without automatically connecting to the target. Native discovers and verifies installed J-Link libraries, including officially registered custom Windows paths. Windows uses controlled compatibility fallback; Native on Linux/macOS is experimental and has not been hardware-validated; physical acceptance to date uses Windows nRF54L15 DK / J-Link. Bridge uses the default local channel 0. MQTT session recovery does not survive app restarts.

### Data analysis, automation and tools

| Module | Core capabilities | Supported scope |
| --- | --- | --- |
| [Device protocols](../help/modules/protocols.en.md) | Protocol binding, rule preview, decoding, commands and CSV recording | Text, delimiter, regex, JSON, Wave Text / Regex, JustFloat, Wave Binary, Native Frame (COBS / SLIP + MessagePack / TLV), GH µProtocol / GH RPC / RPC |
| [Modbus](../help/modules/protocols.en.md) | RTU / TCP master, register and coil reads/writes, TCP simulator | Read FC01–04, write FC05/06/15/16; local simulator, device writes require confirmation |
| [Waveforms and CSV](../help/modules/plot.en.md) | Live multi-chart plots, large offline CSVs, zoom, cursor readout, statistics and export | Offline CSV uses UTF-8; up to four traces per chart, linked X axes, per-trace offsets and background indexing |
| [Online dashboard](../help/modules/dashboard.en.md) | Multi-source live monitoring, offline CSV replay, numeric/status cards, trends, spectrum, orientation, offline tracks and read-only terminal | 24-column sections, per-widget invalid-value rules, table export and layout template import/export; no device commands |
| [Recording and replay](../help/modules/tools.en.md#recording-and-replay) | Record device traffic, offline replay, pause, step and export | JCAP and legacy DAT/LOG recording; offline JCAP or DAT/IDX replay never sends data to hardware |
| [Automation](../help/modules/automation.en.md) | Command library, periodic sends, sequences and auto-reply | Explicit device and I/O routes, response matching and job controls |
| [Lua scripting](../guides/lua/en/README.md) | Multi-device coordination, protocol calls, custom automation | Separate Lua Worker included by default in official release packages; scoped run permissions |
| [Local MCP](../help/modules/mcp-tools.en.md) | AI client integration, device queries, connection management, I/O and automation | Off by default, loopback only; tiered permissions, independent UDP/Modbus grants, individual human confirmation for Modbus writes |
| [Firmware updates](../screens/ota/README.md) | Firmware package checks, version reads, transfer and progress | BLE SMP / MCUmgr and Goodix DFU; requires a compatible device |
| [GH3220 offline production test](../help/modules/factory.en.md) | Rehearse production steps, configure thresholds, review verdicts | Synthetic fixtures or JSON plan and fixture; no control of real hardware |
| [Toolbox](../help/modules/tools.en.md) | HEX, CRC, text codecs, baud rate calculator, stopwatch | Local conversion, CRC-16/MODBUS, Base64, clock and divider error calculation |
| [Workspace and appearance](../help/modules/workspace.en.md) | Session tabs, detached windows, search, light/dark themes and full-window artwork | Window materials, component opacity, collapsed-sidebar tooltips; GPUI Kit 1.0 ([component versions](../screens/settings/README.md)) |
| [Settings and diagnostics](../help/modules/settings.en.md#diagnose-an-error) | Local storage configuration, unified notifications and application logs | Operation causes and diagnostic IDs, read-only Windows J-Link driver check |

![Janus online dashboard](../help/images/dashboard-gallery-overview.jpg)

*Online dashboard: actual Windows Release verification of v0.7.2 functionality with local TCP synthetic data. This capture uses the Chinese UI. [More real screens and settings](gallery.en.md#online-dashboard).*

![Janus waveform workspace](images/waveform-en.jpg)

*Plot workspace: view channels from a sample CSV, or open a live plot from a device protocol.*

[Serial and VT100](images/terminal-en.jpg) · [Protocol decoding](images/protocols-en.jpg) · [Lua automation](images/lua-en.jpg) · [Firmware updates](images/ota_goodix-en.jpg)

## Documentation and contributing

- [GitHub Wiki](https://github.com/XiaoPb/janus/wiki/Home-en) · [中文 Wiki](https://github.com/XiaoPb/janus/wiki) · [In-app help source](../help/en.md)


- [User guide](../guides/user-guide.md) · [Protocols](../guides/protocol-usage.md) · [Live waveforms](../guides/realtime-waveforms.md)
- [Automation](../guides/39-automation-user-guide.md) · [Lua scripting](../guides/38-lua-automation-guide.md) · [Firmware updates](../screens/ota/README.md)
- [Documentation index](../README.md) · [Project structure](../../PROJECT_STRUCTURE.md) · [Architecture](../architecture/overview.md) · [Development](../guides/development.md) · [Testing](../guides/testing.md)
- [Contributing](../../CONTRIBUTING.md) · [Report an issue](https://github.com/XiaoPb/janus/issues)

Janus is licensed under [Apache-2.0](../../LICENSE). Third-party components use their respective licenses.

---

## 💜 Support this project

Janus is open source under Apache-2.0. The current version is free to use, with no subscription or activation code. **Sponsorship is optional and does not unlock features.**

If Janus has saved you time debugging, you can [buy the author a coffee on Afdian](https://afdian.com/a/xiaopb). Contributions help cover test hardware and accessories, cross-platform builds and signing, and ongoing maintenance.

You can also help by [filing an issue](https://github.com/XiaoPb/janus/issues) with steps to reproduce it, sharing feedback from real use, or recommending Janus to someone who would find it useful.
