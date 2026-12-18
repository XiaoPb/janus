# Janus Device Studio · Microsoft Store submission handoff

[简体中文](handoff.md) · [Publisher input list](owner-inputs.en.md) · [Acceptance checklist](submission-checklist.en.md)

Draft for Partner Center entry and verification. Replace bracketed fields with verified results or publisher decisions. Do not submit them as placeholders. An unsigned x64 MSIX candidate has been built locally. It has not been uploaded, installed from the Store, or certified.

## Known values and draft selections

| Field | Known value or next action |
| --- | --- |
| Store product name | Janus Device Studio; the app still displays Janus |
| Package Identity Name | `shenzhen.JanusDeviceStudio` |
| Package Identity Publisher | `CN=99979CCD-20FE-4481-8F2F-7020DE268D30` |
| PublisherDisplayName | `shenzhen` |
| Package Family Name / Store ID | `shenzhen.JanusDeviceStudio_kb51g4tdb27b0` / `9NGCJLQMC9J` |
| Target platform | Windows Desktop; x64 recommended first, Arm64 only after matching native validation |
| Candidate version | Local x64 candidate from commit `2e92c12`: app `0.2.0`, MSIX `0.2.0.0`. MakeAppx packaging and archive checks passed; Store installation and certification remain pending. Test `0.2.0.0` for a Win32 candidate corresponding to `0.2.0`. If upload validation rejects it, obtain approval for a separate mapping before changing the package version; keep the displayed app version unchanged |
| Listings | [Simplified Chinese](listing.md) / [English](listing.en.md). Remove capabilities that the actual package does not include |
| Privacy policy | [Public Chinese policy](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.md) / [public English policy](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.en.md). If Partner Center has one URL field, use an entry page that links to both policies |
| Product support | [Repository](https://github.com/XiaoPb/janus) · [Issues](https://github.com/XiaoPb/janus/issues) · [Support email](mailto:lzh175603@163.com) |
| Category and price | Developer tools (proposed); Free at launch, no trial or in-app purchases at launch |

Identity values are from the existing Partner Center draft. Recheck them there before building. Keep certification account IDs, SIDs, passwords, tokens, private keys, PFX files, and invitee addresses out of the repository.

## Draft notes for certification

> Janus Device Studio is a desktop debugging tool for embedded developers. It does not require a Janus account or production credentials. On first use it shows the full privacy policy offline in a modal inside the main window. Reading it does not record consent; choosing to agree unlocks the workspace in the same window. Declining or closing does not open the debug workspace. The policy is public and can be checked in the system browser; opening the website is not required to use local functions after agreeing.
>
> Without specialized hardware, use the [synthetic plot CSV](fixtures/synthetic-plot.csv) to verify plot loading, channel selection and zoom. Verify traffic only if a local TCP loopback endpoint or test broker is already available. Basic certification checks do not require a test server. Use only local, non-personal examples for any packaged scripts.
>
> UART, BLE, and OTA need compatible hardware; certification smoke tests do not require a firmware flash. The intended GH use is non-personal hardware debugging, not personal health-data collection, processing, or diagnosis. The application does not detect whether data can be associated with someone. Local MCP is off on first use and not needed for the main tests. The Store build gets updates through the Store and does not query GitHub Releases from About.
>
> [If runFullTrust is declared: the application runs without administrator rights, uses standard desktop transport and file APIs for serial, BLE, networking, and explicitly selected local files, and may start the bundled local Lua Worker; it does not package drivers.]

Provide the [synthetic plot CSV](fixtures/synthetic-plot.csv) with the certification notes, or copy a public download link once it is published. Keep only claims verified against the final candidate before using this copy. See [Microsoft's certification notes guidance](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/manage-submission-options).

## Asset capture sheet

- Use the rendered images in the [feature gallery](../readme/gallery.en.md) for promotion. Keep native candidate screenshots for certification as described below.

- Capture real installed Store candidate windows. The names below are placeholders, not existing images. Make separate Chinese and English sets. Prefer 1920×1080 PNG. Desktop screenshots must be at least 1366×768 and no more than 50 MB each; upload per language with localized captions. See [Microsoft's image requirements](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/screenshots-and-images).
- Suggested order: `01-device-session.png`, a device session and protocol; `02-connection-manager.png`, connections; `03-waveforms.png`, a local non-personal waveform; `04-automation.png`, a sequence. Internal certification evidence: `05-privacy-first-run.png`, consent screen, and `06-about-store.png`, About without GitHub update actions. Omit features not in the candidate.
- Use synthetic or verified non-personal test inputs. Exclude account names, device addresses, real health measurements, personal paths, test passwords and credentials. Do not use mocked screenshots or screenshots from a different edition as Store acceptance evidence.
- Also prepare [package icon and asset licenses], [optional hero image], [localized release notes], and [applicable third-party notices]. Do not copy release signing keys.

## Public launch and validation

1. Locally validate the Windows x64 candidate and collect actual screenshots. The release includes Lua Worker and MCP; MCP remains off by default. Check first-run privacy, writable paths, a Lua example, and explicit MCP enable/disable.
2. First submission is public in all eligible markets, with no Private audience test. Set the base price to Free with no free-trial product or in-app purchases. Complete IARC and confirm the MSIX, listings, and certification prerequisites before submission.
3. Verify the public Store installation and package signature, Store updates, and persistence after acceptance. A later paid price is a separate submission decision; verify any license and trial behavior separately.
