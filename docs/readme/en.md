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

[Releases](https://github.com/XiaoPb/janus/releases) · [Build and packaging guide](../../scripts/packaging/README.md)

Windows x64: ZIP / EXE / MSI. macOS Apple Silicon: ZIP / PKG / DMG. Ubuntu 24.04 x64: tar.gz / DEB / AppImage (starting with v0.2.0).

Windows Setup and MSI let you choose an installation folder on first install; updates through the same installer type preserve that folder. macOS PKG provides an installation location choice, and ZIP, DMG, AppImage and tar.gz can be placed as needed. DEB retains standard system installation paths.

## Features

| Workflow | What you can do |
| --- | --- |
| Connect and debug | Send, receive, inspect, and record data over UART, BLE GATT, TCP client or server, unicast UDP, RFC 2217, RTT, or MQTT 3.1.1 / 5.0. |
| Protocols and waveforms | Bind a decoder to a device, perform local Modbus RTU / TCP reads and confirmed writes, or use the TCP simulator, plot parsed data live, and record CSV files. Import local UTF-8 files containing CSV data for comparison. |
| Automation | Save commands and send sequences, schedule sends, set up automatic replies, or use the optional Lua script runner. |
| Appearance and workspace | Choose full-window artwork and material, and adjust component opacity independently. Supports detached windows and light/dark appearance; hover over a collapsed sidebar icon to see its function name. |
| Local AI access | Connect local MCP clients with explicit permission levels; UDP, read-only Modbus, individually confirmed Modbus writes and local simulator control each use independent, default-off grants. |
| Device tools | Prepare updates and check the result in the SMP / MCUmgr or Goodix OTA workspace. Verify firmware and device compatibility before upgrading. |

RTT supports a local J-Link bridge and direct USB probe access. The first opening defaults to Auto USB and enumerates probes without automatically attaching to the target. It supports automatic control-block location, chip/debug-speed selection, and multiple Up channels. The status bar distinguishes active from inactive channels. Windows x64 can use the existing SEGGER driver via an already installed, verified J-Link DLL under narrowly scoped fallback conditions, automatically discovering standard and officially registered local custom installation directories. Select probe-rs or SEGGER Native explicitly; native Linux/macOS x64/arm64 likewise discovers and verifies the installed official library dynamically and remains experimental without hardware validation. ELF/AXF selection displays the resolved control block address. See the [RTT guide](../help/modules/rtt.en.md). Physical acceptance to date uses Windows and an nRF54L15 DK / J-Link; other platforms and probes require their applicable drivers. Windows DLL discovery verifies the actual signed file and mandatory safety capabilities rather than using a fixed software-version allowlist.

Local application diagnostics provide operation/category and diagnostic IDs, with a read-only Windows J-Link driver check and setup guidance. See [Settings and logs](../help/modules/settings.en.md#diagnose-an-error).

MQTT 3.1.1 and MQTT 5 can explicitly select TCP, TLS, WS, or WSS. MQTT 5 supports Clean Start, session expiry, and advanced subscriptions. It can recover a session within the same process, but not across an app restart.

UART also has a [VT100 screen](../screens/uart/README.md): a dark interactive view with a bounded grid sized to the workspace. Type directly into the screen to send; switch back to use the traffic log or HEX mode. The desktop uses GPUI Kit 1.0. See [About](../screens/settings/README.md) for the component versions in your build.

![Janus waveform workspace](images/waveform-en.jpg)

*Plot workspace: view channels from a sample CSV, or open a live plot from a device protocol.*

[Serial and VT100](images/terminal-en.jpg) · [Protocol decoding](images/protocols-en.jpg) · [Lua automation](images/lua-en.jpg) · [Firmware updates](images/ota_goodix-en.jpg)

Local MCP is off by default. When enabled, it listens only on the loopback interface and exposes tools according to the permissions you grant. See the [MCP tool reference](../help/modules/mcp-tools.en.md).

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
