# Firmware update (OTA)

## Open and use

1. Check the exact model, current firmware, upgrade protocol, and intended package in the device documentation. Use compatible firmware and stable power.
2. Open **SMP / MCUmgr** or **Goodix** in the Toolbox. **Scan and connect** takes you to BLE; connect the target, return to the upgrade tab, and select the device in its dropdown.
3. Choose **Read version** and confirm the target, then **Select firmware**. Review the image name, size, version, and available integrity information. Reading the version or opening a file does not start an update.
4. Review settings, then explicitly start the update. Watch the reported stage, byte progress, and result. Avoid parallel commands or closing the app. If reboot disconnects BLE, reconnect and read the running version.

## Protocols, packages, and options

| Tool | Accepted firmware | Key settings |
| --- | --- | --- |
| SMP / MCUmgr | ZIP containing an MCUboot application BIN. Without a usable manifest, the ZIP must have exactly one BIN. With `manifest.json`, exactly one entry must designate the application via `type: application`. If checked manifest size, SHA-256, or version disagrees with the image, the package is refused. | **Confirm immediately** is on by default; immediate confirmation does not use trial boot followed by rollback. **Disallow downgrade** is also on by default. Upload is followed by state checks, activation, and reboot; upload progress is not completion. |
| Goodix DFU | Goodix DFU BIN, or a ZIP containing exactly one candidate BIN. Renaming a file does not make it a valid image. | **Flash mode:** Dual bank (background copy, default) or Single bank (in-place). **Service:** Auto, Normal `a6ed0401`, or Fast `a6ed0701`. **Transfer mode:** Auto, Normal segmented, or Fast streaming. Service and transfer mode are separate; only force a setting if the target is known to support it. |

In Goodix single-bank mode the address field remains visible but cannot be edited; the image defines the load address. In dual-bank mode a blank address uses a candidate derived from the image. If an override is required, use the target's documented hexadecimal address. It must be 4 KiB aligned and not equal or too close to the load address. Do not copy addresses from another device. **Reset and run immediately** is a separate Goodix option.

An image is limited to 16 MiB. ZIP input and decompressed size are bounded and an archive may contain at most 64 entries. Encrypted, split, unsafe-path, and ambiguous packages are not supported. A package that passes parsing is not necessarily compatible with the selected hardware.

![SMP / MCUmgr update screen](../images/ota.jpg)

*SMP / MCUmgr preparation. Select compatible firmware and validate it before upgrading; no flash write is shown.*

![Goodix update screen](../images/ota-goodix.jpg)

*Goodix OTA preparation. Confirm the target and settings for the device protocol before starting.*

## Progress, errors, and recovery

- **No device in the dropdown:** Check that BLE is connected and advertises the relevant upgrade service. An ordinary GATT connection is not proof that OTA is available. Reconnect if the service list is stale.
- **Package error and no image details:** Check file type, a unique application image, and the manifest's filenames and sizes. Use the correct published package rather than renaming a file.
- **Unexpected version, address, or preparation error:** Stop and verify the target and firmware instructions. Do not disable protection just to proceed.
- **Canceled or disconnected:** Cancel is a stop request, not a rollback. Avoid repeated flash attempts. Check the reported stage, power, and whether the device is in bootloader/update mode, then follow the device's recovery instructions. After success, read back the running version.

## Things to know

Normal device mode writes firmware to the target. Mock-only rehearsal exercises the workflow without hardware; it does not verify a physical update, signature trust, or recovery. Use the manufacturer's supported package, power, and recovery procedure and never guess at flash addresses.

### OTA diagnostics

For package validation, start or terminal errors, use the diagnostic number in the [application logs](settings.en.md#diagnose-an-error). Firmware contents, local paths, device identity and script output are excluded; explicit cancellation is not a failure.
