# About, updates, and feedback

## Open and use

Open **Settings → About & updates**. Copy the Janus version, commit, and running platform shown at the top. Expand **Core components** for the dependency versions in this build. Click the entire **Updates** or **Feedback** row to expand that section. **Open help** opens the offline manual without needing a network connection. **Privacy policy** opens the complete scrollable policy inside the app, without opening a browser.

![About, updates, and feedback screen](../images/updates.jpg)

*About and updates: view the current version and available update entry, and open help or feedback.*

![In-app privacy policy](../images/privacy.jpg)

*Read the privacy policy in the app and review logs or feedback attachments before sharing.*

## Things to know

A GitHub build with the pinned release public key verifies its platform's Minisign-signed checksum manifest and the published package names and digests. Supported Windows x64 ZIP, Setup and MSI deliveries can download a verified package of the same type in the background, then offer Restart to update in the bottom-right Update notification and the existing Settings update area. Download completion does not automatically interrupt active device operations. Microsoft Store installations are updated by the Store; macOS, Linux and deliveries without automatic installation use the verified release link for manual updates. A missing or invalid signature or mismatching digest blocks the update. Checks need no GitHub credentials and do not upload device traffic or logs.

## Check for an update and choose a package

1. On first installation, Windows Setup or MSI lets you choose a separate writable folder, including paths with spaces or Unicode. Upgrades keep the registered location for that installer type; do not relocate an installation during upgrades. Uninstall preserves user scripts, settings and recordings; back up important data first. Do not install over an existing portable copy.
2. On Apple Silicon macOS, place DMG/ZIP apps in a suitable folder; PKG defaults to Applications and provides native location customization. Linux DEB follows standard system paths. To choose an arbitrary directory, use AppImage or TAR.GZ.
3. Choose Stable (stable releases only), RC (stable and release candidates), or Nightly (also nightly releases). Versions, not upload dates, determine ordering. Stay on Stable for everyday use. Click **Check for updates** for an immediate check; **No releases in this channel** is not **You're up to date**. If checking fails, verify the network and selected channel. After accepting the current privacy policy, automatic checks on supported GitHub builds are enabled by default and run approximately hourly. Background download is also enabled by default on supported Windows x64 packages. An explicit switch-off preference remains saved. The update switches and channel are saved separately from unsaved drafts in other settings. Automatic download tries the official direct route first, switching to preset proxies only for transport/network failures; an explicit route may also be selected. Any checksum or signature error always stops the update.
4. A verified downloaded package is marked ready by the Settings notification dot. Choose **Restart to update** explicitly when ready; no automatic restart takes place. Read the release notes before updating. Stop active device sessions, recordings, OTA, automation and Lua/MCP work, and save unfinished edits before restarting. For manual download, use **View release**, confirm the repository, and select the asset matching your OS, CPU and delivery type from [Releases](https://github.com/XiaoPb/janus/releases). Verify its platform's `SHA256SUMS.minisig` with the trusted public key and compare the actual package SHA-256. Stop if verification fails. Historical unsigned releases do not have this protection; Minisign does not confer operating system trust. See the [signature verification guide](https://github.com/XiaoPb/janus/blob/master/docs/upgrade/release-signatures.md).
5. If GitHub's hosted macOS ARM64 runner explicitly fails allocation before any step runs, a release may include Windows and Linux only, as stated in its title and notes. The Mac updater skips it only when no Mac asset exists and both other platform asset sets are complete, selecting a newer compatible signed release if available. It never downgrades an already-current compatible installation. Incomplete Mac assets, signature or hash errors still block the update. Older Mac clients receive this compatibility behavior with the next release that contains Mac packages. User cancellations, real test/package failures and ambiguous capacity problems block publication.

## Report a problem or suggest a feature

1. Describe what you did, what you expected, and what happened. Copy the version and platform. For a transport- or layout-specific issue, include its category, relevant settings, and reproducible steps rather than an entire capture.
2. In **Feedback**, refresh the local diagnostics and adjust **Include recent logs** and **Hide file and folder names** as needed. Review the preview before copying or saving it as TXT. The log-folder action can help locate the relevant time range. Even with file names hidden, remove credentials, device identifiers, addresses, topics, and personal paths before sharing.
3. The GitHub bug and feature buttons open blank issue forms of the selected type; they do not attach the report or submit it. Paste only the material you have reviewed. You can also copy the feedback email address and send a message yourself. Do not attach raw device traffic to a public issue.

### Update diagnostics

Search the diagnostic IDs shown for check, download and restart preparation failures in the [application logs](settings.en.md#diagnose-an-error). The independent Windows installer helper runs after the main program exits: terminal failures after verified job/approval handoff produce a fixed local receipt, imported with the same ID only through the validated restart handoff. If restart fails, the dialog retains the number and the receipt remains in that update job directory; the main log is not guaranteed to contain it. No other temporary jobs are scanned or uploaded.
