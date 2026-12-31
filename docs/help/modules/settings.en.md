# Settings, layout, and storage

## Open and use

Open Settings and select a category. Most changes start as drafts. After validation, use the controls at the bottom of that page. Shortcuts is a reference, and update-channel choices under About are saved separately.

| Control | Effect |
| --- | --- |
| Apply for this run | Applies the current section without making the change a startup default. |
| Save and apply | Applies and retains this section for future launches, without saving unrelated drafts. |
| Discard changes | Restores the current draft to the applied value; does not undo an earlier application. |
| Reset this section | Resets this section's draft to defaults. Apply or save after reviewing it. |

For example, try Dark with **Apply for this run**, then choose **Save and apply** if you want it on future launches. If saving fails, check whether the preference location is writable or another instance is editing it.

### Operation notifications

Settings saves, folder selection, background images, feedback and local MCP configuration use a shared notification area in the lower-right corner of the window for operation results. The common layout distinguishes information, success, warning, error and update messages. Ordinary notifications disappear automatically and can be closed manually. If a diagnostic ID is shown, look it up in the local application log. Repeated background messages are grouped or limited rather than displayed for every data event. Form validation, recovery information, current state and progress remain on the relevant page. A notification does not change permissions or replace confirmation.

## Things to know

- Manually collapsing a sidebar does not overwrite its startup default. The main rail's startup default and the initial sidebar state for new device sessions are separate. Editing a new-session default doesn't reconfigure open connections.
- Connection defaults initialize forms. They do not open devices, change a connected peer, or overwrite saved connection history. Always check the parameters for the specific session before connecting.
- The title bar theme button shows the effective mode and switches to explicit Light or Dark. To follow the system again, choose that option under Appearance. Available materials depend on the platform, system transparency and contrast settings. Read the effective-material status when a fallback is applied.

## Key settings by category

- **Appearance:** Choose Light, Dark, or System, an accent, window material, interface font and size, density, contrast, reduced motion, and sidebar defaults. Windows effects such as Mica fall back where unsupported. Choose Solid for predictable contrast or lower rendering cost. Interface and terminal fonts are separate. Fresh installations default to in-app Glass, the bundled Something Blue artwork and 65% extra component transparency. Existing saved appearances are kept.
- **Background images:** Under Appearance, choose Something Blue (default), Love in Bloom, After Midnight, or First Dance. You can also browse to a local image or clear it. Glass alone shows Something Blue automatically before a user selection; selecting any preset (or restoring the default image) overlays it across the full window, including caption, sidebar, workspace and detached windows, while preserving the original material and control styling. Clearing the image or enabling high contrast restores the original material rendering. Changing presets keeps current visibility, tint mix, blur and edge lighting; Restore default image resets both the preset and its parameters. Apply for this run only, or Save and apply to keep the choice across restarts.
- **Component transparency:** With a background image selected, adjust additional surface transparency from 0–100% independently. 0% preserves component defaults while a selected background still covers the whole window. Device records and the composer show the same background artwork; VT100 retains a dark surface, opaque ANSI text and cursor, with transparency limited for contrast. Charts and dialogs retain readability protection. Conventional materials do not enable glass refraction, rim effects, or blur. High contrast and missing artwork disable the effect.
- **Language and time:** Switch Chinese and English, local time or UTC, date style, 12/24-hour time, and milliseconds. These change display formatting, not original CSV cells or the device clock.
- **Terminal:** Set default receive/send formats, encoding, line ending, follow scrolling, wrapping, timestamps, receive-only view, and ANSI colors. Text uses the encoding and line ending; HEX is the direct byte view. The ANSI color setting is not the VT100 mode toggle.
- **Connection defaults:** Set initial UART baud rate, data bits, parity, stop bits, and flow control, plus BLE scan duration, TCP timeout, and MQTT keepalive. What a session can use still depends on the transport.
- **Plot and CSV:** Choose initial header, skip, statistics, X linking, and range preferences. Override them in a chart or import dialog without changing the original file. **Shortcuts** lists existing controls; it is not a key-binding editor.

![Settings and storage screen](../images/settings.jpg)

*Appearance settings: select artwork, material, and independent component transparency; adjust the draft before applying.*

**Dropdowns and ordinary buttons:** With a background image selected, component transparency also applies to default/secondary buttons, the Select field and its option list. Menus retain a stronger surface tint for readability; text, selection, accent, danger and success colors remain unchanged. Without artwork or in high-contrast mode, original styling is retained.

![Dark appearance and artwork](../images/settings-dark.jpg)

*Dark appearance retains the selected artwork and material, with independently adjustable component transparency.*

![Component transparency](../images/settings-opacity.jpg)

*Transparency affects surface fills while selected states and accents remain distinct.*

## Storage and logs

Janus uses a single writable storage root. Use each derived folder's **Open** action to verify its location. By default, a portable Windows build uses the application directory, macOS uses the user's Application Support directory, and Linux uses the user's XDG data directory. You can try a different root before saving it permanently.

| Content | Folder under the root | Purpose |
| --- | --- | --- |
| Protocol recordings | data/function-name/ | Decoded CSV for analysis, not a copy of original traffic. |
| Device logs | log/uart/, log/ble/, log/tcp/, log/mqtt/ | Captured traffic by transport; may contain sensitive payloads. |
| Application logs | log/app/ | Local diagnostics. The default is Info; choose Off, Error, Warn, Info, Debug, or Trace. |

Changing the root does not move existing files. Active recordings keep the path they started with. Apply the new setting, then start a new recording to use the new location. Application diagnostics are separate from raw device captures and don't record original traffic payloads. If needed, raise the level to reproduce a problem, retain the relevant excerpt, then restore your normal level. Review personal paths, device information, and credentials before sharing.

## Diagnose an error

1. Keep the application log level at **Info** (default), or choose **Warn** / **Error** if desired. Reproduce the failure once. Copy the visible diagnostic number (for example `J1234-5`) and note the local time.
2. In **Settings → Storage → Application log folder**, click **Open**. New diagnostic files are stored directly as `log/app/janus-NN-NN.log`; earlier log files in `log/app/` remain untouched. Each of eight slots owns up to four 1 MiB segments (for example janus-01-01.log); a marker/lock such as janus-01.owner protects its slot. Older diagnostics-v1 directories, legacy single-level logs and unrelated files are not migrated, overwritten or deleted. The log contains local timestamp, severity, operation, reason, and a diagnostic ID, plus an internal session/request number or OS error code when available. For the selected Windows J-Link interface, the typed driver classification and verified PnP status/problem may also appear.
3. Find the corresponding number in the log and copy a short excerpt. Review the excerpt before sharing. Settings → Feedback can also include the recent successfully written event codes/IDs, never raw traffic.

The application logger is local only: no serial numbers, physical addresses, access tokens, passwords, raw device traffic, private paths or arbitrary SDK error text. WARN/ERROR have reserved queue capacity and trigger file synchronization immediately after a successful write. Info, Debug and Trace are synchronized in batches: in normal operation synchronization starts within about 400 ms of the first unsynchronized write, and subsequent traffic does not extend this deadline. You can inspect the active file while Janus runs; Feedback summarizes only recently synchronized events. Diagnostic IDs do not guarantee a successful write or synchronization. Off disables logging, OS or storage stalls may delay synchronization, and write/sync errors or bounded queues can cause lost entries or uncertain persistence; the logger counts these conditions. It does not guarantee every entry has survived a failure or power loss. New segments rotate within eight owned slots (four 1 MiB segments each); active or unrecognized slots are not reclaimed. If logging cannot write, use a valid writable local storage root. Old logs are not removed automatically.

## Local MCP

In **Settings → MCP**, enable the listener, select an access level, and trust the client. For each trusted client, choose direct serial discovery and open, BLE scan and connect, TCP or MQTT connect, and the permitted data operations. UDP, Modbus read-only, Modbus confirmed writes and local simulator management each require independent global and selected-client grants. Every level preset and legacy settings leave the two new capabilities off. See [Janus MCP tool reference](mcp-tools.en.md).

![Local MCP settings](../images/mcp.jpg)

*Enable Local MCP in Settings; manage access levels and client permissions separately.*

### Windows restart to update

Download update selects the matching Windows x64 portable ZIP, per-user Setup EXE or MSI. It checks the publisher's signed manifest and the downloaded file SHA-256. Stop device sessions, listeners, recording, OTA, automation and MCP, and save drafts before selecting Restart to update. The app never restarts automatically. Other delivery methods retain the release-page/manual update path; Microsoft Store editions are updated by the Store.

**Automatic updates:** After accepting the current privacy policy, automatic release checks are enabled by default (hourly). Supported Windows x64 portable, Setup and MSI installations also default to downloading verified updates in the background. Disable either switch at any time; cancelling/discarding a package avoids automatically downloading that same release again during the current session. A new release produces an update notification; automatic checks do not repeatedly announce the same release. Once both the package signature and file hash are verified, a red dot on the Settings gear and an **Update ready** notification indicate the package is ready to install. Choose **Restart to update** in the notification, or click Settings to open About/Update. When parked in the tray, Janus does not steal window focus; pending notifications are shown when the window returns. The restart action still runs the original safety checks. If active devices, tasks, MCP, or unsaved drafts prevent restarting, the warning explains what to stop or save before retrying. Closing the notification leaves the verified update available; cancelling/discarding the package or switching channels invalidates the old restart action. Janus does not interrupt live sessions or restart automatically.

**Download route (Windows):** Automatic is the default: direct GitHub first, then only the three predefined public HTTPS routes on a transport failure. Select Direct GitHub to disable fallback, select one of the preset routes to use only that endpoint, or edit a custom HTTPS prefix and press Enter/leave the field to save. Clearing a custom field selects direct download. The presets are https://www.gh-proxy.org/ (uses the canonical gh-proxy.org endpoint), https://gh-proxy.com/, and https://hk.gh-proxy.org/. Availability and speed vary by region. A signature, checksum, invalid redirect or local-file error stops the operation; automatic fallback does not bypass verification. Release metadata and signed checksums always come directly from GitHub. Proxies receive only the public package request and normal connection metadata, never credentials, device traffic or local data. The route cannot change during a download or while a verified package awaits installation; cancel/discard to change it. macOS/Linux retain signed release checks and manual release-page downloads. Microsoft Store handles all Store editions' updates.

**Install location:** Windows Setup/MSI offer a separate writable destination for first installation and keep the registered destination on upgrade. Do not relocate during upgrades. Place macOS DMG/ZIP apps in a suitable folder; the PKG defaults to Applications with native destination customization. Linux DEB uses standard system paths; choose AppImage or TAR.GZ for arbitrary folders.
